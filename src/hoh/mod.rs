//! Harness-of-Harness (HOH) - Multi-Day Autonomous Development Outer Loop
//!
//! This module implements the outer orchestration layer for long-running,
//! self-improving development cycles. HOH plans, delegates to the inner
//! Grok-CLI harness, captures patches, evaluates, and iterates.

pub mod agent_evolution;
pub mod agent_lifecycle;
pub mod agent_skill_evolution;
pub mod architecture_evolution;
pub mod autonomous_refactoring;
pub mod cli;
pub mod continual_improvement;
pub mod creativity;
pub mod cross_project_knowledge;
pub mod ethics;
pub mod evolution_engine;
pub mod generative_designer;
pub mod governance;
pub mod helix;
pub mod iteration_folders;
pub mod long_term_strategy;
pub mod meta_evaluation;
pub mod meta_planning;
pub mod multi_agent;
pub mod multi_agent_collaboration;
pub mod multi_agent_orchestrator;
pub mod multi_agent_simulation;
pub mod multi_domain;
pub mod multi_project_orchestrator;
pub mod okf_tasklist_sync;
pub mod outer_loop;
pub mod patch_applier;
pub mod patch_capture;
pub mod persistence;
pub mod planner;
pub mod recovery;
pub mod safety;
pub mod simulation;
pub mod specialized_agents;
pub mod state;
pub mod task_completion_tracker;
pub mod task_dependency_graph;
pub mod task_mutation;
pub mod task_prioritization;
pub mod task_selection;
pub mod tasklist_adapter;
pub mod testing;
pub mod timeline;
pub mod tool_control;

// Task 327.x — TaskList Intelligence
pub mod task_agent_assignment;
pub mod task_completion_validator;
pub mod task_conflict_detector;
pub mod task_difficulty;
pub mod task_impact;
pub mod task_progress;
pub mod task_quality;
pub mod task_recovery_planner;
pub mod task_reward;
pub mod task_risk;
pub mod task_semantic;
pub mod tasklist_exporter;
pub mod tasklist_importer;
pub mod tasklist_telemetry;

// Task 361.x — Advanced Autonomy
pub mod agent_negotiation;
pub mod agent_personality;
pub mod api_evolution;
pub mod architecture_simulation;
pub mod architecture_stability;
pub mod autonomous_debugger;
pub mod codebase_health;
pub mod design_review;
pub mod doc_generator;
pub mod failure_prediction;
pub mod knowledge_compression;
pub mod knowledge_expansion;
pub mod knowledge_rewriting;
pub mod memory_consolidation;
pub mod patch_arbitration;
pub mod patch_fusion;
pub mod patch_optimizer;
pub mod patch_quality;
pub mod patch_risk;
pub mod patch_semantic_validation;
pub mod regression_recovery;
pub mod research_agent;
pub mod risk_planning;
pub mod self_improvement;
pub mod self_optimizer;
pub mod semantic_code;
pub mod test_generation;

// Task 297.x — HOH Core completions
pub mod conflict_resolver;
pub mod knowledge_injection;
pub mod llm_backend;
pub mod memory_integration;
pub mod resource_budget;
pub mod snapshot;
pub mod summary;
pub mod visualizer;

pub use agent_lifecycle::{
    AgentLifecycleManager, AgentMetrics, EcosystemHealth, LifecycleEvent, ManagedAgent,
    RetirementAction, RetirementDecision,
};
pub use architecture_evolution::{
    ArchitectureChangeType, ArchitectureEvolutionEngine, ArchitectureProposal,
};
pub use autonomous_refactoring::{
    AutonomousRefactoringEngine, RefactoringAction, RefactoringActionType,
};
pub use creativity::{CreativityEngine, CreativityIdea, IdeaSource};
pub use evolution_engine::TaskEvolutionEngine;
pub use generative_designer::{ArchitectureDesign, DesignSource, GenerativeArchitectureDesigner};
pub use okf_tasklist_sync::{OkfSyncProposal, OkfTaskListSyncer, proposals_to_mutations};
pub use outer_loop::HOHManager;
pub use specialized_agents::{
    AgentProfile as SpecializedAgentProfile, choose_profile_for_action,
    execute_with_specialized_agent,
};
pub use state::{IterationState, PatchSet};
pub use task_prioritization::{
    PrioritizationContext, PrioritizationWeights, PrioritySignals, RankedTask,
    TaskPrioritizationModel,
};
pub use task_selection::{SelectedTask, SelectionConfig, TaskSelectionEngine};
pub use tasklist_adapter::TaskListAdapter;
pub mod agent_birth;
pub use agent_birth::{AgentBirthSystem, AgentProfile, BirthEvent};
pub use agent_evolution::{AgentEvolutionSystem, EvolutionEvent};
pub use agent_skill_evolution::{AgentSkill, AgentSkillEvolutionSystem, AgentSkillPortfolio};
pub use conflict_resolver::{ConflictResolution, PatchConflict, detect_conflicts, resolve_all};
pub use cross_project_knowledge::{
    CrossProjectKnowledgeTransfer, CrossProjectTransfer, PatternType, TransferablePattern,
};
pub use ethics::EthicsEngine;
pub use governance::GovernanceEngine;
pub use knowledge_injection::{KnowledgeBundle, KnowledgeInjector, inject_knowledge};
pub use llm_backend::{BackendConfig, LLMBackend, get_model_for_phase};
pub use long_term_strategy::{LongTermStrategyEngine, Milestone, StrategicGoal, StrategyStatus};
pub use memory_integration::{HOHMemory, MemoryEntry, inject_into_plan};
pub use meta_evaluation::{MetaEvaluation, MetaEvaluationEngine};
pub use meta_planning::{MetaPlan, MetaPlanningEngine};
pub use multi_agent::{
    AgentContribution, AgentRole, MultiAgentRunner, assign_tasks_to_roles, default_roles,
    run_multi_agent_iteration,
};
pub use multi_agent_collaboration::{
    CollaborationIntent, CollaborationMessage, CollaborationSession, CollaborationStatus,
    MultiAgentCollaborationProtocol, SharedBlackboard,
};
pub use multi_agent_orchestrator::{
    MultiAgentOrchestrator, MultiAgentRequest, OrchestrationResult,
};
pub use multi_agent_simulation::{
    MultiAgentSimulator, SimulatedAgent, SimulationConfig, SimulationOutcome,
};
pub use multi_domain::{DomainOutput, MultiDomainReasoner};
pub use multi_project_orchestrator::{
    CrossProjectDependency, MultiProjectOrchestrationResult, MultiProjectOrchestrator,
    MultiProjectRequest, ProjectRef, ResourceAllocation,
};
pub use recovery::{
    FailureKind, RecoveryAction, RecoveryStrategy, choose_recovery_strategy, classify_failure,
    recover, recover_from_failure,
};
pub use resource_budget::{BudgetExceeded, ResourceBudget};
pub use simulation::{
    HOHSimulator, SimulationConfig as HOHSimulationConfig, SimulationEvent, SimulationResult,
};
pub use snapshot::{Snapshot, SnapshotKind, SnapshotManager};
pub use summary::{IterationSummary, format_summary, generate_summary, save_summary};
pub use visualizer::{print_iteration, render_history, render_iteration};

/// Top-level HOH configuration and entry points.
#[derive(Debug, Clone, Default)]
pub struct HOHConfig {
    pub simulation_mode: bool,
    pub max_iterations_per_day: u32,
    pub autonomy_level: AutonomyLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutonomyLevel {
    Observe,
    Propose,
    #[default]
    ExecuteWithApproval,
    FullAuto,
}
