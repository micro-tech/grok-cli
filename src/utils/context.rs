//! Project context file loading utilities
//!
//! This module provides functionality to detect and load project-specific
//! context files (like GEMINI.md, .grok/context.md, etc.) that help ground
//! the AI agent in project conventions and guidelines.

use anyhow::{Result, anyhow};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

/// Standard context file names to search for, in order of preference
const CONTEXT_FILE_NAMES: &[&str] = &[
    "GEMINI.md",
    ".gemini.md",
    ".claude.md",
    ".zed/rules",
    ".grok/context.md",
    ".ai/context.md",
    "CONTEXT.md",
    ".gemini/context.md",
    ".cursor/rules",
    "AI_RULES.md",
    ".grok/memory.md",
];

/// Maximum context file size to load (5 MB)
const MAX_CONTEXT_SIZE: u64 = 5 * 1024 * 1024;

/// Standard context file names to search for in the global configuration directory
const GLOBAL_CONTEXT_FILE_NAMES: &[&str] = &["context.md", "CONTEXT.md", "memory.md"];

/// Get the global context directory (e.g., ~/.grok-cli)
///
/// Uses the canonical data directory (`~/.grok-cli`) so we don't pick up
/// legacy `~/.grok/` files. All global memory, agents, skills etc. live in
/// `.grok-cli` now.
fn get_global_context_dir() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("GROK_GLOBAL_CONTEXT_DIR") {
        return Some(PathBuf::from(path));
    }
    Some(crate::config::grok_data_dir())
}

/// Returns true if the path is inside the legacy `~/.grok` directory.
fn is_legacy_grok_path(path: &Path) -> bool {
    if let Some(home) = dirs::home_dir() {
        let legacy = home.join(".grok");
        let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let leg = legacy.canonicalize().unwrap_or(legacy);
        p.starts_with(&leg)
    } else {
        false
    }
}

/// Find project root by walking up directory tree
///
/// Searches for project markers like .git, Cargo.toml, package.json, or .grok directory.
///
/// IMPORTANT: We deliberately ignore a `.grok` directory that lives directly
/// inside the user's home directory. That is considered legacy global data
/// (now migrated to ~/.grok-cli). Real project roots should not be the home dir.
fn find_project_root<P: AsRef<Path>>(start_dir: P) -> Result<PathBuf> {
    let mut current_dir = start_dir.as_ref().to_path_buf();
    let home_dir = dirs::home_dir();

    loop {
        // Check for project root markers
        let has_grok = current_dir.join(".grok").exists();
        let has_other_marker = current_dir.join(".git").exists()
            || current_dir.join("Cargo.toml").exists()
            || current_dir.join("package.json").exists();

        let is_home = if let Some(ref home) = home_dir {
            let norm_current = current_dir
                .canonicalize()
                .unwrap_or_else(|_| current_dir.clone());
            let norm_home = home.canonicalize().unwrap_or_else(|_| home.clone());
            norm_current == norm_home
        } else {
            false
        };

        // Only treat .grok as a project marker if it's NOT in the home directory
        let has_project_marker = has_other_marker || (has_grok && !is_home);

        if has_project_marker {
            return Ok(current_dir);
        }

        // Move to parent directory
        if let Some(parent) = current_dir.parent() {
            current_dir = parent.to_path_buf();
        } else {
            // Reached filesystem root, return original directory
            return Ok(start_dir.as_ref().to_path_buf());
        }
    }
}

/// Load project context from standard context files
///
/// Walks up the directory tree to find the project root, then searches for context files
/// in the following order:
/// 1. GEMINI.md
/// 2. .gemini.md
/// 3. .claude.md
/// 4. .zed/rules
/// 5. .grok/context.md
/// 6. .ai/context.md
/// 7. CONTEXT.md
/// 8. .gemini/context.md
/// 9. .cursor/rules
/// 10. AI_RULES.md
///
/// Returns the content of the first file found, or None if no context file exists.
pub fn load_project_context<P: AsRef<Path>>(start_dir: P) -> Result<Option<String>> {
    // Find project root by walking up directory tree
    let project_root = find_project_root(start_dir)?;

    // 1. Check project directory
    // IMPORTANT: Never treat files inside the legacy ~/.grok directory as project context.
    // Global facts live in ~/.grok-cli/memory.md (via LongTermMemory).
    if project_root.exists() && project_root.is_dir() && !is_legacy_grok_path(&project_root) {
        for file_name in CONTEXT_FILE_NAMES {
            let file_path = project_root.join(file_name);

            if file_path.exists() && file_path.is_file() {
                // Double-guard: skip anything that resolves into legacy ~/.grok
                if is_legacy_grok_path(&file_path) {
                    continue;
                }

                // Check file size before reading
                let metadata = match fs::metadata(&file_path) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read context file metadata");
                        continue;
                    }
                };
                if metadata.len() > MAX_CONTEXT_SIZE {
                    warn!(
                        path = %file_path.display(),
                        size = metadata.len(),
                        max  = MAX_CONTEXT_SIZE,
                        "Context file is too large, skipping"
                    );
                    continue;
                }

                match fs::read_to_string(&file_path) {
                    Ok(content) => {
                        if content.trim().is_empty() {
                            // Skip empty files and continue searching
                            continue;
                        }
                        return Ok(Some(content));
                    }
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read context file");
                        continue;
                    }
                }
            }
        }
    }

    // 2. Check global directory (must be the canonical ~/.grok-cli, never legacy ~/.grok)
    if let Some(global_dir) = get_global_context_dir()
        && global_dir.exists()
        && global_dir.is_dir()
        && !is_legacy_grok_path(&global_dir)
    {
        for file_name in GLOBAL_CONTEXT_FILE_NAMES {
            let file_path = global_dir.join(file_name);

            if file_path.exists() && file_path.is_file() {
                if is_legacy_grok_path(&file_path) {
                    continue;
                }

                let metadata = match fs::metadata(&file_path) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read global context file metadata");
                        continue;
                    }
                };
                if metadata.len() > MAX_CONTEXT_SIZE {
                    warn!(
                        path = %file_path.display(),
                        size = metadata.len(),
                        max  = MAX_CONTEXT_SIZE,
                        "Global context file is too large, skipping"
                    );
                    continue;
                }

                match fs::read_to_string(&file_path) {
                    Ok(content) => {
                        if !content.trim().is_empty() {
                            return Ok(Some(content));
                        }
                    }
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read global context file");
                        continue;
                    }
                }
            }
        }
    }

    // No context file found
    Ok(None)
}

/// Load and merge multiple project context files
///
/// Unlike load_project_context which returns the first file found,
/// this function loads and merges all available context files,
/// allowing projects to use multiple context sources (e.g., both
/// .zed/rules and .gemini.md).
///
/// Returns a merged context string, or None if no files are found.
pub fn load_and_merge_project_context<P: AsRef<Path>>(start_dir: P) -> Result<Option<String>> {
    // Find project root by walking up directory tree
    let project_root = find_project_root(start_dir)?;
    let mut merged_content = Vec::new();
    // Track canonical paths so the same file is never merged twice
    // (e.g. .grok/context.md vs ~/.grok/context.md vs ~/.grok/CONTEXT.md
    // all resolve to the same inode on Windows / case-insensitive FS).
    let mut seen_canonical: HashSet<PathBuf> = HashSet::new();

    // 1. Load from project directory
    if project_root.exists() && project_root.is_dir() {
        for file_name in CONTEXT_FILE_NAMES {
            let file_path = project_root.join(file_name);

            if file_path.exists() && file_path.is_file() {
                // Skip if this resolves to a file we have already loaded
                let canonical = fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
                if !seen_canonical.insert(canonical) {
                    continue;
                }
                // Check file size before reading
                let metadata = match fs::metadata(&file_path) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read context file metadata (merge)");
                        continue;
                    }
                };
                if metadata.len() > MAX_CONTEXT_SIZE {
                    warn!(
                        path = %file_path.display(),
                        size = metadata.len(),
                        max  = MAX_CONTEXT_SIZE,
                        "Context file is too large, skipping (merge)"
                    );
                    continue;
                }

                match fs::read_to_string(&file_path) {
                    Ok(content) => {
                        if !content.trim().is_empty() {
                            // Add source annotation
                            let annotated =
                                format!("## From: {}\n\n{}\n", file_name, content.trim());
                            merged_content.push(annotated);
                        }
                    }
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read context file (merge)");
                        continue;
                    }
                }
            }
        }
    }

    // 2. Load from global directory
    if let Some(global_dir) = get_global_context_dir()
        && global_dir.exists()
        && global_dir.is_dir()
    {
        for file_name in GLOBAL_CONTEXT_FILE_NAMES {
            let file_path = global_dir.join(file_name);

            if file_path.exists() && file_path.is_file() {
                // Skip duplicates (same physical file, different name/case)
                let canonical = fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
                if !seen_canonical.insert(canonical) {
                    continue;
                }
                let metadata = match fs::metadata(&file_path) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read global context file metadata (merge)");
                        continue;
                    }
                };
                if metadata.len() > MAX_CONTEXT_SIZE {
                    warn!(
                        path = %file_path.display(),
                        size = metadata.len(),
                        max  = MAX_CONTEXT_SIZE,
                        "Global context file is too large, skipping (merge)"
                    );
                    continue;
                }

                match fs::read_to_string(&file_path) {
                    Ok(content) => {
                        if !content.trim().is_empty() {
                            let annotated =
                                format!("## From: Global {}\n\n{}\n", file_name, content.trim());
                            merged_content.push(annotated);
                        }
                    }
                    Err(e) => {
                        warn!(path = %file_path.display(), error = %e, "Failed to read global context file (merge)");
                        continue;
                    }
                }
            }
        }
    }

    if merged_content.is_empty() {
        Ok(None)
    } else {
        Ok(Some(merged_content.join("\n---\n\n")))
    }
}

/// Get all available context file paths in the project
///
/// Returns a vector of paths to all existing context files (project and global).
/// Returns a Vec of all found context file paths
pub fn get_all_context_file_paths<P: AsRef<Path>>(start_dir: P) -> Vec<PathBuf> {
    // Find project root by walking up directory tree
    let Ok(project_root) = find_project_root(start_dir) else {
        return Vec::new();
    };
    let mut found_paths: Vec<PathBuf> = Vec::new();
    // Deduplicate by canonical path so the same file is never listed twice
    // regardless of mixed separators or case differences (Windows FS).
    let mut seen_canonical: HashSet<PathBuf> = HashSet::new();

    // Check project directory
    if project_root.exists() && project_root.is_dir() {
        for file_name in CONTEXT_FILE_NAMES {
            let file_path = project_root.join(file_name);
            if file_path.exists() && file_path.is_file() {
                let canonical = fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
                if seen_canonical.insert(canonical) {
                    found_paths.push(file_path);
                }
            }
        }
    }

    // 2. Check global directory
    if let Some(global_dir) = get_global_context_dir()
        && global_dir.exists()
        && global_dir.is_dir()
    {
        for file_name in GLOBAL_CONTEXT_FILE_NAMES {
            let file_path = global_dir.join(file_name);
            if file_path.exists() && file_path.is_file() {
                let canonical = fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
                if seen_canonical.insert(canonical) {
                    found_paths.push(file_path);
                }
            }
        }
    }

    found_paths
}

/// Get the path of the context file if it exists
///
/// Returns the path to the first available context file, or None if no file exists.
/// Get the path of the first context file found
///
/// Never returns paths inside the legacy ~/.grok directory. Global context
/// is served from ~/.grok-cli (grok_data_dir).
pub fn get_context_file_path<P: AsRef<Path>>(start_dir: P) -> Option<PathBuf> {
    // Find project root by walking up directory tree
    let Ok(project_root) = find_project_root(start_dir) else {
        return None;
    };

    // Check project directory — but never treat the home directory (or anything
    // under legacy ~/.grok) as a project for context purposes.
    if project_root.exists() && project_root.is_dir() && !is_legacy_grok_path(&project_root) {
        for file_name in CONTEXT_FILE_NAMES {
            let file_path = project_root.join(file_name);
            if file_path.exists() && file_path.is_file() {
                if is_legacy_grok_path(&file_path) {
                    continue;
                }
                return Some(file_path);
            }
        }
    }

    // 2. Check global directory (canonical ~/.grok-cli only)
    if let Some(global_dir) = get_global_context_dir()
        && global_dir.exists()
        && global_dir.is_dir()
        && !is_legacy_grok_path(&global_dir)
    {
        for file_name in GLOBAL_CONTEXT_FILE_NAMES {
            let file_path = global_dir.join(file_name);
            if file_path.exists() && file_path.is_file() {
                if is_legacy_grok_path(&file_path) {
                    continue;
                }
                return Some(file_path);
            }
        }
    }

    None
}

/// Format context content for injection into system prompt
///
/// Wraps the context content with appropriate markers to distinguish it
/// from the base system prompt.
pub fn format_context_for_prompt(context: &str) -> String {
    format!(
        "\n\n## Project Context\n\nThe following context has been loaded from the project:\n\n{}\n\n---\n",
        context.trim()
    )
}

/// Validate that context content is reasonable for injection
///
/// Checks for potential issues like excessive length or problematic content.
pub fn validate_context(context: &str) -> Result<()> {
    let trimmed = context.trim();

    if trimmed.is_empty() {
        return Err(anyhow!("Context content is empty"));
    }

    // Check token estimate (rough estimate: 1 token ≈ 4 characters)
    let estimated_tokens = trimmed.len() / 4;
    if estimated_tokens > 100_000 {
        return Err(anyhow!(
            "Context is too large (estimated {} tokens). Consider reducing size.",
            estimated_tokens
        ));
    }

    Ok(())
}

/// Create a default context file template
pub fn create_default_context_template() -> String {
    r#"# Project Context

This file provides context for AI assistants working on this project.

## Project Overview
<!-- Briefly describe what this project does -->

## Architecture
<!-- Describe the high-level architecture and key components -->

## Development Guidelines
<!-- Any coding standards, conventions, or best practices -->

## Key Technologies
<!-- List main frameworks, libraries, and tools used -->

## Common Tasks
<!-- Frequently performed development tasks and how to do them -->

## Important Notes
<!-- Any gotchas, quirks, or important considerations -->
"#
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::tempdir;

    #[test]
    #[serial]
    fn test_load_project_context_gemini_md() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();
        let gemini_file = temp_dir.path().join("GEMINI.md");
        fs::write(&gemini_file, "# Test Project\nThis is a test context.").unwrap();

        let result = load_project_context(temp_dir.path()).unwrap();
        assert!(result.is_some());
        assert!(result.unwrap().contains("Test Project"));
    }

    #[test]
    #[serial]
    fn test_load_project_context_grok_dir() {
        let temp_dir = tempdir().unwrap();
        // Create .grok dir which also serves as a project marker
        let grok_dir = temp_dir.path().join(".grok");
        fs::create_dir(&grok_dir).unwrap();
        let context_file = grok_dir.join("context.md");
        fs::write(&context_file, "# Grok Context\nGrok-specific context.").unwrap();

        let result = load_project_context(temp_dir.path()).unwrap();
        assert!(result.is_some());
        assert!(result.unwrap().contains("Grok Context"));
    }

    #[test]
    #[serial]
    fn test_load_project_context_priority() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();

        // Create multiple context files
        fs::write(temp_dir.path().join("GEMINI.md"), "GEMINI content").unwrap();
        fs::write(temp_dir.path().join("CONTEXT.md"), "CONTEXT content").unwrap();

        let result = load_project_context(temp_dir.path()).unwrap();
        assert!(result.is_some());
        // Should prefer GEMINI.md
        assert_eq!(result.unwrap(), "GEMINI content");
    }

    #[test]
    #[serial]
    fn test_load_project_context_no_file() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();
        // Override global context dir to ensure it doesn't pick up real files
        unsafe {
            std::env::set_var(
                "GROK_GLOBAL_CONTEXT_DIR",
                temp_dir.path().join("non_existent"),
            )
        };

        let result = load_project_context(temp_dir.path()).unwrap();

        unsafe { std::env::remove_var("GROK_GLOBAL_CONTEXT_DIR") };
        assert!(result.is_none());
    }

    #[test]
    #[serial]
    fn test_load_project_context_empty_file() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();
        // Override global context dir
        unsafe {
            std::env::set_var(
                "GROK_GLOBAL_CONTEXT_DIR",
                temp_dir.path().join("non_existent"),
            )
        };

        let gemini_file = temp_dir.path().join("GEMINI.md");
        fs::write(&gemini_file, "   \n\n  ").unwrap();

        let result = load_project_context(temp_dir.path()).unwrap();

        unsafe { std::env::remove_var("GROK_GLOBAL_CONTEXT_DIR") };
        assert!(result.is_none());
    }

    #[test]
    #[serial]
    fn test_get_context_file_path() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();
        // Override global context dir
        unsafe {
            std::env::set_var(
                "GROK_GLOBAL_CONTEXT_DIR",
                temp_dir.path().join("non_existent"),
            )
        };

        let gemini_file = temp_dir.path().join("GEMINI.md");
        fs::write(&gemini_file, "test").unwrap();

        let result = get_context_file_path(temp_dir.path());

        unsafe { std::env::remove_var("GROK_GLOBAL_CONTEXT_DIR") };
        assert!(result.is_some());
        assert_eq!(result.unwrap(), gemini_file);
    }

    #[test]
    #[serial]
    fn test_format_context_for_prompt() {
        let context = "Test context content";
        let formatted = format_context_for_prompt(context);
        assert!(formatted.contains("## Project Context"));
        assert!(formatted.contains("Test context content"));
    }

    #[test]
    #[serial]
    fn test_validate_context() {
        assert!(validate_context("Valid content").is_ok());
        assert!(validate_context("").is_err());
        assert!(validate_context("   ").is_err());
    }

    #[test]
    #[serial]
    fn test_create_default_template() {
        let template = create_default_context_template();
        assert!(template.contains("# Project Context"));
        assert!(template.contains("## Project Overview"));
    }

    #[test]
    #[serial]
    fn test_load_and_merge_multiple_contexts() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();

        // Create multiple context files
        fs::write(
            temp_dir.path().join("GEMINI.md"),
            "# Gemini Context\nGemini rules.",
        )
        .unwrap();
        fs::write(
            temp_dir.path().join(".claude.md"),
            "# Claude Context\nClaude rules.",
        )
        .unwrap();

        let result = load_and_merge_project_context(temp_dir.path()).unwrap();
        assert!(result.is_some());

        let merged = result.unwrap();
        assert!(merged.contains("GEMINI.md"));
        assert!(merged.contains("Gemini rules"));
        assert!(merged.contains(".claude.md"));
        assert!(merged.contains("Claude rules"));
    }

    #[test]
    #[serial]
    fn test_get_all_context_file_paths() {
        let temp_dir = tempdir().unwrap();
        // Create a project marker to prevent walking up to actual project root
        fs::create_dir(temp_dir.path().join(".git")).unwrap();
        // Override global context dir
        unsafe {
            std::env::set_var(
                "GROK_GLOBAL_CONTEXT_DIR",
                temp_dir.path().join("non_existent"),
            )
        };

        // Create multiple context files
        fs::write(temp_dir.path().join("GEMINI.md"), "test1").unwrap();

        let zed_dir = temp_dir.path().join(".zed");
        fs::create_dir(&zed_dir).unwrap();
        fs::write(zed_dir.join("rules"), "test2").unwrap();

        let paths = get_all_context_file_paths(temp_dir.path());

        unsafe { std::env::remove_var("GROK_GLOBAL_CONTEXT_DIR") };
        assert_eq!(paths.len(), 2);
    }
}
