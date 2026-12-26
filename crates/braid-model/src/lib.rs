//! Domain model for `ContextBraid`: agent session payloads, workspace shapes,
//! local configuration and the tab-to-repository matching engine.
//!
//! Split out of `braid-core` by the workspace restructure
//! (`docs/milestones/M1.md`). This crate is pure domain logic: it must never
//! depend on Apple frameworks, `libc`, or the Tokio runtime.

/// The M179 action-library model (`docs/milestones/M179.md` T2): the
/// safety classification, parameter schema and preview shape for the
/// curated set of actions the daemon's action library resolves.
pub mod actions;
pub mod agent_registry;
/// The M185 session-analytics model (`docs/milestones/M185.md` T1):
/// privacy-safe aggregate records derived from the M177 event catalogue.
pub mod analytics;
/// The M191 stuck-agent and anomaly-detection model
/// (`docs/milestones/M191.md` T1/T3): the anomaly classification, the
/// signal taxonomy, the sensitivity configuration and the suggestion
/// shape the daemon's anomaly detector emits.
pub mod anomaly;
/// The M131 artifact model (`docs/milestones/M131.md` T1).
pub mod artifact;
/// The M116 attention model (`docs/milestones/M116.md` T1): the
/// `AttentionItem{session, reason, since, state}` queue entry, its
/// `new|seen|snoozed|resolved` state machine and the total inbox ordering
/// the list and the jump share.
pub mod attention;
/// The M180 action-sandboxing model (`docs/milestones/M180.md` T1/T2):
/// the per-rule capability declaration a rule pack ships, the consent
/// fingerprint that detects capability drift, and the validation that
/// rejects a capability model the sandbox cannot honour.
pub mod capabilities;
/// The M182 CI-failure-to-agent-loop model
/// (`docs/milestones/M182.md` T1/T2/T3): the failure context pack, the
/// loop-guard configuration, the proposal shape and the fix-success
/// metrics the daemon's CI loop emits when a CI run fails on an agent's
/// branch.
pub mod ci_loop;
/// The M187 outcome-linked agent comparison engine
/// (`docs/milestones/M187.md`): per-agent rate statistics with 95% Wilson
/// intervals, the A1 minimum-sample floor, the T2 task tags + caveats and
/// the T3 per-repo views + CSV export.
pub mod compare;
pub mod config;
pub mod config_edit;
pub mod config_layers;
pub mod config_notify;
/// The M96 settings-provenance model (`docs/milestones/M96.md` T1):
/// per-section source layers over the M14 layered loader, the honest
/// "which layer supplied this value" the settings panes render.
pub mod config_provenance;
pub mod config_storage;
pub mod config_v2;
pub mod corrections;
pub mod datafile;
pub mod discovery;
pub mod domain;
/// The M177 event catalogue (`docs/milestones/M177.md` T1): the typed,
/// versioned, replayable internal event stream the daemon's event bus,
/// rules, analytics, plugins and the local API consume.
pub mod event_catalogue;
/// The M151 fan-out prompting and comparison model
/// (`docs/milestones/M151.md`): the pure plan/guardrail engine, the
/// aggregated-status fold and the variant comparison the daemon's
/// fan-out runner drives.
pub mod fanout;
pub mod insights;
pub mod issues;
/// M190 (`docs/milestones/M190.md`): the opt-in local vocabulary-
/// embedding signal feeding the M69 matcher as a weak topical channel.
pub mod match_embedding;
pub mod match_signals;
pub mod match_v2;
pub mod matching;
/// The M152 session-notes model (`docs/milestones/M152.md` T1/T2): the
/// Markdown note and bookmark documents, the bookmark-kind vocabulary
/// and the deterministic T2 auto-linker that derives commit/PR link
/// metadata from a note body.
pub mod notes;
/// The M110 notification policy engine (`docs/milestones/M110.md` T1/T2):
/// the policy scopes, kinds, conditions and actions, the decision type
/// with its recorded reasons and the pure `evaluate` function the
/// daemon's delivery paths gate every notification through.
pub mod notify_policy;
/// The M202 plugin-architecture model (`docs/milestones/M202.md`
/// T1/T3): the plugin manifest, its declared capabilities and limits,
/// the extension points it provides, the consent fingerprint and the
/// EdDSA manifest signature the daemon's plugin host gates on.
pub mod plugins;
pub mod projects;
/// M193 (`docs/milestones/M193.md`): usage-limit and rate-limit
/// awareness — the locale-aware banner parser and the per-platform
/// reset schedule with once-semantics.
pub mod rate_limit;
/// The M204 signed adapter and plugin registry
/// (`docs/milestones/M204.md` T1/T2/T3): the static signed index, the
/// fail-closed verifier (signature, epoch rollback protection,
/// transparency chain, kill switch) and the update planner that keeps
/// adapter packs auto-updatable while plugins stay approval-gated.
pub mod registry;
pub mod relevance;
/// M209 (`docs/milestones/M209.md`): remote host trust registry.
pub mod remote_host;
/// The M129 usability-study instrument (`docs/milestones/M129.md` T1/T2,
/// A1/A2): the standard Brooke SUS arithmetic, the task-success fold and
/// the findings-ledger model behind `braid research` — pure domain, the
/// filesystem edges live in the CLI.
pub mod research;
/// The M159 review-queue model (`docs/milestones/M159.md`): the
/// keyboard-driven triage queue for finished agent work — the
/// [`review_queue::ReviewQueueItem`] row with its total ordering key
/// (repo focus, CI status, age), the [`review_queue::QueueDecision`]
/// vocabulary and the T2 time-box state machine — one wire shape for the
/// daemon's `queue.*` methods and every client.
pub mod review_queue;
/// The M178 rules-engine model (`docs/milestones/M178.md` T1): the
/// declarative trigger → condition → action DSL the daemon's rules
/// engine evaluates against the M177 event catalogue.
pub mod rules;
/// The M183 time, Focus and calendar-aware automation model
/// (`docs/milestones/M183.md` T1/T2/T3): the privacy-safe context
/// snapshot, the provider seam, the T2 condition set
/// (`in_meeting()`, `focus_is("Work")`, `after("18:00")`) and the
/// pure context gate the daemon's schedule guard evaluates against
/// the M178 rules engine's firings.
pub mod schedule;
pub mod session_identity;
/// The M184 shell-integration and command-completion-tracking model
/// (`docs/milestones/M184.md` T1/T2): the prompt-report shape, the
/// rc-install plan, the long-command threshold config and the
/// command-completion notification the daemon's shell integrator +
/// command tracker emit.
pub mod shell;
/// The M98 global-shortcut model (`docs/milestones/M98.md`): the action
/// vocabulary, the accelerator grammar and the duplicate-binding scan the
/// `[shortcuts]` config section and the app's hotkey service share.
pub mod shortcuts;
/// The M113 snooze vocabulary (`docs/milestones/M113.md` T2): the preset
/// enum the notification actions (`braid-platform`) and the `repo.snooze`
/// protocol params (`braid-proto`) share — one enum, one wire shape.
pub mod snooze;
/// The M194 standup engine (`docs/milestones/M194.md` T1/T3): the
/// store-free input/report shapes, the project-and-issue grouping, the
/// day/week windows and the schedule/due math, all pure functions of
/// their input (A2) and metadata-only (A1).
pub mod standup;
/// The M194 renderers (`docs/milestones/M194.md` T2): the Markdown,
/// Slack-style and release-notes-draft formats over
/// [`standup::StandupReport`] with injected frame copy and the optional
/// M188 phrasing hook.
pub mod standup_render;
pub mod status_machine;
/// The M156 retention/cleanup decision core (`docs/milestones/M156.md`):
/// the storage-view categories, the usage snapshot facts and the pure
/// [`storage_policy::plan_cleanup`] the janitor, the `storage.*` wire
/// methods and the `braid storage` verb fold into their real edges.
pub mod storage_policy;
/// The M192 proactive-suggestions model (`docs/milestones/M192.md`
/// T1/T2/T3): the suggestion-kind and candidate shapes, the fatigue
/// configuration (per-type budgets, cooldowns, the global weekly cap
/// and off switch) and the pure admit/record state machine the
/// daemon's suggestion advisor drives.
pub mod suggestions;
/// The M188 on-device summarization model (`docs/milestones/M188.md`
/// T1/T2/T3): the summary-kind vocabulary, the strict opt-in feature
/// gate (T1), the [`ModelRuntime`] abstraction (Foundation/MLX/llama.cpp
/// with provenance and checksum), the token/time budgets (T2), the
/// prompt templates operating on user-approved metadata (T2) and the
/// deterministic [`HeuristicRuntime`] fallback (T3) the daemon's
/// summarizer drives.
///
/// [`ModelRuntime`]: summarize::ModelRuntime
/// [`HeuristicRuntime`]: summarize::HeuristicRuntime
pub mod summarize;
/// The M207 multi-Mac sync domain model (`docs/milestones/M207.md`):
/// vector clocks, the syncable category catalogue (T2: never sessions,
/// artifacts or logs) and the LWW-by-key record merge.
pub mod sync;
pub mod task_machine;
pub mod turn;

pub use actions::{ActionSpec, ParamSpec, SafetyClass, builtin_action, builtin_actions};
pub use agent_registry::{AgentProcessEvent, AgentSignature, AgentSignatureRegistry};
pub use capabilities::{
    AllowedBinary, BRAID_EXECUTOR, CapabilityError, CapabilityErrorKind, CapabilityFingerprint,
    CapabilityModel, DEFAULT_OUTPUT_LIMIT_BYTES, DEFAULT_TIMEOUT_MS, MAX_ALLOWED_BINARIES,
    MAX_ENV_SCRUB_KEYS, MAX_NETWORK_HOSTS, MAX_OUTPUT_LIMIT_BYTES, MAX_TIMEOUT_MS, MAX_WRITE_DIRS,
    validate as validate_capabilities,
};
pub use ci_loop::{
    AttemptDecision, CiFailureContext, CiLoopConfig, CiLoopMetrics, CiLoopOutcome, CiLoopProposal,
    DenyReason, FailedCheck,
};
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
pub use event_catalogue::{
    CATALOGUE_VERSION, Event, EventEnvelope, EventKind, EventSubject, SubjectKind,
};
pub use issues::{IssueKey, IssueLinkConfig, IssueSystem, issue_key_prefixes, parse_issue_keys};
pub use match_embedding::{
    EMBEDDING_DIM, EMBEDDING_FLOOR, EMBEDDING_SIGNAL_WEIGHT, EmbeddingHit, RepoEmbeddings,
};
pub use match_v2::{
    MatchCandidate, MatchContext, MatchDecision, MatchOutcome, RepoIntel, RepoRecency, match_tab_v2,
};
pub use matching::match_tab_to_repo;
pub use projects::{
    CO_EDIT_MIN_WEIGHT, ProjectBinding, ProjectDirectory, ProjectError, ProjectGroup,
    ProjectRefPayload, RepoDescriptor, suggest_groups,
};
pub use rate_limit::{
    PendingReset, RateLimitNotice, RateLimitSchedule, ResetDue, ResetTimeOfDay, SUPPORTED_LOCALES,
    detect_limit_banner, next_reset_epoch_ms, parse_limit_banner, parse_reset_time,
};
pub use rules::{
    ActionRef, Condition, MAX_RULES, Rule, RuleError, RuleErrorKind, Scope, Span, Throttle,
    Trigger, validate,
};
pub use schedule::{
    AccessState, ConditionResult, ContextGate, ContextSnapshot, FakeProvider,
    FocusCalendarProvider, FocusMode, GateOutcome, ScheduleCondition, ScheduleError, TimeOfDay,
    evaluate_conditions,
};
// NOTE: `schedule::DenyReason` is intentionally *not* re-exported at
// the crate root — `ci_loop::DenyReason` (the M182 loop-guard deny
// reason) already holds that name. The schedule gate's deny reason
// stays `braid_model::schedule::DenyReason`.
pub use session_identity::{
    SESSION_STALE_AFTER_MS, SESSION_TTL_MS, SESSION_TURNS_CAP, SessionKind, SessionRecord,
    SessionStatus, TurnStamp, compose_session_id,
};
pub use shell::{CommandNotification, LongCommandConfig, PromptReport, RcInstallPlan, ShellKind};
pub use status_machine::{
    AttentionKind, CompletionKind, MachineConfig, MachineOutcome, ObservedKind, ObservedStatus,
    Source, StatusMachineV2, StatusObservation, StatusV2,
};
pub use suggestions::{
    Budget, DAY_MS, FatigueConfig, FatigueState, ProactiveSuggestion, SuggestionCandidate,
    SuggestionKind, SuggestionOutcome, SuggestionSource, VecCandidateSource, WEEK_MS,
};
pub use summarize::{
    ApprovedMetadata, HeuristicRuntime, ModelProvenance, ModelRuntime, ModelSource, SummaryError,
    SummaryFeatureGate, SummaryKind, SummaryOutput, SummaryRequest, TokenBudget, estimate_tokens,
};
pub use task_machine::TaskMachineV1;
pub use turn::TurnEvent;
