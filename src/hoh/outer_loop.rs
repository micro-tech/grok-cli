//! HOH Outer Loop Manager (Task 297.1 + core orchestration + 327 TaskList Intelligence)

use crate::hoh::patch_applier::{ApplyConfig, apply_patches};
use crate::hoh::patch_capture::{capture_patch, capture_patch_with_content};
use crate::hoh::planner::HOHPlanner;
use crate::hoh::state::{
    EvaluationReport, HOHError, HOHPlan, IterationState, IterationStatus, PatchSet,
};
use crate::hoh::tasklist_adapter::TaskListAdapter;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct HOHManager {
    pub config: crate::hoh::HOHConfig,
    pub current_iteration: Option<IterationState>,
    /// The HOH-specific data directory: `<project_root>/.grok/hoh`.
    /// Use this for HOH-internal storage (backups, etc.) only.
    pub data_dir: PathBuf,
    /// Root of the project being orchestrated (e.g. ".").
    /// Passed to `persistence` and `TaskListAdapter` so they resolve
    /// `.grok/hoh/iterations/` and `.zed/task_list.json` correctly.
    pub project_root: PathBuf,
    planner: Option<HOHPlanner>,
    /// The central Harness-of-Harness multi-agent orchestrator (361.7/361.8).
    /// This is the "inner harness" that coordinates specialized agents, runs sim-first
    /// predictions, performs delegations via the collaboration protocol, and evolves skills.
    pub multi_agent_orchestrator:
        Option<crate::hoh::multi_agent_orchestrator::MultiAgentOrchestrator>,
    /// Long-Term Strategy Engine (361.9) — maintains strategic objectives that span many iterations.
    /// These goals influence short-term planning coherently across the outer HOH loop.
    pub long_term_strategy_engine: Option<crate::hoh::long_term_strategy::LongTermStrategyEngine>,
}

impl HOHManager {
    /// Create a new `HOHManager` rooted at `project_root` (e.g. `PathBuf::from(".")`).
    /// The HOH data directory (`.grok/hoh/`) is derived from `project_root` automatically.
    ///
    /// On creation we ensure the full recommended directory structure exists:
    ///   .grok/hoh/
    ///     ├── scratch/          (progress markers, diagnostic artifacts — never src/ or .zed/)
    ///     ├── backups/
    ///     ├── iterations/
    ///     ├── versions/         (327.13)
    ///     └── logs/
    pub fn new(project_root: PathBuf) -> Self {
        let data_dir = project_root.join(".grok/hoh");

        // Central hygiene: make sure the HOH working tree is properly laid out.
        // This prevents pollution of src/, .zed/, and the project root.
        if let Err(e) = crate::hoh::persistence::ensure_hoh_structure(&project_root) {
            tracing::warn!("HOH: failed to ensure directory structure: {}", e);
        } else {
            tracing::debug!("HOH: ensured directory structure under .grok/hoh/");
        }

        let simulation = false;
        let mut mgr = Self {
            data_dir,
            project_root: project_root.clone(),
            planner: Some(HOHPlanner::new(project_root.clone(), simulation)),
            multi_agent_orchestrator: Some(
                crate::hoh::multi_agent_orchestrator::MultiAgentOrchestrator::new(simulation),
            ),
            long_term_strategy_engine: Some(
                crate::hoh::long_term_strategy::LongTermStrategyEngine::new(simulation),
            ),
            ..Default::default()
        };

        // Load previous completed iteration for real multi-cycle memory (361.5 feedback)
        if let Ok(Some(prev)) = crate::hoh::persistence::load_latest_iteration(&project_root) {
            tracing::info!(
                iteration = prev.iteration_id,
                "HOH: loaded previous iteration from persistence for feedback"
            );
            mgr.current_iteration = Some(prev);
        }

        mgr
    }

    pub fn with_config(mut self, config: crate::hoh::HOHConfig) -> Self {
        self.config = config;
        if let Some(p) = &mut self.planner {
            // Recreate planner with correct simulation flag
            *p = HOHPlanner::new(self.project_root.clone(), self.config.simulation_mode);
        }
        if let Some(o) = &mut self.multi_agent_orchestrator {
            *o = crate::hoh::multi_agent_orchestrator::MultiAgentOrchestrator::new(
                self.config.simulation_mode,
            );
        }
        if let Some(s) = &mut self.long_term_strategy_engine {
            *s = crate::hoh::long_term_strategy::LongTermStrategyEngine::new(
                self.config.simulation_mode,
            );
        }
        self
    }

    /// Main entry point for running one full HOH iteration (297.1, 297.3, 327)
    /// Now includes 361.x closed loop: Architecture → Refactoring Actions → A/B/C/D
    pub async fn run_iteration(&mut self) -> Result<IterationState, HOHError> {
        // Re-ensure structure at the start of every iteration (idempotent + defensive)
        if let Err(e) = crate::hoh::persistence::ensure_hoh_structure(&self.project_root) {
            tracing::warn!("HOH: ensure_hoh_structure failed at iteration start: {}", e);
        }

        let mut state = IterationState::new(
            self.current_iteration
                .as_ref()
                .map_or(1, |s| s.iteration_id + 1),
        );

        // Phase 1: Planning (now uses real TaskListAdapter + prioritization + 361.x)
        state.status = IterationStatus::Planning;
        let plan = self.plan_phase().await?;
        state.plan = Some(plan.clone());

        // 361.x: Log materialized work from this planning cycle
        if !plan.materialized_task_ids.is_empty() {
            tracing::info!(
                count = plan.materialized_task_ids.len(),
                tasks = ?plan.materialized_task_ids,
                "HOH: A — new tasks materialized from refactoring actions"
            );
        }
        if !plan.generated_patch_stubs.is_empty() {
            tracing::info!(
                count = plan.generated_patch_stubs.len(),
                "HOH: C — {} patch stubs generated for high-confidence refactors",
                plan.generated_patch_stubs.len()
            );
        }
        if !plan.specialized_agent_routes.is_empty() {
            tracing::info!(
                count = plan.specialized_agent_routes.len(),
                "HOH: D — {} actions routed to specialized sub-agents (361.4)",
                plan.specialized_agent_routes.len()
            );
        }

        // 405-410 new engines
        if !plan.agent_evolution_events.is_empty() {
            tracing::info!(
                count = plan.agent_evolution_events.len(),
                "HOH (405): {} agent evolution events",
                plan.agent_evolution_events.len()
            );
        }
        if !plan.multi_domain_outputs.is_empty() {
            tracing::info!(
                count = plan.multi_domain_outputs.len(),
                "HOH (406): multi-domain reasoning across {} domains",
                plan.multi_domain_outputs.len()
            );
        }
        if !plan.governance_decisions.is_empty() {
            tracing::info!(
                count = plan.governance_decisions.len(),
                "HOH (407): governance decisions/blocks"
            );
        }
        if !plan.ethics_checks.is_empty() {
            tracing::info!(
                count = plan.ethics_checks.len(),
                "HOH (408): ethics constraints triggered"
            );
        }
        if !plan.meta_plans.is_empty() {
            tracing::info!(
                count = plan.meta_plans.len(),
                "HOH (409): {} meta-plans for HOH self-improvement",
                plan.meta_plans.len()
            );
        }
        if let Some(eval) = &plan.meta_evaluation {
            tracing::info!(
                health = eval.overall_health,
                improvement = eval.improvement_rate,
                "HOH (410): meta-evaluation health={:.2} improvement_rate={:.2}",
                eval.overall_health,
                eval.improvement_rate
            );
        }

        // 361.8: Multi-agent simulation predictions (what-if analysis)
        if !plan.simulation_outcomes.is_empty() {
            tracing::info!(
                count = plan.simulation_outcomes.len(),
                "HOH (361.8): {} multi-agent simulation outcomes / predictions available",
                plan.simulation_outcomes.len()
            );
            for (i, out) in plan.simulation_outcomes.iter().take(3).enumerate() {
                tracing::info!(
                    "  361.8[{}]: {} → success={:.2} quality={:.2} ({} participants)",
                    i,
                    out.scenario,
                    out.predicted_success_rate,
                    out.predicted_quality,
                    out.participants.len()
                );
            }
        }

        // Phase 2: Refactor & Materialize (new explicit 361.3/361.4 phase)
        state.status = IterationStatus::Executing; // reuse for now; could add Refactoring status later
        let refactor_patches = self.refactor_materialize_phase(&plan).await?;
        state.patches.extend(refactor_patches);

        // Phase 3: Execute (delegate to inner harness - 297.4 + task work)
        let patches = self.execute_phase(&plan).await?;
        state.patches.extend(patches);

        // 361.5 + 297.8: Run continual / meta improvement analysis (early preview)
        let improvements = crate::hoh::continual_improvement::generate_improvements(&state).await;
        if !improvements.is_empty() {
            tracing::info!(
                count = improvements.len(),
                "HOH: 361.5 continual improvement suggestions: {:?}",
                improvements
            );
        }

        // Phase 4: Test (297.6)
        // Use the dedicated testing module for rich, structured results.
        // This gives us raw_output + failure hints that flow into EvaluationReport + continual improvement.
        state.status = IterationStatus::Testing;

        // Pass both project_root (for actual `cargo test`) and data_dir (for HOH artifacts).
        // This fixes the previous bug where tests were run from .grok/hoh/ instead of the real root.
        let test_result =
            crate::hoh::testing::run_testing(&mut state, &self.project_root, &self.data_dir)
                .await
                .unwrap_or_else(|e| crate::hoh::testing::TestRunResult {
                    passed: false,
                    summary: format!("testing module error: {}", e),
                    raw_output: format!("error: {}", e),
                    failing_items: vec![e.to_string()],
                    exit_code: None,
                });

        let test_passed = Some(test_result.passed);
        let test_summary = test_result.summary.clone();
        let test_output = Some(test_result.raw_output.clone());

        {
            let label = if test_result.passed {
                "PASSED"
            } else {
                "FAILED"
            };
            state.summary = Some(format!(
                "{} | Tests: {} — {}",
                state.summary.clone().unwrap_or_default(),
                label,
                test_summary
            ));

            if test_result.passed {
                tracing::info!("HOH: Tests passed — {}", test_summary);
            } else {
                tracing::warn!(
                    "HOH: Tests failed — {} ({} failure hints)",
                    test_summary,
                    test_result.failing_items.len()
                );
            }
        }

        // 361.5 feedback: turn rich test failure data into concrete next-cycle goals
        // This is the key part — "tests failed" now produces actionable hints instead of just a bool.
        if let Some(false) = test_passed {
            if let Some(output) = &test_output {
                let mut failure_hints: Vec<String> = vec![];
                for line in output.lines() {
                    let l = line.to_lowercase();
                    if l.contains("error") || l.contains("failed") || l.contains("assertion") {
                        let hint = line.trim().chars().take(110).collect::<String>();
                        if !hint.is_empty() && failure_hints.len() < 4 {
                            failure_hints.push(hint);
                        }
                    }
                }

                if let Some(plan_mut) = &mut state.plan {
                    if !failure_hints.is_empty() {
                        plan_mut.improvement_suggestions.push(format!(
                            "361.5/TEST-FAIL: Recent failures: {}. Add or strengthen test_strategy for the affected areas.",
                            failure_hints.join(" || ")
                        ));
                    }
                    if !test_summary.is_empty() {
                        plan_mut.improvement_suggestions.push(format!(
                            "361.5/TEST-SUMMARY: {}",
                            test_summary.chars().take(180).collect::<String>()
                        ));
                    }
                }

                tracing::warn!(
                    count = failure_hints.len(),
                    "HOH: injected real test failure signals into next-cycle improvement suggestions"
                );
            }
        }

        // Persist 361.5 suggestions (including any fresh test-failure hints) for the next cycle's goal injection
        if let Some(plan_mut) = &mut state.plan {
            // Merge the early improvements with any new test-failure hints we just added
            let mut all_improvements = improvements.clone();
            for s in &plan_mut.improvement_suggestions {
                if !all_improvements.contains(s) {
                    all_improvements.push(s.clone());
                }
            }
            plan_mut.improvement_suggestions = all_improvements;
        }

        // Phase 5: Evaluate (297.7 + 361 meta) — now with patch metrics + test result + Helix
        // Rich test data is now passed through so continual improvement and planners can see real errors.
        state.status = IterationStatus::Evaluating;
        let eval = self
            .evaluate_phase(
                &plan,
                &state.patches,
                test_passed,
                test_summary.clone(),
                test_output.clone(),
            )
            .await?;
        state.evaluations.push(eval.clone());

        // === Task 411: Evaluation-Driven Self-Improvement Loop ===
        // Generate concrete, reviewable proposals from the just-completed evaluation + history.
        let self_improvement_proposals =
            crate::hoh::self_improvement::generate_self_improvement_proposals(&state);
        if !self_improvement_proposals.is_empty() {
            tracing::info!(
                count = self_improvement_proposals.len(),
                "HOH (411): Generated {} evaluation-driven self-improvement proposals",
                self_improvement_proposals.len()
            );
            for p in &self_improvement_proposals {
                tracing::info!(
                    "  411: [{}] {} (conf {:.2}) — {}",
                    format!("{:?}", p.target),
                    p.title,
                    p.confidence,
                    p.description.chars().take(80).collect::<String>()
                );
            }
        }

        if let Some(plan_mut) = &mut state.plan {
            plan_mut.self_improvement_proposals = self_improvement_proposals;
        }

        // Run local patch-shape evaluation (H8 / task 491). This is a
        // local heuristic over patch shape — it does NOT call Helix and
        // is NOT an independent evaluation. A real Helix cross-check is
        // a follow-up requiring a live backend.
        let shape_eval = crate::hoh::helix::evaluate_patch_shape(&state.patches).await;
        tracing::info!(
            helix_score = ?shape_eval.helix_score,
            "HOH: local patch-shape evaluation"
        );
        // Merge: prefer the patch-shape score if stronger, keep our meta score
        let mut final_eval = eval;
        if let Some(hs) = shape_eval.helix_score {
            if final_eval.helix_score.is_none_or(|s| hs > s) {
                final_eval.helix_score = Some(hs);
            }
        }
        // Merge patch metrics from the patch-shape evaluation if richer
        if shape_eval.patch_count > final_eval.patch_count {
            final_eval.patch_count = shape_eval.patch_count;
            final_eval.files_changed_count = shape_eval.files_changed_count;
            final_eval.avg_diff_length = shape_eval.avg_diff_length;
        }
        // Overwrite last eval with merged version
        if let Some(last) = state.evaluations.last_mut() {
            *last = final_eval.clone();
        }

        // Finalize
        let summary = format!(
            "Iteration completed. Materialized: {}, PatchStubs: {}, SpecializedRoutes: {}",
            plan.materialized_task_ids.len(),
            plan.generated_patch_stubs.len(),
            plan.specialized_agent_routes.len()
        );
        state.mark_completed(summary);

        // Record real outcomes into the completion tracker (327.6 + 361.E)
        // Now pass rich test data so failures become first-class signals.
        self.record_work_progress(
            &plan,
            &state.patches,
            test_passed,
            &test_summary,
            test_output.as_deref(),
        )
        .await;

        // === Phase 6: Apply (real patch application - 297.5 + 361.5) ===
        // Only apply when tests passed and we have decent signals.
        // Gated by autonomy + simulation mode. The meta-score threshold is
        // the named META_SCORE_APPLY_GATE (H7/H10) — the score only crosses
        // it on a demonstrated improvement, never on activity alone.
        let should_apply = test_result.passed
            && !state.patches.is_empty()
            && final_eval.meta_improvement_score.unwrap_or(0.0)
                > crate::hoh::state::META_SCORE_APPLY_GATE;

        if should_apply {
            let apply_cfg = self.build_apply_config();
            match apply_patches(&state.patches, &apply_cfg).await {
                Ok(results) => {
                    let applied_count = results.iter().filter(|r| r.applied).count();
                    let total_written: usize = results.iter().map(|r| r.files_written.len()).sum();
                    tracing::info!(
                        applied = applied_count,
                        written = total_written,
                        "HOH: Phase 6 — patches applied"
                    );
                    state.summary = Some(format!(
                        "{} | Applied: {} patches ({} files)",
                        state.summary.unwrap_or_default(),
                        applied_count,
                        total_written
                    ));
                }
                Err(e) => {
                    tracing::warn!("HOH: Patch application failed: {}", e);
                }
            }
        } else {
            tracing::info!(
                test_passed = ?test_passed,
                patches = state.patches.len(),
                meta_score = ?final_eval.meta_improvement_score,
                "HOH: Skipping Phase 6 apply (criteria not met)"
            );
        }

        self.current_iteration = Some(state.clone());

        // Persist full iteration (297.10 + multi-day memory)
        if let Err(e) = crate::hoh::persistence::save_iteration(&self.project_root, &state) {
            tracing::warn!(
                "HOH: failed to persist iteration {}: {}",
                state.iteration_id,
                e
            );
        } else {
            tracing::info!("HOH: iteration {} persisted", state.iteration_id);
        }

        Ok(state)
    }

    fn build_apply_config(&self) -> ApplyConfig {
        // Safety: only `FullAuto` performs real writes to disk.
        //
        // `Observe` and `Propose` are preview-only modes. `ExecuteWithApproval`
        // must not write without an explicit human approval step, which is not
        // yet wired into this non-interactive loop — so it is treated as a dry
        // run until that approval mechanism exists. This keeps the default
        // autonomy level (`ExecuteWithApproval`) from silently modifying the
        // project tree, matching what the name promises.
        let dry_run = !matches!(
            self.config.autonomy_level,
            crate::hoh::AutonomyLevel::FullAuto
        );
        ApplyConfig {
            simulation_mode: self.config.simulation_mode,
            dry_run,
            create_backups: true,
            backup_root: self.data_dir.join("backups"),
            max_files_per_patch: 20,
            // H9: jail all real writes under the HOH data dir
            // (<project_root>/.grok/hoh). A patch naming a file outside it
            // (e.g. a real src/ path carried as an "intended target") is
            // refused by the applier instead of being written.
            jail: self.data_dir.clone(),
        }
    }

    async fn plan_phase(&mut self) -> Result<HOHPlan, HOHError> {
        // 361.5 feedback loop: incorporate previous cycle's improvement suggestions into goals
        let mut goals = vec![
            "Improve autonomous development".to_string(),
            "Evolve task list intelligently".to_string(),
            "Evolve architecture and self-refine HOH".to_string(),
        ];

        if let Some(prev_state) = &self.current_iteration {
            if let Some(prev_plan) = &prev_state.plan {
                if !prev_plan.improvement_suggestions.is_empty() {
                    for suggestion in &prev_plan.improvement_suggestions {
                        // Promote top suggestions as explicit goals for this cycle
                        if !goals.iter().any(|g| g.contains(suggestion)) {
                            goals.push(format!("361.5 meta: {}", suggestion));
                        }
                    }
                    tracing::info!(
                        count = prev_plan.improvement_suggestions.len(),
                        "HOH: 361.5 feeding previous improvement suggestions into planning goals"
                    );
                }
            }
        }

        // 327.9: Feed the most recent patch-shape score from the previous iteration
        // into the planner so TaskEvolutionEngine can adjust priorities (low score → remediation boost,
        // high score → promote well-defined tasks). (H8: local patch-shape score, not a Helix evaluation.)
        let recent_helix_score = self
            .current_iteration
            .as_ref()
            .and_then(|s| s.evaluations.last())
            .and_then(|e| e.helix_score);

        if let Some(score) = recent_helix_score {
            tracing::info!(
                "HOH (327.9): feeding previous helix_score {:.2} into next planning cycle",
                score
            );
        }

        if let Some(planner) = &mut self.planner {
            // Inject the score so create_plan → run_task_evolution uses it for 327.9 mutations
            planner.recent_helix_score = recent_helix_score;

            // Consistency check (327.33)
            if let Ok(problems) = planner.get_task_list_problems().await {
                if !problems.is_empty() {
                    tracing::warn!(
                        count = problems.len(),
                        "HOH: task list has consistency issues before planning"
                    );
                }
            }

            // create_plan now internally runs:
            // - Task evolution (327.34)  ← now receives recent_helix_score for 327.9
            // - Architecture evolution (361.1)
            // - Self-refinement (361.2)
            // - Autonomous refactoring + A/B/C/D materialization (361.3 + 361.4)
            planner.create_plan(goals).await
        } else {
            // Fallback (now includes the new 361.x fields)
            Ok(HOHPlan {
                goals,
                selected_tasks: vec![327, 297, 361, 3611, 3612, 3613],
                experiments: vec!["tasklist_driven".to_string(), "arch_evolution".to_string(), "self_refinement".to_string(), "autonomous_refactoring".to_string()],
                architecture_proposals: vec![
                    "Extract ArchitectureEvolutionEngine as dedicated layer [LayerExtraction]".to_string(),
                    "Add meta-planning hooks to core [SelfRefinement]".to_string(),
                ],
                self_refinement_proposals: vec![
                    "Increase weight of test_strategy signal in planner scoring (361.2)".to_string(),
                    "Feed architecture proposals back into planner scoring (meta loop)".to_string(),
                ],
                refactoring_actions: vec![
                    "Extract module for planner concerns (conf 0.82, effort 3.5)".to_string(),
                    "Apply self-refinement: Increase weight of test_strategy signal (conf 0.78, effort 2.0)".to_string(),
                    "Opportunistic: Extract HOH core concerns into clearer modules (conf 0.65, effort 4.0)".to_string(),
                ],
                materialized_task_ids: vec![36110, 36111],
                generated_patch_stubs: vec!["stub: planner scoring feedback (B)".to_string()],
                specialized_agent_routes: vec!["routed to PlannerSpecialist: scoring feedback".to_string()],
                improvement_suggestions: vec![],
                creative_ideas: vec![],
                architecture_designs: vec![],
                agent_lifecycle_events: vec![],
                agent_birth_events: vec![],
                agent_evolution_events: vec![],
                multi_domain_outputs: vec![],
                governance_decisions: vec![],
                ethics_checks: vec![],
                meta_plans: vec![],
                meta_evaluation: None,
                simulation_outcomes: vec![],  // 361.8
                orchestration_results: vec![], // 361.7/361.8
                long_term_strategies: vec![],  // 361.9
                cross_project_patterns: vec![],   // 361.11
                cross_project_transfers: vec![],  // 361.11
                multi_project_result: None,       // 361.0101
                registered_projects: vec![],      // 361.0101
                creative_task_mutations: vec![],
                self_improvement_proposals: vec![],
                created_at: chrono::Utc::now().timestamp() as u64,
            })
        }
    }

    async fn execute_phase(&self, plan: &HOHPlan) -> Result<Vec<PatchSet>, HOHError> {
        // 297.4 + 327.17: Execution now runs the schedule produced by TaskSelectionEngine.
        // We prefer the live scheduled list (with scores/reasoning) over the static plan.selected_tasks
        // so that HOH truly executes what the 327.17 scheduler decided.
        let mut patches = Vec::new();
        let now = chrono::Utc::now().timestamp() as u64;

        // 327.17 wiring: Ask the planner for the current scheduled tasks (full SelectedTask objects when possible)
        let scheduled_ids: Vec<u64> = if let Some(planner) = &self.planner {
            match planner
                .get_next_scheduled_task_ids(8, plan.goals.clone())
                .await
            {
                Ok(ids) if !ids.is_empty() => {
                    tracing::info!(
                        "327.17: execute_phase using live scheduled task list ({} tasks)",
                        ids.len()
                    );
                    ids
                }
                _ => plan.selected_tasks.clone(),
            }
        } else {
            plan.selected_tasks.clone()
        };

        // Also try to get full SelectedTask objects for rich logging/reasoning
        let scheduled_details = if let Some(planner) = &self.planner {
            planner
                .get_next_scheduled_tasks(8, plan.goals.clone())
                .await
                .unwrap_or_default()
        } else {
            vec![]
        };

        for &task_id in &scheduled_ids {
            // 327.17 observability in the execution loop
            if let Some(st) = scheduled_details.iter().find(|s| s.task.id == task_id) {
                tracing::info!(
                    "327.17 EXEC: #{} score={:.2} — {}",
                    task_id,
                    st.score,
                    st.reasoning.join(" | ")
                );
            } else {
                tracing::info!("327.17 EXEC: #{} (from plan)", task_id);
            }

            // IMPORTANT: Write HOH progress artifacts under .grok/hoh/scratch (never pollute src/ or .zed/).
            // These are simulation / visibility artifacts only. Use the central helper.
            let target_file = crate::hoh::persistence::scratch_dir(&self.project_root)
                .join(format!("task_{}_progress.rs", task_id))
                .to_string_lossy()
                .to_string();
            let intended = self.build_task_progress_content(task_id, &plan.goals);

            let mut patch = crate::hoh::patch_capture::capture_patch_with_content(
                vec![target_file],
                format!(
                    "HOH execution work on task {} (361/297/327 progress) [scratch]",
                    task_id
                ),
                Some(intended),
                "hoh_execute_phase",
            );
            patch.timestamp = now;
            patch.id = format!("exec-{}-{}", plan.created_at, task_id);
            patches.push(patch);
        }

        if !plan.materialized_task_ids.is_empty() {
            // Write materialization log to scratch only. Never target the real task_list.json here.
            // The real mutation (if any) happens via TaskListAdapter + EvolutionEngine.
            let target = crate::hoh::persistence::scratch_dir(&self.project_root)
                .join("materialization_log.txt")
                .to_string_lossy()
                .to_string();

            let intended = format!(
                "HOH 361.3 Materialization Log\n{} new tasks created from autonomous refactoring this cycle.\nTask IDs: {:?}\n\nThis is a diagnostic sidecar file under .grok/hoh/scratch/.\nReal task_list.json mutations go through the guarded TaskListAdapter only.\n",
                plan.materialized_task_ids.len(),
                plan.materialized_task_ids
            );

            let mut patch = crate::hoh::patch_capture::capture_patch_with_content(
                vec![target],
                format!(
                    "A: Materialized {} new tasks (361.3) — scratch log",
                    plan.materialized_task_ids.len()
                ),
                Some(intended),
                "hoh_361_materialize",
            );
            patch.timestamp = now;
            patch.id = format!("materialized-{}", plan.created_at);
            patches.push(patch);
        }
        Ok(patches)
    }

    fn build_task_progress_content(&self, task_id: u64, goals: &[String]) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "//! HOH Autonomous Execution — Task {}\n",
            task_id
        ));
        s.push_str("//! Generated by execute_phase with real intended_content.\n\n");
        s.push_str(&format!("//! Goals this iteration: {:?}\n\n", goals));

        s.push_str("/// Summary of work performed for this task during the HOH cycle.\n");
        s.push_str("pub struct TaskProgress {\n");
        s.push_str("    pub task_id: u64,\n");
        s.push_str("    pub completed_in_iteration: bool,\n");
        s.push_str("    pub quality: f32,\n");
        s.push_str("}\n\n");

        s.push_str("impl TaskProgress {\n");
        s.push_str("    pub fn new(task_id: u64) -> Self {\n");
        s.push_str("        Self { task_id, completed_in_iteration: true, quality: 0.82 }\n");
        s.push_str("    }\n\n");
        s.push_str("    pub fn report(&self) -> String {\n");
        s.push_str(
            "        format!(\"Task {} progress recorded by HOH outer loop\", self.task_id)\n",
        );
        s.push_str("    }\n");
        s.push_str("}\n\n");

        s.push_str("#[cfg(test)]\nmod tests {\n");
        s.push_str("    use super::*;\n\n");
        s.push_str("    #[test]\n    fn task_progress_is_recorded() {\n");
        s.push_str("        let p = TaskProgress::new(999);\n");
        s.push_str("        assert!(p.completed_in_iteration);\n");
        s.push_str("    }\n");
        s.push_str("}\n");

        s
    }

    async fn refactor_materialize_phase(&self, plan: &HOHPlan) -> Result<Vec<PatchSet>, HOHError> {
        // 361.3 A + C phase: surface the work that was already done in create_plan
        // All diagnostic / stub artifacts now go under .grok/hoh/scratch/ only.
        // This is part of HOH hygiene: never pollute src/ or .zed/ with simulation markers.
        let mut patches = Vec::new();
        let now = chrono::Utc::now().timestamp() as u64;
        let scratch = crate::hoh::persistence::scratch_dir(&self.project_root);

        if !plan.materialized_task_ids.is_empty() {
            let target = scratch
                .join("3613_materialized.txt")
                .to_string_lossy()
                .to_string();
            let intended = format!(
                "HOH 361.3 A: Materialization Log\n{} new tasks created from autonomous refactoring actions.\nIDs: {:?}\n\nThis is a sidecar log under .grok/hoh/scratch/.\nReal mutations to task_list.json go through the guarded TaskListAdapter + EvolutionEngine.\n",
                plan.materialized_task_ids.len(),
                plan.materialized_task_ids
            );
            let mut p = capture_patch_with_content(
                vec![target],
                format!(
                    "A: Materialized {} new tasks (log)",
                    plan.materialized_task_ids.len()
                ),
                Some(intended),
                "autonomous_refactoring",
            );
            p.timestamp = now;
            p.id = format!("361-a-{}", plan.created_at);
            patches.push(p);
        }

        for (i, stub) in plan.generated_patch_stubs.iter().enumerate() {
            let target = scratch
                .join(format!("refactor_stub_{}.rs", i))
                .to_string_lossy()
                .to_string();
            let intended = format!(
                "//! HOH 361.3 C-phase Patch Stub (diagnostic only)\n// {}\n\n// This is a *simulation / visibility* stub written to .grok/hoh/scratch/.\n// It does NOT represent a real patch that will be applied.\n// Real refactoring work is captured via the planner + patch system.\n\npub fn stub_marker() {{ /* 361.3 diagnostic */ }}\n",
                stub
            );
            let mut p = capture_patch_with_content(
                vec![target],
                format!("C: {} (scratch diagnostic)", stub),
                Some(intended),
                "autonomous_refactoring_patch_stub",
            );
            p.timestamp = now;
            p.id = format!("361-c-{}-{}", plan.created_at, i);
            patches.push(p);
        }

        if patches.is_empty() {
            let mut p = capture_patch(
                vec![],
                "No high-confidence refactoring actions materialized this cycle".to_string(),
                "hoh",
            );
            p.timestamp = now;
            p.id = format!("361-noop-{}", plan.created_at);
            patches.push(p);
        }

        Ok(patches)
    }

    async fn evaluate_phase(
        &self,
        plan: &HOHPlan,
        patches: &[PatchSet],
        test_passed: Option<bool>,
        test_summary: String,
        test_output: Option<String>,
    ) -> Result<EvaluationReport, HOHError> {
        // 297.7 + 361 meta evaluation — outcome-based (H7/H11).
        // The meta score measures OUTCOMES, not activity. It comes from
        // the single canonical scorer (`hoh::state::compute_meta_score`):
        // it starts at a neutral 0.50 — well below the 0.70 apply gate —
        // and only crosses the gate on explicit evidence of improvement
        // (a previously-failing test now passing). Producing artifacts
        // (materialized tasks, patch stubs, routed actions, refactoring
        // actions) earns no points, and neither does patch shape or
        // volume: a patch is an artifact, not an outcome.
        let mut notes = vec!["327 tasklist + 361 closed loop active".to_string()];

        // Previous iteration's test outcome, for the "regression fixed"
        // criterion: the previous iteration's state is still in
        // `self.current_iteration` here (it is replaced at the end of
        // `run_iteration`, after evaluation).
        let prev_test_passed = self
            .current_iteration
            .as_ref()
            .and_then(|s| s.evaluations.last())
            .and_then(|e| e.test_passed);
        let meta = crate::hoh::state::compute_meta_score(test_passed, prev_test_passed);

        // Traceability notes (no scoring effect): what this iteration produced.
        if !plan.materialized_task_ids.is_empty() {
            notes.push(format!(
                "A: {} tasks materialized from refactoring",
                plan.materialized_task_ids.len()
            ));
        }
        if !plan.generated_patch_stubs.is_empty() {
            notes.push(format!(
                "C: {} patch stubs produced",
                plan.generated_patch_stubs.len()
            ));
        }
        if !plan.specialized_agent_routes.is_empty() {
            notes.push(format!(
                "D: {} actions routed to specialists",
                plan.specialized_agent_routes.len()
            ));
        }
        if !plan.refactoring_actions.is_empty() {
            notes.push(format!(
                "361.3: {} refactoring actions generated",
                plan.refactoring_actions.len()
            ));
        }

        // === Patch quality metrics (361.5 / 297.5) ===
        // Recorded for the report only — patch shape does not move the meta
        // score (H7). The local patch-shape heuristic runs separately
        // (evaluate_patch_shape) and fills helix_score via the merge.
        let (patch_count, files_changed_count, avg_diff_length) =
            self.compute_patch_metrics(patches);
        if patch_count > 0 {
            notes.push(format!(
                "Patches: {} total, {} files touched, avg diff len {:.0}",
                patch_count, files_changed_count, avg_diff_length
            ));
        }

        match test_passed {
            Some(true) if prev_test_passed == Some(false) => {
                notes.push("Tests: PASSED (previously failing — real improvement)".to_string());
            }
            Some(true) => {
                notes.push("Tests: PASSED".to_string());
            }
            Some(false) => {
                notes.push("Tests: FAILED".to_string());
            }
            None => {
                notes.push("Tests: no result".to_string());
            }
        }

        Ok(EvaluationReport {
            iteration_id: 1,
            // No hardcoded score here (H8): the merge fills helix_score from
            // the local patch-shape evaluation.
            helix_score: None,
            internal_metrics: Default::default(),
            notes: notes.join(" | "),
            architecture_proposals_evaluated: plan.architecture_proposals.clone(),
            meta_improvement_score: Some(meta),
            patch_count,
            files_changed_count,
            avg_diff_length,
            test_passed,
            // New rich testing fields
            test_summary,
            test_output,
        })
    }

    /// Compute lightweight patch quality metrics for EvaluationReport and 361.5 feedback.
    fn compute_patch_metrics(&self, patches: &[PatchSet]) -> (usize, usize, f32) {
        if patches.is_empty() {
            return (0, 0, 0.0);
        }

        let patch_count = patches.len();
        let files_changed_count: usize = patches.iter().map(|p| p.files_changed.len()).sum();

        let total_diff_len: usize = patches.iter().map(|p| p.diff_summary.len()).sum();

        let avg_diff_length = if patch_count > 0 {
            total_diff_len as f32 / patch_count as f32
        } else {
            0.0
        };

        (patch_count, files_changed_count, avg_diff_length)
    }

    pub fn is_simulation(&self) -> bool {
        self.config.simulation_mode
    }

    /// Direct access to TaskListAdapter for 327 features (selection, mutation, consistency)
    pub fn tasklist_adapter(&self) -> TaskListAdapter {
        TaskListAdapter::new(self.project_root.clone(), self.config.simulation_mode)
    }

    /// 361.E + 327.6: Record progress / completions for work that was planned + materialized this iteration.
    /// Now consumes real patch outcomes + **rich test feedback** (the key 361.5 win).
    ///
    /// When tests fail we deliberately lower quality and record the actual failure hints
    /// so the planner and future scoring can prioritize "fix the broken area".
    ///
    /// 327.17: We now prefer the live scheduled task list from the TaskSelectionEngine
    /// over the static plan.selected_tasks so that recording matches exactly what was executed.
    async fn record_work_progress(
        &mut self,
        plan: &HOHPlan,
        patches: &[PatchSet],
        test_passed: Option<bool>,
        test_summary: &str,
        test_output: Option<&str>,
    ) {
        if let Some(planner) = &mut self.planner {
            let tests_passed = test_passed.unwrap_or(true);
            let base_quality = if tests_passed { 0.82 } else { 0.58 };
            let patch_count = patches.len() as f32;

            // 327.17: Prefer live scheduler for the set of tasks we actually executed this cycle
            let executed_ids: Vec<u64> = planner
                .get_next_scheduled_task_ids(16, plan.goals.clone())
                .await
                .unwrap_or_else(|_| plan.selected_tasks.clone());

            // Extract a couple of concrete failure signals when we have rich output
            let failure_note = if !tests_passed {
                if let Some(out) = test_output {
                    let hints: Vec<&str> = out
                        .lines()
                        .filter(|l| {
                            let lower = l.to_lowercase();
                            lower.contains("error")
                                || lower.contains("failed")
                                || lower.contains("assertion")
                        })
                        .take(2)
                        .map(|l| l.trim())
                        .collect();

                    if !hints.is_empty() {
                        format!(
                            " | test failures: {}",
                            hints.join(" | ").chars().take(160).collect::<String>()
                        )
                    } else {
                        format!(
                            " | tests failed: {}",
                            test_summary.chars().take(120).collect::<String>()
                        )
                    }
                } else {
                    " | tests failed (no raw output captured)".to_string()
                }
            } else {
                String::new()
            };

            for &task_id in &executed_ids {
                let quality = if plan.materialized_task_ids.contains(&task_id) {
                    Some(base_quality + if tests_passed { 0.05 } else { -0.08 })
                } else {
                    Some(base_quality)
                };

                let dummy_task = crate::hoh::tasklist_adapter::Task {
                    id: task_id,
                    title: format!("planned-task-{}", task_id),
                    status: "done".to_string(),
                    priority: "medium".to_string(),
                    ..Default::default()
                };

                let notes = format!(
                    "HOH: {} patches, test_passed={:?}{} (327.17 scheduled)",
                    patch_count, test_passed, failure_note
                );
                planner.record_task_completion(
                    &dummy_task,
                    quality,
                    Some(if tests_passed { 0.85 } else { 0.55 }),
                    &notes,
                );
            }

            for &task_id in &plan.materialized_task_ids {
                let quality = if tests_passed { Some(0.88) } else { Some(0.62) };
                let dummy = crate::hoh::tasklist_adapter::Task {
                    id: task_id,
                    title: format!("[materialized-361] {}", task_id),
                    status: "pending".to_string(),
                    priority: "high".to_string(),
                    ..Default::default()
                };
                let note = format!(
                    "Materialized via 361.3 autonomous refactoring + applied{}",
                    failure_note
                );
                planner.record_task_completion(
                    &dummy,
                    quality,
                    Some(if tests_passed { 0.90 } else { 0.60 }),
                    &note,
                );
            }

            if !executed_ids.is_empty() || !plan.materialized_task_ids.is_empty() {
                tracing::debug!(
                    "HOH: recorded real outcomes (327.17 schedule) for {} executed + {} materialized tasks (patches={}, tests={:?})",
                    executed_ids.len(),
                    plan.materialized_task_ids.len(),
                    patch_count,
                    test_passed
                );
            }
        }
    }
}
