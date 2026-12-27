use crate::config::RateLimitConfig;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::warn;

/// Returned when a request would exceed the configured rate limit.
///
/// Carries the time until the oldest entry in the current window expires,
/// so the caller can wait for the window to roll over instead of failing
/// hard (H2 fix — the old code returned a bare string and the caller
/// errored immediately, producing the "Tokens per minute" failure).
#[derive(Debug, Clone)]
pub struct RateLimitExceeded {
    /// Human-readable reason ("Requests per minute" / "Tokens per minute").
    pub message: String,
    /// Time until the oldest entry in the current window expires.
    /// Zero when no entries are recorded (nothing to wait for).
    pub retry_after: Duration,
}

impl std::fmt::Display for RateLimitExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for RateLimitExceeded {}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
pub struct UsageStats {
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub request_count: u64,
    pub last_request_time: Option<u64>, // Unix timestamp in seconds

    // We store timestamps as u64 (Unix timestamp) for serialization
    pub request_history: Vec<(u64, u32)>, // (Timestamp, TokenCount)
}

/// In-process cache for `usage_stats.json` (review M4, task 497).
///
/// Callers used to `load()` — read + JSON-parse the file — on every API call,
/// twice on the rate-limit wait path and again to record usage. The cache
/// holds the last parsed stats plus the file signature (path, mtime, length)
/// they came from. `load()` stats the file (cheap) and only re-reads when the
/// signature changed, so writes from another process are still picked up;
/// `save()` refreshes the cache so this process never re-reads its own write.
struct CachedUsageStats {
    path: PathBuf,
    signature: Option<(SystemTime, u64)>,
    stats: UsageStats,
}

fn usage_cache() -> &'static Mutex<Option<CachedUsageStats>> {
    static CACHE: OnceLock<Mutex<Option<CachedUsageStats>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn file_signature(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl UsageStats {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load usage stats, serving the in-process cache when the file on disk
    /// is unchanged since it was last parsed (see [`CachedUsageStats`]).
    pub fn load() -> Result<Self> {
        Self::load_from(&get_usage_stats_path()?)
    }

    fn load_from(path: &Path) -> Result<Self> {
        let signature = file_signature(path);
        if let Ok(cache) = usage_cache().lock() {
            if let Some(cached) = cache.as_ref() {
                if cached.path == path && cached.signature == signature {
                    return Ok(cached.stats.clone());
                }
            }
        }
        let stats = match signature {
            Some(_) => {
                let json = fs::read_to_string(path)?;
                serde_json::from_str(&json)?
            }
            None => Self::default(),
        };
        if let Ok(mut cache) = usage_cache().lock() {
            *cache = Some(CachedUsageStats {
                path: path.to_path_buf(),
                signature,
                stats: stats.clone(),
            });
        }
        Ok(stats)
    }

    /// Save usage stats to disk and refresh the in-process cache.
    pub fn save(&self) -> Result<()> {
        self.save_to(&get_usage_stats_path()?)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        if let Ok(mut cache) = usage_cache().lock() {
            *cache = Some(CachedUsageStats {
                path: path.to_path_buf(),
                signature: file_signature(path),
                stats: self.clone(),
            });
        }
        Ok(())
    }

    /// Checks if the next request of estimated `tokens` size is allowed.
    ///
    /// On failure returns [`RateLimitExceeded`] with a `retry_after` of the
    /// time until the oldest entry in the current window expires, so the
    /// caller can wait for the window to roll over instead of failing hard.
    pub fn check_limit(
        &mut self,
        config: &RateLimitConfig,
        estimated_tokens: u32,
    ) -> Result<(), RateLimitExceeded> {
        self.clean_old_history(Duration::from_secs(60));

        let current_tokens: u32 = self.request_history.iter().map(|(_, tokens)| *tokens).sum();
        let current_requests = self.request_history.len() as u32;

        if current_requests >= config.max_requests_per_minute {
            return Err(RateLimitExceeded {
                message: "Requests per minute".to_string(),
                retry_after: self.time_until_oldest_expires(Duration::from_secs(60)),
            });
        }

        // Only enforce the token budget when there are already requests recorded in
        // this window.  If the window is empty (first call of the minute) we always
        // allow the request, even if the estimated size exceeds the per-minute cap.
        // This prevents blocking large-but-valid first requests in long conversations.
        if current_requests > 0
            && current_tokens.saturating_add(estimated_tokens) > config.max_tokens_per_minute
        {
            return Err(RateLimitExceeded {
                message: "Tokens per minute".to_string(),
                retry_after: self.time_until_oldest_expires(Duration::from_secs(60)),
            });
        }

        Ok(())
    }

    /// Time until the oldest recorded request leaves the window.
    /// Returns zero when no requests are recorded.
    fn time_until_oldest_expires(&self, window: Duration) -> Duration {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        match self.request_history.iter().map(|(t, _)| *t).min() {
            Some(oldest) => {
                let expires_at = oldest.saturating_add(window.as_secs());
                Duration::from_secs(expires_at.saturating_sub(now))
            }
            None => Duration::ZERO,
        }
    }

    /// Call this AFTER a successful API call to record actual usage
    pub fn record_usage(&mut self, input_tokens: u32, output_tokens: u32) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let total = input_tokens + output_tokens;

        self.total_input_tokens += input_tokens as u64;
        self.total_output_tokens += output_tokens as u64;
        self.request_count += 1;
        self.last_request_time = Some(now);
        self.request_history.push((now, total));

        // Auto-save after update
        if let Err(e) = self.save() {
            warn!("Failed to save usage stats: {}. Stats will not persist.", e);
        }
    }

    fn clean_old_history(&mut self, window: Duration) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let window_secs = window.as_secs();

        self.request_history
            .retain(|(time, _)| now.saturating_sub(*time) < window_secs);
    }
}

fn get_usage_stats_path() -> Result<PathBuf> {
    // Use canonical data dir for usage stats (grok_data_dir already handles home dir fallback)
    let _ = dirs::home_dir(); // retained only for potential future error handling; value unused
    Ok(crate::config::grok_data_dir().join("usage_stats.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    // std::thread was previously used for timing tests; currently unused.

    #[test]
    fn test_clean_old_history() {
        let mut stats = UsageStats::default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Add an old record (61 seconds ago)
        stats.request_history.push((now - 61, 100));
        // Add a recent record (10 seconds ago)
        stats.request_history.push((now - 10, 50));

        stats.clean_old_history(Duration::from_secs(60));

        assert_eq!(stats.request_history.len(), 1);
        assert_eq!(stats.request_history[0].1, 50);
    }

    #[test]
    fn test_check_limit_requests() {
        let config = RateLimitConfig {
            max_requests_per_minute: 2,
            max_tokens_per_minute: 1000,
        };
        let mut stats = UsageStats::default();

        assert!(stats.check_limit(&config, 10).is_ok());
        stats.record_usage(5, 5); // 1st request

        assert!(stats.check_limit(&config, 10).is_ok());
        stats.record_usage(5, 5); // 2nd request

        // 3rd request should fail
        assert!(stats.check_limit(&config, 10).is_err());
    }

    #[test]
    fn test_check_limit_tokens() {
        let config = RateLimitConfig {
            max_requests_per_minute: 10,
            max_tokens_per_minute: 100,
        };
        let mut stats = UsageStats::default();

        assert!(stats.check_limit(&config, 50).is_ok());
        stats.record_usage(50, 0);

        assert!(stats.check_limit(&config, 50).is_ok());
        stats.record_usage(50, 0);

        // 101st token should fail
        assert!(stats.check_limit(&config, 1).is_err());
    }

    #[test]
    fn test_check_limit_reports_retry_after() {
        let config = RateLimitConfig {
            max_requests_per_minute: 10,
            max_tokens_per_minute: 100,
        };
        let mut stats = UsageStats::default();

        stats.record_usage(50, 0);
        stats.record_usage(50, 0);

        // 101st token should fail, with a retry_after within the 60s window.
        let err = stats.check_limit(&config, 1).expect_err("should exceed");
        assert_eq!(err.message, "Tokens per minute");
        assert!(err.retry_after <= Duration::from_secs(60));
        assert!(err.retry_after > Duration::ZERO);
    }

    #[test]
    fn test_first_request_always_allowed_even_if_large() {
        // A single large request (estimated_tokens > max_tokens_per_minute) must
        // be allowed when no prior requests exist in the current window.
        // This prevents blocking valid first calls from long conversation histories.
        let config = RateLimitConfig {
            max_requests_per_minute: 10,
            max_tokens_per_minute: 100,
        };
        let mut stats = UsageStats::default();

        // estimated_tokens (200) > max_tokens_per_minute (100) — still OK on first call
        assert!(stats.check_limit(&config, 200).is_ok());
    }

    fn temp_stats_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "grok-cli-usage-stats-test-{}-{tag}.json",
            std::process::id()
        ))
    }

    #[test]
    fn load_from_serves_cache_after_save() {
        let path = temp_stats_path("cache-hit");
        let _ = fs::remove_file(&path);
        let stats = UsageStats {
            request_count: 7,
            ..Default::default()
        };
        stats.save_to(&path).unwrap();

        // save_to refreshed the cache; load returns the saved values.
        let loaded = UsageStats::load_from(&path).unwrap();
        assert_eq!(loaded.request_count, 7);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_from_reloads_when_file_changes_externally() {
        let path = temp_stats_path("external-change");
        let _ = fs::remove_file(&path);
        let stats = UsageStats {
            request_count: 1,
            ..Default::default()
        };
        stats.save_to(&path).unwrap();
        assert_eq!(UsageStats::load_from(&path).unwrap().request_count, 1);

        // Another process writes different stats (different length, so the
        // signature changes even within one mtime tick).
        let other = UsageStats {
            request_count: 12345,
            total_input_tokens: 999,
            ..Default::default()
        };
        fs::write(&path, serde_json::to_string_pretty(&other).unwrap()).unwrap();

        let loaded = UsageStats::load_from(&path).unwrap();
        assert_eq!(loaded.request_count, 12345);
        assert_eq!(loaded.total_input_tokens, 999);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_from_missing_file_is_default() {
        let path = temp_stats_path("missing");
        let _ = fs::remove_file(&path);
        let loaded = UsageStats::load_from(&path).unwrap();
        assert_eq!(loaded.request_count, 0);
    }
}
