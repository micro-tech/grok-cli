//! HOH Testing Phase (Task 297.6 + rich feedback)
//!
//! Returns structured results (raw output + failure hints) so 361.5 meta loops
//! and planners can see real errors instead of blank or just a bool.
//!
//! Speed (review M1, task 496): an iteration no longer runs the full
//! `cargo test --quiet` suite. By default it derives libtest filters from the
//! modules touched by this iteration's patches (`state.patches[].files_changed`)
//! and runs only those tests: `cargo test --lib --quiet -- <filter>...`.
//! Set `HOH_TEST_MODE=full` to force the old whole-suite run (release gates,
//! suspicious iterations). When no module filter can be derived (no patches,
//! only docs, crate-root/manifest changes), it falls back to
//! `cargo test --lib --quiet` — still skipping bins, integration tests, and
//! doctests, which are the slow tail of the full suite.

use crate::hoh::state::IterationState;
use std::collections::BTreeSet;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct TestRunResult {
    pub passed: bool,
    pub summary: String,
    pub raw_output: String,
    pub failing_items: Vec<String>,
    pub exit_code: Option<i32>,
}

/// Cap on derived filters: past this the iteration touched so much of the
/// tree that a plain `--lib` run is the honest (and simpler) choice.
const MAX_TARGETED_FILTERS: usize = 12;

/// Map a changed file path to the libtest filter for its module, if any.
///
/// `src/hoh/testing.rs` -> `hoh::testing`, `src/router/mod.rs` -> `router`,
/// `src/utils/rate_limiter.rs` -> `utils::rate_limiter`. Crate roots
/// (`src/lib.rs`, `src/main.rs`), binaries (`src/bin/...`), manifests, and
/// non-Rust files yield `None` — they have no single owning module.
fn module_filter_for_path(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let rel = normalized.strip_prefix("src/")?;
    if rel.starts_with("bin/") || !rel.ends_with(".rs") {
        return None;
    }
    let stem = rel.strip_suffix(".rs")?;
    let stem = stem.strip_suffix("/mod").unwrap_or(stem);
    if stem.is_empty() || stem == "lib" || stem == "main" {
        return None;
    }
    Some(stem.replace('/', "::"))
}

/// Derive the deduplicated, sorted libtest filters for an iteration from the
/// files its patches touched.
fn targeted_filters(state: &IterationState) -> Vec<String> {
    let mut filters = BTreeSet::new();
    for patch in &state.patches {
        for file in &patch.files_changed {
            if let Some(filter) = module_filter_for_path(file) {
                filters.insert(filter);
            }
        }
    }
    filters.into_iter().collect()
}

/// Build the cargo argument list for this iteration's test run.
///
/// `full_mode` (from `HOH_TEST_MODE=full`) reproduces the pre-M1 behaviour:
/// the entire suite. Otherwise targeted filters win; with no usable filters
/// (or too many) the run degrades to the lib target only, never the full
/// suite — that is the whole point of M1.
fn cargo_test_args(filters: &[String], full_mode: bool) -> Vec<String> {
    if full_mode {
        return vec!["test".into(), "--quiet".into()];
    }
    let mut args = vec!["test".into(), "--lib".into(), "--quiet".into()];
    if !filters.is_empty() && filters.len() <= MAX_TARGETED_FILTERS {
        args.push("--".into());
        args.extend(filters.iter().cloned());
    }
    args
}

fn full_mode_requested() -> bool {
    std::env::var("HOH_TEST_MODE")
        .map(|v| v.eq_ignore_ascii_case("full"))
        .unwrap_or(false)
}

pub async fn run_testing(
    state: &mut IterationState,
    project_root: &std::path::Path,
    _hoh_data_dir: &std::path::Path,
) -> Result<TestRunResult, String> {
    state.status = crate::hoh::state::IterationStatus::Testing;

    // IMPORTANT: Always run `cargo test` from the real project root, never from .grok/hoh/.
    // The previous bug used data_dir (hoh data dir) as current_dir, which is wrong.
    let filters = targeted_filters(state);
    let args = cargo_test_args(&filters, full_mode_requested());
    let label = format!("cargo {}", args.join(" "));
    let output = Command::new("cargo")
        .args(&args)
        .current_dir(project_root)
        .output();

    let res = match output {
        Ok(out) => {
            let success = out.status.success();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let combined = format!("{}\n{}", stderr, stdout);

            let mut fails = vec![];
            for line in combined.lines() {
                let l = line.trim();
                if l.contains("FAILED") || l.contains("error[") {
                    fails.push(l.chars().take(120).collect());
                    if fails.len() > 5 {
                        break;
                    }
                }
            }

            let summary = if success {
                format!("{label}: PASSED")
            } else {
                let tail = if combined.len() > 450 {
                    &combined[combined.len() - 450..]
                } else {
                    &combined
                };
                format!(
                    "{label}: FAILED — {}",
                    tail.chars().take(220).collect::<String>()
                )
            };

            let full = format!(
                "=== HOH test ({label}) ===\nSTDOUT:\n{}\nSTDERR:\n{}\n=== end ===",
                if stdout.is_empty() {
                    "(empty)"
                } else {
                    &stdout
                },
                if stderr.is_empty() {
                    "(empty)"
                } else {
                    &stderr
                }
            );

            TestRunResult {
                passed: success,
                summary,
                raw_output: full,
                failing_items: fails,
                exit_code: out.status.code(),
            }
        }
        Err(e) => TestRunResult {
            passed: false,
            summary: format!("cargo unavailable: {e}"),
            raw_output: e.to_string(),
            failing_items: vec![e.to_string()],
            exit_code: None,
        },
    };

    state.summary = Some(format!(
        "{} | Tests: {}",
        state.summary.clone().unwrap_or_default(),
        if res.passed { "PASSED" } else { "FAILED" }
    ));
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hoh::state::PatchSet;

    fn state_with_files(files: &[&str]) -> IterationState {
        let mut state = IterationState::default();
        state.patches.push(PatchSet {
            id: "p1".into(),
            files_changed: files.iter().map(|f| f.to_string()).collect(),
            diff_summary: String::new(),
            source: "test".into(),
            timestamp: 0,
            intended_content: None,
        });
        state
    }

    #[test]
    fn module_filter_maps_src_paths() {
        assert_eq!(
            module_filter_for_path("src/hoh/testing.rs").as_deref(),
            Some("hoh::testing")
        );
        assert_eq!(
            module_filter_for_path("src/router/mod.rs").as_deref(),
            Some("router")
        );
        assert_eq!(
            module_filter_for_path("src/utils/rate_limiter.rs").as_deref(),
            Some("utils::rate_limiter")
        );
        assert_eq!(
            module_filter_for_path("src\\hoh\\testing.rs").as_deref(),
            Some("hoh::testing")
        );
    }

    #[test]
    fn module_filter_rejects_roots_bins_and_non_rust() {
        assert_eq!(module_filter_for_path("src/lib.rs"), None);
        assert_eq!(module_filter_for_path("src/main.rs"), None);
        assert_eq!(module_filter_for_path("src/bin/installer.rs"), None);
        assert_eq!(module_filter_for_path("Cargo.toml"), None);
        assert_eq!(module_filter_for_path("README.md"), None);
        assert_eq!(module_filter_for_path("tests/hoh_integration.rs"), None);
    }

    #[test]
    fn targeted_filters_dedupe_and_sort() {
        let state = state_with_files(&[
            "src/utils/rate_limiter.rs",
            "src/hoh/testing.rs",
            "src/hoh/testing.rs",
            "README.md",
        ]);
        assert_eq!(
            targeted_filters(&state),
            vec![
                "hoh::testing".to_string(),
                "utils::rate_limiter".to_string()
            ]
        );
    }

    #[test]
    fn args_are_targeted_by_default_never_full_suite() {
        let filters = vec!["hoh::testing".to_string()];
        assert_eq!(
            cargo_test_args(&filters, false),
            vec!["test", "--lib", "--quiet", "--", "hoh::testing"]
        );
        assert_eq!(
            cargo_test_args(&[], false),
            vec!["test", "--lib", "--quiet"]
        );
        let many: Vec<String> = (0..=MAX_TARGETED_FILTERS)
            .map(|i| format!("m{i}"))
            .collect();
        assert_eq!(
            cargo_test_args(&many, false),
            vec!["test", "--lib", "--quiet"]
        );
    }

    #[test]
    fn full_mode_restores_whole_suite() {
        let filters = vec!["hoh::testing".to_string()];
        assert_eq!(cargo_test_args(&filters, true), vec!["test", "--quiet"]);
    }
}
