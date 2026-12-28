# Changelog

All notable changes to the Grok CLI project are documented in this file.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.0.0/)
Versioning: [Semantic Versioning](https://semver.org/spec/v2.0.0.html)

**Full detailed history** is available in [Doc/CHANGELOG_FULL.md](Doc/CHANGELOG_FULL.md).

---

## [Unreleased]

### Rust 1.101.0 toolchain bump (task 498, 2026-12-28)

- `rust-toolchain.toml` channel moved from 1.100 to 1.101.0; CI stable and
  Windows jobs and the release workflow now pin 1.101.0 explicitly instead
  of floating on stable. README badge corrected from 1.97+ to 1.101.0+ and
  setup docs from 1.70+ to the pinned 1.101.0 (review M13 drift).
- MSRV unchanged: `Cargo.toml` `rust-version` stays 1.85 (Edition 2024
  floor); nothing in the code or the new toolchain requires raising it.
  The CI MSRV job was corrected from 1.75 to 1.85 to match that floor —
  1.75 predates Edition 2024 and could never build this tree.

### Speed batch: targeted HOH tests + cached usage stats (review M1+M4, tasks 496–497, 2026-12-26)

- **M1 — HOH iterations no longer run the full test suite.** The testing
  phase derives libtest filters from the modules an iteration's patches
  touched and runs `cargo test --lib --quiet -- <filters>`; with no usable
  filters it falls back to the lib target only. `HOH_TEST_MODE=full`
  restores the whole-suite run.
- **M4 — `usage_stats.json` is cached in-process.** `UsageStats::load()`
  stats the file and only re-reads/re-parses when its signature (mtime,
  length) changed; `save()` refreshes the cache. External writes are still
  picked up, and the public load/save API is unchanged.

### grok_api 0.4.0 from crates.io (2026-12-21)

- Bumped `grok_api` 0.2.4 to 0.4.0 and removed the vendored
  `vendor/grok_api/` copy plus the `[patch.crates-io]` entry (the H5
  temporary measure; 0.3.1 and now 0.4.0 are published). The 429 body /
  Retry-After preservation the vendor patch carried is in the published
  crate, along with `Error::SlowDown`, voice 3.0 default, and the new
  image/video models. Test fixtures updated for the new
  `ChatResponse.finish_reason` field. No gemini_crate dependency in
  grok-cli, so nothing to bump there.

### Triple-review fixes, batch 1: context windows, rate limiting, retry (H1–H5, 2026-11-09)

Fixes the five Nov 6 must-fixes (M1–M5), all still open at the triple-review
base (master fa0f047). Verified against xAI docs 2026-11-09; toolchain
`rust-toolchain.toml` moved from 1.97.1 to the 1.99 line (1.99.1 current
stable; 1.100.0 due 2026-11-12).

- **H1 — Per-model context windows.** `get_context_window`/`get_context_budget`
  no longer return 1,048,576 for every `grok-4*` model: grok-4 = 256k,
  grok-4.5/4.6/4.7 = 500k, grok-4.3/4.20 = 1M, grok-4-fast = 2M,
  grok-build-0.1 = 256k, with a soft budget below each window.
  `LEGACY_CONTEXT_BUDGET` fixed from 220,000 (above the 131,072 legacy
  window) to 100,000. `src/acp/context_trim.rs` now delegates to the same
  per-model helpers (the duplicate 1M-for-all table is gone) and
  `model_context_budget` clamps the configured budget to the model's real
  budget, so a stale 950k grok-4 config can never exceed a 500k window.
- **H2 — TPM limiter fails soft, counts accurately.** The estimate is now
  ~1 token per 4 chars (was /3, ~33% over). When the limit would be
  exceeded, the router waits for the window to roll over (`retry_after`
  from the oldest entry, capped at 60s) and re-checks once instead of
  erroring with "Tokens per minute" before `route()`. Fixed in both the
  `AppRouter` path and the legacy `GrokClient` path.
- **H3 — CLI history is trimmed before sending.** `handle_interactive_chat`
  now caps `conversation_history` at `MAX_HISTORY_MESSAGES` (40) and trims
  to the model's context budget (H1) before each call, reusing the ACP
  trimmer. The system message and the last user turn are never dropped.
- **H4 — Context overflow is a recoverable error.** New
  `RouterError::ContextOverflow` for HTTP 400 `context_length_exceeded` /
  "maximum context length". `GrokBackend::send` trims the request history
  and retries once instead of failing with a fatal `BackendError`.
  `Retry-After` is parsed from 429 error text when present (best-effort)
  and honored on the next attempt instead of the policy delay (capped 60s).
- **H5 — grok_api 429 body preserved (vendored).** `grok_api` 0.2.4
  discarded the 429 body and the `Retry-After` header. 0.3.1 is NOT on
  crates.io and the sibling path dep does not exist in this checkout, so
  0.2.4 is vendored under `vendor/grok_api/` with the minimal 429 fix
  (`RateLimit` now carries `body` + `retry_after_secs`) behind a
  `[patch.crates-io]` entry. See `vendor/grok_api/README.md`. Temporary:
  remove the vendor + patch when grok_api 0.3.1 is published.
- **CI follow-up (same day).** CI went red on this branch: two tests in
  `src/acp/mod.rs` still asserted the pre-H1 budgets (grok-4-latest 950k,
  grok-4 950k, legacy 220k); updated to the H1 values (450k / 200k /
  100k). Also removed the broken `router_route_simple` bench and its
  orphan `impl Router` from `benches/perf_bench.rs` (E0116/E0599/E0616 —
  the impl was never valid Rust; `Router::route()` is async and `bayes`
  is private). The Bayesian update + `best_intent` path it exercised is
  already covered by the `bayesian_update_from_text` bench. Full suite
  after the fix: 1325 passed / 0 failed (lib 1123, integration 176,
  doctests 26); `cargo check --benches` clean; `cargo clippy --lib` 0
  warnings.

### Triple-review fixes, batch 2: HOH apply-path safety (H6–H9, 2026-11-09)

- **H6 — `content_for` never returns `diff_summary` as file content.**
  `PatchSet::content_for` no longer falls back to `diff_summary` (prose)
  when `intended_content` is absent — it returns `None`, so `apply_patch`
  skips the file with an error instead of writing a human-readable summary
  into it. `content_to_apply` (preview-only helper) likewise returns an
  empty string instead of `diff_summary` when there is no intended content.
- **H7 — Meta score measures outcomes, not activity.** `evaluate_phase`
  now scores from a neutral base of 0.50 (was 0.68) with explicit,
  auditable criteria only: tests pass +0.10, regression fixed
  (previously-failing tests now pass) +0.15, tests fail −0.10. No points
  for producing artifacts (materialized tasks, patch stubs, routed
  actions, refactoring actions) or for patch shape/volume. The 0.70 apply
  gate now opens only at 0.75 (tests pass + regression fixed). New pure
  function `outcome_meta_score` with 5 unit tests. (Continual-improvement
  "strong score" threshold rescaled 0.82 → 0.70 to match the gate.)
- **H8 — `evaluate_with_helix` renamed to `evaluate_patch_shape`.** The
  function never called Helix; it is a local patch-shape heuristic, and
  the patch-volume reward (+0.05 for any patches, +0.05 for >=3) is
  removed. Doc/HOH.md no longer claims a Helix evaluation or independent
  scoring, and the call site/log message say "local patch-shape
  evaluation". Wiring a real Helix call is a follow-up.
- **H9 — HOH writes are jailed under `.grok/hoh/`.** `ApplyConfig` gains a
  `jail` path (the HOH manager sets it to `<project_root>/.grok/hoh`, its
  data dir). `apply_patch` refuses any target outside the jail — absolute
  paths, relative paths, and `..` escapes (lexically normalized before the
  check) — before creating directories or writing, and out-of-jail files are
  not even backed up. A patch may still *name* a real src/ path as an
  "intended target", but the applier will not write it.
### Triple-review fixes, batch 3: HOH evaluation consolidation (H11/H10, 2026-11-09)

- **H11 — One canonical meta-score function.** The outcome-based scoring from batch 2 (H7) now lives in a single function, `hoh::state::compute_meta_score`, with named constants (`META_SCORE_BASE` 0.50, `META_SCORE_TEST_PASS_BONUS` 0.10, `META_SCORE_IMPROVEMENT_BONUS` 0.15, `META_SCORE_TEST_FAIL_PENALTY` 0.10, `META_SCORE_APPLY_GATE` 0.70). The inline `outcome_meta_score` in `outer_loop.rs` is gone, and the duplicate `ArchitectureEvolutionEngine::compute_meta_improvement_score` (a proposal-count/success-rate composite, no callers) is deleted. The apply gate uses the named `META_SCORE_APPLY_GATE` constant instead of a hardcoded 0.70.
- **H10 — FullAuto nudge decoupled from the apply gate.** The self-refinement proposal that suggested raising autonomy toward FullAuto when "consistently > 0.7" is deleted — its trigger was the same 0.70 threshold as the apply gate, so the system could talk itself into unguarded auto-apply. The replacement is the `should_suggest_full_auto` gate: it requires N>=3 consecutive verified improvements, no rollbacks, AND an explicit human approval flag (never set by the HOH itself). The meta score is deliberately not an input. No caller wires the streak + approval through the gate yet, so no FullAuto suggestion is generated until that wiring lands.
- **H8 refinements (from the rebase).** The hardcoded `helix_score: Some(0.78)` in `evaluate_phase` is gone (the merge fills the score from the patch-shape evaluation). The patch-shape base is a neutral 0.50. Doc/HOH.md no longer claims a Helix cross-check anywhere, including the prioritization line.

### HOH patch-apply safety & correctness fixes (code review follow-up, 2026-11-09)

- Fix critical multi-file patch bug in `hoh::patch_applier::apply_patch`: it
  previously wrote the single `PatchSet::content_to_apply()` blob to _every_
  file in `files_changed`, silently overwriting all but one with identical
  content. Content is now resolved per file via the new `PatchSet::content_for`,
  which only applies a single `intended_content` blob to single-file patches and
  skips (with a logged error) multi-file patches that lack per-file content.
- Harden autonomy gating in `HOHManager::build_apply_config`: only `FullAuto`
  now performs real writes. `ExecuteWithApproval` (the default) and the
  preview modes are treated as dry runs until a real approval step exists, so
  the default level no longer modifies the project tree without consent.
- Add `patch_applier` test coverage (single-file write, multi-file no-fan-out,
  `content_for` resolution) and derive `Default` for `ApplyResult`; replace an
  `unwrap()` in `create_backup_dir` with `unwrap_or_default()`.
- Clean up all `cargo clippy --lib` warnings (69 → 0): idiom fixes across
  `hoh/`, `constants.rs`, `router/`, `memory/`, and `acp/` (sort_by_key,
  slice params, `io::Error::other`, removed useless `format!`/`to_string`,
  decorative doc-comment banners, etc.). No behavioral changes.
- Added independent reviews: `code_review-claude-5.1.md` and
  `harness_review_claude-5.1.md`.

### OKF v1 protocol alignment (task 480, 2026-10-05)

- Trace forwarder retargeted to the v1 canonical path `POST /okf/traces`
  (bot-repo `PROTOCOL.md` is the single contract). A configured legacy
  `/api/traces` is translated internally by
  `OkfConfig::trace_endpoint_path()` with a one-line deprecation warn.
- Concept push retargeted to `POST /okf/bundles/{bundle}/concepts`.
- `okf_lookup` gains remote bundle fetch: `GET {remote_url}/okf/manifest.json`
  (ETag/`If-None-Match`, 304 served from cache) plus per-entry
  `GET /okf/knowledge/{kid}`, mapped into `OkfBundle`/`OkfConcept`. Remote is
  fetched first; local `knowledge_bundles` dirs always load as the offline
  fallback. Thread-spawn-with-runtime pattern (lookup path is sync).
- Tests: 11 new mockito contract tests (v1 paths, Bearer <redacted> ETag
  round-trip, offline fallback); full suite 1112 passed, 0 failed.
- Merged to `PreRelese` via PR #6, 2026-10-06.
- Roadmap: `[okf] remote_url` will retarget at the Dell's shared OKF backend
  (`/v1/*` API, unification plan Phase 3); local `knowledge_bundles` dirs
  remain the offline fallback.

### Code-reviewer follow-up fixes (2026-10-04)

**Security**

- **SSRF redirect bypass closed**: `web_fetch` no longer uses the shared
  redirect-following client — it uses a dedicated no-redirect client and
  follows up to 5 redirects manually, re-running the SSRF guard on every
  hop (a 302 to `http://169.254.169.254/` is now refused).
- **Config file 0600 from birth**: `Config::save()` creates the file with
  `OpenOptions::mode(0o600)` instead of write-then-chmod, closing the
  window where the API key was world-readable.

**Logging**

- Four `web_fetch` warnings mislabeled `"SSRF guard:"` (non-2xx, body-read
  failure, network error, retries exhausted) are labeled `"web_fetch:"`
  again — the guard label is reserved for actual guard refusals.

### Code-review fixes batch — perf + security (Tasks 463–471, 2026-10-03)

**Performance**

- **Real xAI token usage plumbed through (463)**: `MessageWithFinishReason` and
  `RouterResponse` now carry the API-reported `usage` (was discarded /
  hardcoded `None`); each ACP turn records real prompt/completion counts into a
  new per-session `ContextBudget`, so delta-prompting thresholds and spend
  tracking run on real numbers instead of the 4-chars-per-token estimate.
- **Shell output truncated at the source (464)**: `run_shell_command` caps each
  stream at 15k chars (tail — errors live at the end) and the ~600-byte
  box-drawing wrapper is replaced with a one-line `$ cmd [exit N]` header.
- **Tool-result truncation centralized (465)**: new
  `utils::messages::tool_result_capped()` is the single append point for tool
  results in every loop (ACP, CLI, interactive, HOH/explorer via cpu_router);
  the per-loop `truncate_tool_results` sweeps were removed. Shared
  tail-truncation helper `acp::context_trim::truncate_tool_content`.
- **O(n²) context trim fixed (467)**: `trim_to_token_budget` computes the
  estimate once and subtracts per dropped message instead of re-scanning after
  every removal. `estimate_tokens` refactored over a per-message char counter
  (identical arithmetic).
- **Tool-schema serialization (466)**: verified already hoisted above the retry
  loop at HEAD; the residual per-attempt `tools.clone()` is structurally
  required (callee takes ownership) — no change.

**Security**

- **SSRF filtering for `web_fetch` (468)**: rejects non-http(s) schemes,
  credentialed URLs, `localhost`, and any target resolving to loopback /
  private / link-local (incl. `169.254.169.254` metadata) / CGNAT / multicast /
  reserved ranges, for IPv4, IPv6, and IPv4-mapped IPv6. Hostnames are resolved
  and every address checked. Documented as best-effort (DNS-rebinding TOCTOU
  not covered).
- **Shell denylist hardened (469)**: new `argv[0]` analysis layer on top of the
  substring denylist — shell-word tokenizing (quote collapsing, `${IFS}`
  normalisation) catches `rm -rf /*`, `rm -rf $HOME`, `r''m`, `"rm"`,
  `rm${IFS}-rf${IFS}/`, `sudo rm -rf /`, `dd of=/dev/nvme0n1`. Documented as
  best-effort defense-in-depth behind the approval gate.
- **config.toml permissions (470)**: `Config::save()` now sets `0600` on Unix
  after writing, so the API key isn't world-readable under a normal umask.

**Correctness / hygiene (471 bundle)**

- Dropped hardcoded PowerShell `-ExecutionPolicy Bypass` (unnecessary for
  `-Command` strings; documented why).
- `compress_schema`: char-boundary-safe truncation (was `&s[..117]` panic risk).
- `prompt_cache_key`: hashes prompt content instead of `prompt.len()`.
- Windows `&&` chaining splits on `\s*&&\s*` (was exact `" && "`).
- `prune_unused_tools` is now fail-closed (drops tools with missing/unparseable names).

### Harness-of-Harnesses (HOH) — Advanced Autonomy (Tasks 297 + 361 batch)

Major new autonomous outer-loop system for long-running, self-directed development.

- **Architecture Evolution Engine (361.1)**: Proposes structural changes to the codebase and to HOH itself (layer extraction, meta-planning hooks, governance separation, etc.).
- **Self-Refinement Loop (361.2)**: HOH can now propose improvements to its own internals (planner scoring, heuristics, meta-evaluation).
- **Autonomous Refactoring Engine (361.3)**: Converts architecture + self-refinement proposals into concrete `RefactoringAction`s. Materializes new tasks (A), generates tiny safe patch stubs (C), and records metadata.
- **Specialized Agent Profiles + Routing (361.4)**: High-confidence refactoring actions are routed to role-specific sub-agents (e.g. `MetaHookInstaller`, `HeuristicTuner`, `ModuleExtractor`).
- **Continual Improvement Meta-Loop (361.5)**: Closed feedback system that turns execution outcomes (materialized tasks, patch quality, test results, specialized agent routes) into prioritized suggestions for the _next_ planning cycle.
- Real implementations live in `src/hoh/` (planner, architecture_evolution, autonomous_refactoring, specialized_agents, continual_improvement, outer_loop, etc.).
- New CLI commands: `grok-cli hoh start`, `grok-cli hoh status`, `grok-cli hoh last`, `grok-cli hoh history`, `grok-cli hoh apply --dry-run`, `grok-cli hoh simulate`.
- Task list is now treated as a living artifact (evolution, mutation, dependency graph, completion tracking).
- Full documentation: [Doc/HOH.md](Doc/HOH.md)

This is the foundation for true multi-day autonomous improvement.

---

## [0.2.9] — 2026-08-31

### Fix: atomic write ENOTDIR on Linux CI (11 tests)

- **Root cause**: `write_file` and `notebook_edit` used `resolved_path.with_extension("tmp_...")` to generate
  the temporary file path. When `resolve_path` returns a bare directory path (no file component),
  `with_extension` places the temp file **one level up** in the parent directory, so the final
  `rename(tmp_file, existing_dir)` fails with `ENOTDIR` (Linux error 20).
- **Fix**: Replace `with_extension(...)` with `parent.join(".grok_tmp_<uuid>")`, which is
  **always** co-located with the target on the same filesystem. Also add an upfront `is_dir()` guard
  that removes the target path if it's a directory before writing. Removed the fragile multi-pass
  cleanup loops that made the logic opaque and occasionally interfered with the write.
- **Files changed**: `src/tools/file_tools.rs` (`write_file`, `replace`),
  `src/tools/notebook_tools.rs` (`notebook_edit`).
- **Tests fixed**: all 11 previously-failing file/notebook/registry tests now pass on Linux CI.

## [0.2.8] — 2026-08-24

### Self-Updating Skills / Hooks / Optimization Catalog (Task 273)

A major new system that keeps the model permanently up-to-date with all available skills, hooks behavior, and performance best practices — **without requiring session restarts**.

- New `src/skills/catalog.rs` generates a single, authoritative Markdown file at `~/.grok/SKILLS_HOOKS_OPTIMIZATION.md` (or project-local).
- The file is **injected into the system prompt on every turn** in interactive mode.
- Clearly structured with three sections and HTML comment markers for reliable parsing:

  1. **SKILLS CATALOG** — Live, ranked list of skills (by arbitration score)
     - Name, description, version, tags, dependencies
     - Arbitration score (higher = stronger influence)
     - Auto-activation hints (keywords, regex patterns, file extensions, min confidence)
     - Explicit "When to prefer / activate" guidance with exact `execute_skill "name"` and `/activate name` syntax

  2. **HOOKS** — Authoritative documentation of the hooks system
     - `before_tool` and `after_tool` semantics and common use cases
     - Guidance telling the model to **rely on hooks** instead of re-implementing the same logic

  3. **OPTIMIZATION HEURISTICS** — Concrete performance patterns the model should follow
     - Prefer `execute_skill` over primitive tool loops
     - Use `Arc<str>` for cheap history clones
     - Prompt building tips (`String::with_capacity`, cached statics)
     - `GROK_PERF=1` awareness, lock minimization, etc.

- New CLI command: `grok skills generate-catalog`
- Automatically regenerated after `grok skills new <name>`
- The `skill-builder` meta-skill was updated with strong instructions to run `grok skills generate-catalog` (via `run_shell_command`) after every skill creation
- Uses the modern `SkillRegistry` (manifest-aware) so arbitration scores, tags, and enabled flags are respected
- Unit tests ensure all three sections and purpose markers are always present

**Impact**:

- Newly created skills become visible to the model **immediately** on the next turn
- The model has accurate, ranked knowledge of every skill’s triggers and purpose
- Hooks and performance guidance are now first-class, living context
- Eliminates the previous "create a skill but the model doesn't know about it" problem

This is the foundation that makes dynamic skill creation truly seamless and is a major step toward truly user-extensible AI behavior inside Grok CLI.

**Related commands**:

- `grok skills generate-catalog` — manually refresh the catalog
- `grok skills new <name>` — creates a skill + auto-refreshes the catalog
- `grok skills list` — shows available skills (now consistent with what the model sees)

**Files involved**:

- `src/skills/catalog.rs` (generator + loader)
- `src/cli/commands/skills.rs` (CLI command + auto-regen after `new`)
- `src/display/interactive.rs` (injection into system prompt)
- `.grok/skills/skill-builder/SKILL.md` + examples (updated instructions)

### Skill Builder Catalog Auto-Refresh (Major Reliability Improvement)

- **Skill Builder** now **automatically refreshes the live catalog** after creating a skill.
- Added `run_shell_command` to the allowed tools for `skill-builder`.
- After every successful skill creation, the skill now runs:
  ```bash
  grok skills generate-catalog
  ```
- This updates `.grok/SKILLS_HOOKS_OPTIMIZATION.md` so the **SKILLS CATALOG** section immediately includes the new skill (name, description, tags, arbitration score, when to use).
- The catalog is injected into context on every turn, so newly created skills are visible to the model without manual intervention or restart.
- Updated `skill-builder/SKILL.md`, `Doc/SKILLS_QUICK_START.md`, `examples/skills/README.md`, and announcement docs.

This solves the previous issue where users created skills but the model didn't know about them until a manual `generate-catalog`.

### Slash Command Behavior Documentation

- Clearly documented that the majority of slash commands are **handled locally as builtins** and are **never sent to the LLM**:
  - Examples: `/think`, `/clear`, `/help`, `/okf`, `/goal`, `/bayes`, `/context`, `/tools`, `/rules`, `/compress`, etc.
- Only a small number of commands are enhanced and forwarded to the model (`/plan`, `/review`, `/web`, `/commit`, `/explain`, etc.).
- Updated README, QUICK_REFERENCE, and CHANGELOG.

### Tool Error Log Clarification

- Documented that `.grok/logs/grok-tool-error-log.log` is a combined audit log.
- It contains both `TOOL-OK` (successes) and `TOOL-ERROR` (failures).
- Most entries users see are normal successful tool calls (e.g. repeated `list_directory`).

### Documentation Refresh

- Updated root `README.md`, `Doc/README.md`, `Doc/QUICK_REFERENCE.md`, `Doc/SKILLS_QUICK_START.md`, `examples/skills/README.md`, `Doc/SKILL_BUILDER_ANNOUNCEMENT.md`, and `CHANGELOG.md` to reflect the above changes.

---

## [0.2.5] — 2026-07-05

### Release Polish & Merge Preparation

- Cleaned version string: `Cargo.toml` and related metadata now use clean `0.2.5` (removed `-PreRelease` suffix).
- Updated `project_layout.md` and documentation dates.
- Verified all major features from 0.2.3/0.2.5 are documented (Session Rules, Safety Hooks, Sub-Agents, DNA arbitration, Commit generator).
- Documentation refreshed across README, QUICK_REFERENCE, CHANGELOG, and supporting Doc/ files in preparation for merge.

### Storage Layout Clarification & Chat Log Scoping (User Request)

- **Chat session logs** are now project-scoped by default:
  - Preferred: `<project>/.grok/logs/chat_sessions/`
  - Fallback: `~/.grok/logs/chat_sessions/` (only if no project `.grok/` exists)
- **Error / application logs** remain system-only: `~/.grok-cli/logs/`
- **Memory, session persistence, archives, Bayesian profiles, etc.** remain under `~/.grok-cli/` (cross-project value)
- Updated `/diagnostics` output to reflect the new canonical paths (`~/.grok-cli/sessions/...`)
- `resolve_chat_log_dir()` now walks upward from CWD looking for a `.grok/` directory before falling back to home.
- Documentation (README, QUICK_REFERENCE, dataflow maps, visualizer) updated for the new layout.

This gives users the best of both worlds: project-local chat history when working inside a repo, while keeping global state (memory, long-term sessions) in one place.

### Session-Only Rules — `/rule` Command (New)

- Added `/rule add <text>` — adds a temporary rule that is injected into every subsequent message prompt for the current session.
- Added `/rule list` (alias `/rules`) — lists all active rules with their assigned IDs.
- Added `/rule remove <id>` — removes a specific rule by ID.
- Added `/rule clear` — removes all session rules.
- Rules are automatically appended to each user message via `SessionData::refine_prompt` so the model respects them throughout the session without the user repeating themselves.
- `/rule` is now advertised to ACP clients (Zed) in `get_available_commands()` — it was missing from the command picker.
- Wired into `BuiltinResult` enum (`AddRule`, `RemoveRule`, `ListRules`, `ClearRules`), `handle_builtin`, `handle_builtin_result` (ACP), and `handle_interactive_command` (CLI).
- `src/context/session_rules.rs` — existing `SessionRules` struct (add/remove/clear/list/format_for_prompt) is now connected to ACP sessions via `SessionData.session_rules`.
- Documented in `Doc/QUICK_REFERENCE.md` under **Interactive Mode Commands → Session Rules**.

## [0.2.3] — 2025-01-15

### Commit Message Generator (Task 161)

- Added `/commit` slash command that generates high-quality Conventional Commits messages from the current git diff (`git diff --cached` with fallback to `git diff`).
- Added `generate_commit_message` tool so the agent itself can request commit messages during workflows.
- Supports optional extra instructions: `/commit fix auth edge case`.
- Respects the new `acp.commit_message_instructions` config field (appended to every prompt).
- Works with Session DNA and active goals for context-aware commit messages.
- Default style follows Conventional Commits (`<type>(<scope>): <description>`).

### Safety Hooks — 7 Mandatory Layers (Tasks 154–160)

Grok-CLI now ships with a comprehensive, mandatory safety system that protects against the most common classes of AI-induced file damage.

**Core Safety Modules** (`src/safety/`):

- `pre_write_hook.rs` — `on_before_write_file()` runs before every write/replace/delete. Blocks binary junk, massive overwrites, invalid JSON, and DNA-flagged failure patterns.
- `dry_run.rs` — `dry_run: bool` parameter on `write_file` and `replace`. Returns a diff without touching disk; LLM must explicitly confirm.
- `diff_validator.rs` — Rejects full-file rewrites >200 lines or >40% content removal.
- `intent_validator.rs` — Rejects ambiguous file-edit requests (“fix the bug”, “make it better”) and forces clarification.
- `suspicious_write_guard.rs` — Final in-tool checks: empty overwrite, 10× size explosion, binary junk, parse failures.
- `dna_safety.rs` — `DnaSafetyController` automatically raises thresholds when SessionDNA shows repeated write failures or hallucinated paths.
- `tool_health_monitor.rs` — Tracks per-tool success/failure/hallucination rates and can disable unhealthy tools.

**Wiring**:

- `write_file()` and `replace()` now run the full safety pipeline (pre-write hook → suspicious guard → dry-run support).
- All 7 hooks are exported via `crate::safety::*`.

**Tests**:

- 6 new unit tests in `src/safety/tests.rs` covering binary blocking, large-rewrite rejection, ambiguous intent, empty overwrite, DNA safe-mode trigger, and tool health degradation.

This change dramatically reduces the chance of the agent destroying user files through over-confident or hallucinated edits.

### DNA-Driven Skill Arbitration 2.0 (Tasks 151–153)

The DNA system has been deeply integrated into the core reasoning engine:

### Task 151 — DNA-Driven Skill Arbitration 2.0

- `EngineBeliefs::tool_score()` and `score_plan()` now accept an optional `dna_tool_weight` parameter.
- `ArbitrationEngine::rank_tools()` now accepts `dna_tool_weight` and applies it to every tool's final score.
- DNA tool preferences directly boost or reduce tool rankings during arbitration.

### Task 152 — DNA-Conditioned Planning

- `SessionDna::shape_plan()` and `get_mode()` are available for any planner to use.
- Plans can now be shaped differently based on the active DNA profile (tone, verbosity, risk tolerance, past failures).

### Task 153 — DNA-Based Mode Switching

- `SessionDna::get_mode()` returns one of: `coder`, `research`, `shell`, or `creative`.
- The current mode is injected into the system prompt at session start.
- Mode selection is driven by `risk_tolerance`, `verbosity`, `tool_preferences`, and `tone`.

All three behaviors are now live and influence real tool selection, planning, and behavior.

The Session DNA system has been extended with three powerful new capabilities that make the agent feel truly personalized:

### 1. DNA-Driven Skill Arbitration 2.0

DNA now directly influences:

- **Skill scoring** via `get_skill_weight(skill_name)`
- **Tool scoring** via `get_tool_weight(tool_name)`
- **Model routing** hints via `get_model_preference()`
- **Plan shaping** via `shape_plan()`

Weight multipliers are applied based on `risk_tolerance`, `coding_style`, and `tool_preferences`.

### 2. DNA-Conditioned Planning

The planner can now generate different plan structures depending on:

- Past tool failures (via the feedback loop)
- Preferred coding patterns (`coding_style`)
- User communication style (`tone` + `verbosity`)

Example output modes: `shell`, `research`, `creative`, or `coder`.

### 3. DNA-Based Mode Switching

The agent automatically selects an operating mode at session start:

- `coder` (default)
- `shell` (when shell tools are preferred or risk is high)
- `research` (when verbosity is high)
- `creative` (when tone/style signals exploration)

The current mode is injected into the system prompt and logged.

All three behaviors are fully wired:

- DNA is loaded and applied in `initialize_session`
- Mode is computed and injected into the prompt
- Feedback loop continues to evolve DNA during tool execution

See `src/session/dna.rs` for the new helper methods.

- Session DNA is now a **living behavioral system**, not just static prompt text.
- **LLM-side injection** — all five fields (`tone`, `verbosity`, `risk_tolerance`, `coding_style`, `tool_preferences`) are now injected into the system prompt so the model fully adopts the session fingerprint.
- **Router influence** — `risk_tolerance` and `tool_preferences` now bias the Bayesian engine priors, making high-risk tools more (or less) likely depending on DNA.
- **Tool feedback loop** — after every tool execution the DNA is updated with success/failure signals, allowing the agent to learn and adapt the user’s preferred operating style over the course of a session.
- `SessionData` now owns a mutable `SessionDna` instance that evolves during the conversation.

- `SessionDna::load()` now checks the **project root first** (`./session_dna.json`) before falling back to `~/.grok/session_dna.json`.
- Project-local DNA files are now automatically loaded and injected into every new ACP session.
- Your `session_dna.json` in the repo root is now live — tone, verbosity, risk tolerance, coding style, and tool preferences are respected.

### Task 148 — Fully Automated Integration Test Harness

- Added **85 offline integration tests** across 4 new test suites, all passing with zero network calls:
  - `tests/task_tools_tests.rs` (18 tests) — task lifecycle, Format A/C normalisation, `.bak` recovery, atomic save, input validation
  - `tests/file_tools_tests.rs` (23 tests) — file I/O tools, security/path policy, path traversal rejection
  - `tests/subsystem_tests.rs` (20 tests) — long-term memory, Bayesian engine, config defaults, tool registry shape
  - `tests/cli_smoke_tests.rs` (24 tests) — tool listing, error formatting, arbitration edge cases, CLI settings
- Added `tests/integration/helpers.rs` with shared `make_security`, `make_ctx`, `write_task_list_a/c`, `write_fixture` helpers
- Fixed `tool_arbitration::is_known_tool` — added missing entries (`fork_agent`, `join_agents`, `list_agents`, `get_agent_status`, `cancel_agent`, `send_message_in_memory`, `receive_messages`) that were in `get_tool_definitions()` but not in the arbitration allow-list
- Added `Makefile` with `test-integration`, `test-all`, `test-coverage`, `lint`, `fmt` targets
- Added `Doc/testing.md` documenting harness structure, suite details, coverage instructions, and how to add new tests

### Architectural Cleanup (Task 131)

- Added pure formatting helpers in `src/cli/mod.rs`:
  - `format_success`, `format_error`, `format_warning`, `format_info`
  - `format_confirm_prompt`
- These functions return `String` and perform **no I/O**, satisfying the “Pure Display + Library/Binary Separation” requirement.
- Legacy I/O functions remain deprecated and will be removed after all command handlers are migrated to the pure API.
- Module documentation updated to clearly state the new library-vs-binary boundary.

### TGS-RAG Epic (Tasks 112.x)

- Added full **Text-Graph Synergy RAG** engine (`src/rag/`)
  - Semantic entity graph (structs, enums, traits, functions, impls) built with tree-sitter + syn
  - Hybrid retrieval (BM25 + embeddings) + graph expansion
  - Context Compression 2.0 with retrieval-aware pruning
  - Persistence + incremental mtime-based updates
  - `TgsRagContextProvider` + ACP integration layer
  - Session DNA influence on retrieval budgets (verbosity → node/token limits)
  - Debug logging and basic unit tests

- New modules: `graph`, `parser`, `retrieval`, `compression`, `persistence`, `api`, `acp_integration`, `dna_integration`, `debug`
- Configuration via `TgsRagConfig` (enable/disable, budgets, auto-load)
- Documentation: `Doc/TGS_RAG.md`

This enables project-aware, graph-guided context retrieval for much more precise LLM prompting.

### ACP Structured Feedback (Tasks 128–130)

- **Agent Activity Notifications** (Task 128)
  - New `AgentActivityUpdate` session update type for sub-agent lifecycle events.
  - `GrokAcpAgent::emit_agent_activity()` helper ready for `spawn_agent`/`fork_agent`/`join_agents` tools (deferred wiring until Task 26).
  - Enables Zed to render agent trees and status in the UI.

- **Real-time Thinking Trace Streaming** (Task 129)
  - New `ThinkingUpdate` session update with `content` + `is_final` flag.
  - Thinking traces are emitted on every Grok response (initial chunk + final marker).
  - Supports future live partial thinking streaming once the backend provides incremental chunks.

- **Context / Token Usage Feedback** (Task 130)
  - New `ContextUsageUpdate` session update containing `estimated_tokens`, `context_limit`, and `message_count`.
  - Emitted after every turn and after every tool-loop iteration.
  - New config toggle: `acp.show_context_usage` (default `true`).
  - Enables Zed to display a live context meter / token usage indicator.

These updates give Zed (and other ACP clients) rich, structured visibility into agent state without changing the core chat flow.

- **Configurable Decay** — Added `belief_decay_rate` (default `0.95`) and `prior_pull_rate` (default `0.05`) to `[bayesian]` in `config.toml`.
- **Decay Step** — `bayes_update()` now includes a stabilization pass after every likelihood update:
  ```rust
  *belief_value = *belief_value * decay_rate + prior * pull_rate;
  ```
  This gently regresses beliefs toward their long-term priors, preventing any single intent from dominating (e.g. 98.5% vs near-zero).
- **Engine Integration** — `BayesianEngine` stores the decay parameters and passes them through all update paths (`update_from_text`, `update_from_model_confidence`, `update_from_tool_failure`).
- **Example Config** — `config.example.toml` now documents the new parameters with recommended values for stable routing.

This change dramatically improves belief distribution stability while preserving responsiveness to strong signals.

### Multi-Agent Orchestration (Task 127)

- **AgentManager** — New central registry (`src/agent/manager.rs`) for tracking sub-agents with full lifecycle states (`Running`, `Completed`, `Failed`, `Cancelled`).
- **Orchestration Tools** — New tools registered:
  - `spawn_agent`, `fork_agent`, `join_agents`
  - `list_agents`, `get_agent_status`, `cancel_agent`
  - `send_message_in_memory` + `receive_messages` (fast in-memory bus)
- **In-Memory Message Bus** — New `AgentMessageBus` (`src/agent/message_bus.rs`) for low-latency inter-agent communication.
- **Engine Integration** — Added `StepAction::DelegateToSubAgent` to the reasoning engine. The `PlanBuilder` now intelligently emits delegation steps for complex or parallelizable goals.
- **Global Shared Instance** — `AgentManager` is exposed via a lazy static so all tools and the engine share the same view of active sub-agents.

This lays the foundation for true multi-agent workflows inside the reasoning engine.

## [0.2.2] — 2026-05-10

### Performance & Startup

- **ACP stdio instant startup** (Tasks 121–126)
  - `AppRouter` creation is now fully lazy (`OnceLock`) — only instantiated on the first actual chat-completion request (task 123).
  - `SecurityManager` and `HookManager` initialization moved to lazy `OnceLock` getters (task 126). The expensive `new()` + CWD canonicalization + trusted-directory logic no longer runs during `GrokAcpAgent::new()`.
  - Duplicate `SecurityManager::new()` calls removed from the constructor.
  - `start_acp_stdio` path profiled and trimmed (task 125): heavy work (router, security, hooks, capabilities) is now deferred until the first `initialize` / `session/new` or first prompt.
  - Result: `grok acp stdio` now starts in milliseconds even when an API key is present; the agent can immediately respond to Zed’s `initialize` request declaring its auth requirements.

### Bug Fixes

- **ACP protocol `text` → `content` rename** (`src/acp/protocol.rs`)
  `ToolCallContent::Text` was serialised with `"type": "text"`, but
  `agent-client-protocol-schema` ≥ 0.12 renamed that variant to `"content"`.
  Zed was logging `"skipped malformed list entry … unknown variant text"` and
  silently dropping every tool-call content block sent to the editor.
  Fixed by changing `#[serde(rename = "text")]` → `#[serde(rename = "content")]`.
  _(Source: human observation / AI fix)_

- **Slash commands blocked / `PromptResponse` delayed** (`src/acp/mod.rs`, `src/cli/commands/acp.rs`)
  `handle_chat_completion` held the `sessions` write lock for its **entire duration**,
  including all async API calls (which can take 10–300 s). Any slash command that
  needed even a read lock (`/context`) or a write lock (`/clear`, `/model`, `/think`)
  was blocked for that entire duration. Additionally, `save_session_to_disk` was
  called _before_ `responder.respond(EndTurn)` in all three paths of
  `handle_session_prompt_v2`; if the read lock inside `save_session_to_disk` was
  contested, Zed never received the `PromptResponse` and the turn appeared to hang.

  Two fixes applied:
  1. **Lock-window reduction** — the write lock is now held only for the brief setup
     phase (user-message push, trimming, compression). The session state is cloned
     out before the lock is released, the API call loop runs with no lock held, and a
     brief write lock is re-acquired only for per-iteration and final state syncs.
  2. **`PromptResponse`-before-save ordering** — `responder.respond(EndTurn)` is now
     called _before_ `save_session_to_disk` in all three response paths so Zed always
     closes the turn immediately, regardless of lock contention on the disk save.
     _(Source: human report / AI analysis & fix)_

- **Context-window overflow in multi-turn tool loops** (`src/acp/acp.rs`)
  The token-budget trimming (steps 1-4) ran only **once**, before the tool
  loop, but each loop iteration appends an assistant message plus one or more
  tool-result messages. After many iterations of large file reads the context
  could balloon to 12 M tokens, triggering a 400 from the API.
  Fixed by re-running `truncate_tool_results`, the count guard, and
  `trim_to_token_budget` at the **top of every loop iteration** before the API
  call. A `WARN` log is emitted whenever mid-loop trimming fires.
  _(Source: human log report / AI fix)_

### Highlights

- **ACP connection-layer rewrite** (Task 111.3) — Replaced manual JSON-RPC dispatch with `Agent.builder() + ByteStreams`. Full typed handlers for `initialize`, `session/new`, `session/prompt`, etc.
- **Session persistence & fork** (Tasks 111.5, 111.7) — Disk-based session save/restore + `session/fork` support with fresh Bayesian engine.
- **ACP schema migration** (Task 111.1–111.2) — 11 types replaced with `agent-client-protocol` crate re-exports; wire-format verified.
- **ACP startup performance** (Tasks 121–126) — `AppRouter`, `SecurityManager`, and `HookManager` are now created lazily via `OnceLock`. `grok acp stdio` starts instantly and can answer `initialize` before any API key or heavy component is loaded.
- Multiple bug fixes for Zed compatibility (slash commands, thinking mode, file URI handling).

**655/655** lib tests + integration tests pass. Clippy clean.

See [Doc/CHANGELOG_FULL.md](Doc/CHANGELOG_FULL.md) for the complete unreleased notes and all prior versions.

---

## [0.1.10] — 2024-10-04 (Summary)

- Task Graph Engine, Skill Auto-Activation, **Session DNA**, Plugin Sandbox
- External directory access with approval + audit logging
- Chat logging, search, and replay
- ACP workspace access fixes

See [Doc/SESSION_DNA.md](Doc/SESSION_DNA.md) for details on the Session DNA system.

---

## [0.1.9] and earlier

See the full archive in [Doc/CHANGELOG_FULL.md](Doc/CHANGELOG_FULL.md) for detailed entries from v0.1.9 back to the initial public release (v0.1.2).

---

**Links**

- Repository: https://github.com/micro-tech/grok-cli
- Issues: https://github.com/micro-tech/grok-cli/issues
- Buy Me a Coffee: https://buymeacoffee.com/micro.tech
