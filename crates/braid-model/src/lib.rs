//! Domain model for `ContextBraid`: agent session payloads, workspace shapes,
//! local configuration and the tab-to-repository matching engine.
//!
//! Split out of `braid-core` by the workspace restructure
//! (`docs/milestones/M1.md`). This crate is pure domain logic: it must never
//! depend on Apple frameworks, `libc`, or the Tokio runtime.

pub mod agent_registry;
/// The M131 artifact model (`docs/milestones/M131.md` T1).
pub mod artifact;
pub mod config;
pub mod config_edit;
pub mod config_layers;
pub mod config_notify;
pub mod config_v2;
pub mod corrections;
pub mod datafile;
pub mod discovery;
pub mod domain;
pub mod issues;
pub mod match_signals;
pub mod match_v2;
pub mod matching;
pub mod projects;
/// M209 (`docs/milestones/M209.md`): remote host trust registry.
pub mod remote_host;
pub mod session_identity;
pub mod status_machine;
pub mod task_machine;
pub mod turn;

pub use agent_registry::{AgentProcessEvent, AgentSignature, AgentSignatureRegistry};
pub use config::{BraidConfig, CustomEditor, RepoRootSpec, TerminalsConfig, default_run_dir};
pub use corrections::{
    AliasEntry, ConversationKey, CorrectionAction, CorrectionLayer, LearnedAliases, MatchCorrection,
};
pub use discovery::{git_root_containing, scan_repos};
pub use domain::{
    AdapterHealth, AdapterHealthState, AgentStatus, BranchCiCheck, BranchCiPayload,
    ChildRepoPayload, CiRunJobPayload, CiRunPayload, ForgeCapabilitiesPayload,
    ForgeFreshnessPayload, IssueLinkPayload, MergedPr, PrEventPayload, PrPayload, ProjectWorkspace,
    SubProjectPayload, TabContextPayload, TabMatchDetail, TaskHints, TaskPhase, WindowBounds,
};
pub use issues::{IssueKey, IssueLinkConfig, IssueSystem, issue_key_prefixes, parse_issue_keys};
pub use match_v2::{
    MatchCandidate, MatchContext, MatchDecision, MatchOutcome, RepoIntel, RepoRecency, match_tab_v2,
};
pub use matching::match_tab_to_repo;
pub use projects::{
    CO_EDIT_MIN_WEIGHT, ProjectBinding, ProjectDirectory, ProjectError, ProjectGroup,
    ProjectRefPayload, RepoDescriptor, suggest_groups,
};
pub use session_identity::{
    SESSION_STALE_AFTER_MS, SESSION_TTL_MS, SESSION_TURNS_CAP, SessionKind, SessionRecord,
    SessionStatus, TurnStamp, compose_session_id,
};
pub use status_machine::{
    AttentionKind, CompletionKind, MachineConfig, MachineOutcome, ObservedKind, ObservedStatus,
    Source, StatusMachineV2, StatusObservation, StatusV2,
};
pub use task_machine::TaskMachineV1;
pub use turn::TurnEvent;
