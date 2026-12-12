//! The M177 event catalogue (`docs/milestones/M177.md`): a typed,
//! versioned, replayable internal event stream that rules, analytics,
//! plugins and the local API consume.
//!
//! > **T1.** Define the event catalogue (`session.started`,
//! > `turn.completed`, `needs_attention`, `artifact.received`,
//! > `artifact.applied`, `git.dirty`, `git.branch_changed`, `ci.failed`,
//! > `ci.passed`, `pr.review_requested`, `permission.changed`,
//! > `config.changed`) with JSON Schema and versioning.
//! > **T3.** Redaction at the source (events carry ids and metadata,
//! > never content).
//!
//! This module is pure domain: the [`Event`] enum is the catalogue, the
//! [`EventEnvelope`] is the persisted/replayed shape, and [`EventSubject`]
//! is the opaque, redacted subject handle. It must never depend on the
//! Tokio runtime or Apple frameworks (the crate boundary from
//! `docs/milestones/M1.md`). The daemon's [`EventBus`]
//! (`crates/braid-daemon/src/event_bus.rs`) wraps this catalogue with a
//! bounded broadcast ring and durable cursor replay over the
//! [`braid_store::BraidStore`] event log (T2).
//!
//! ## Versioning
//!
//! [`CATALOGUE_VERSION`] is bumped on any breaking change to the catalogue
//! shape (a renamed kind, a removed variant, a changed subject grammar).
//! Additive changes (a new variant) keep the version; the JSON `type`
//! discriminator lets consumers ignore unknown kinds forward-compatibly.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The event-catalogue schema version. Bumped only on a breaking shape
/// change (see the module docs); additive variants keep the version.
pub const CATALOGUE_VERSION: u32 = 1;

/// One kind in the M177 event catalogue (T1). The string discriminant
/// (`snake_case`) is the stable wire/JSON-Schema name consumers match on;
/// never rename an existing variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A session was first observed (`session.started`).
    SessionStarted,
    /// A session record changed (`session.updated`).
    SessionUpdated,
    /// The user archived a session (`session.archived`).
    SessionArchived,
    /// The TTL sweep expired a session (`session.expired`).
    SessionExpired,
    /// A working streak opened (`turn.started`).
    TurnStarted,
    /// A confirmed turn completed (`turn.completed`).
    TurnCompleted,
    /// A turn reached the needs-attention state (`needs_attention`).
    NeedsAttention,
    /// An artifact entered the inbox (`artifact.received`).
    ArtifactReceived,
    /// An artifact was applied into a worktree (`artifact.applied`).
    ArtifactApplied,
    /// A watched repo transitioned to dirty (`git.dirty`).
    GitDirty,
    /// A watched repo transitioned to clean (`git.clean`).
    GitClean,
    /// A watched repo's HEAD moved (`git.branch_changed`).
    GitBranchChanged,
    /// A CI run on a watched branch failed (`ci.failed`).
    CiFailed,
    /// A CI run on a watched branch passed (`ci.passed`).
    CiPassed,
    /// A pull request requested review (`pr.review_requested`).
    PrReviewRequested,
    /// A permission grant changed (`permission.changed`).
    PermissionChanged,
    /// A configuration value changed (`config.changed`).
    ConfigChanged,
}

impl EventKind {
    /// The stable `snake_case` wire name for this kind (T1, JSON Schema).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStarted => "session.started",
            Self::SessionUpdated => "session.updated",
            Self::SessionArchived => "session.archived",
            Self::SessionExpired => "session.expired",
            Self::TurnStarted => "turn.started",
            Self::TurnCompleted => "turn.completed",
            Self::NeedsAttention => "needs_attention",
            Self::ArtifactReceived => "artifact.received",
            Self::ArtifactApplied => "artifact.applied",
            Self::GitDirty => "git.dirty",
            Self::GitClean => "git.clean",
            Self::GitBranchChanged => "git.branch_changed",
            Self::CiFailed => "ci.failed",
            Self::CiPassed => "ci.passed",
            Self::PrReviewRequested => "pr.review_requested",
            Self::PermissionChanged => "permission.changed",
            Self::ConfigChanged => "config.changed",
        }
    }

    /// Parses a wire name back into a kind; `None` for an unknown name
    /// (forward-compatible: callers ignore unknown kinds, never panic).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "session.started" => Self::SessionStarted,
            "session.updated" => Self::SessionUpdated,
            "session.archived" => Self::SessionArchived,
            "session.expired" => Self::SessionExpired,
            "turn.started" => Self::TurnStarted,
            "turn.completed" => Self::TurnCompleted,
            "needs_attention" => Self::NeedsAttention,
            "artifact.received" => Self::ArtifactReceived,
            "artifact.applied" => Self::ArtifactApplied,
            "git.dirty" => Self::GitDirty,
            "git.clean" => Self::GitClean,
            "git.branch_changed" => Self::GitBranchChanged,
            "ci.failed" => Self::CiFailed,
            "ci.passed" => Self::CiPassed,
            "pr.review_requested" => Self::PrReviewRequested,
            "permission.changed" => Self::PermissionChanged,
            "config.changed" => Self::ConfigChanged,
            _ => return None,
        })
    }
}

/// The opaque, redacted subject of an event (T3: ids and metadata, never
/// content). A subject is one of a small set of stable id grammars so the
/// catalogue stays joinable without leaking titles, URLs or prompt text.
///
/// The `Display`/`as_str` form is `"<kind>:<id>"` (e.g. `"repo:braid"`,
/// `"session:s1"`, `"artifact:sha-abc"`), which is what the durable store
/// records as the event `subject` column.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct EventSubject {
    kind: SubjectKind,
    id: String,
}

/// The subject-id grammar (T3: opaque ids only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    /// A repository name (`repo:<name>`).
    Repo,
    /// A stable session id (`session:<id>`).
    Session,
    /// A content-addressed artifact id (`artifact:<sha>`).
    Artifact,
    /// A turn id (`turn:<id>`).
    Turn,
    /// A pull-request reference (`pr:<repo>#<n>`).
    Pr,
    /// A CI run id (`ci:<run>`).
    Ci,
    /// A permission key (`permission:<key>`).
    Permission,
    /// A configuration key (`config:<key>`).
    Config,
    /// A global, subjectless event (`global`).
    Global,
}

impl EventSubject {
    /// A repo subject.
    #[must_use]
    pub fn repo(name: &str) -> Self {
        Self {
            kind: SubjectKind::Repo,
            id: name.to_string(),
        }
    }
    /// A session subject.
    #[must_use]
    pub fn session(id: &str) -> Self {
        Self {
            kind: SubjectKind::Session,
            id: id.to_string(),
        }
    }
    /// An artifact subject (the content-addressed id).
    #[must_use]
    pub fn artifact(id: &str) -> Self {
        Self {
            kind: SubjectKind::Artifact,
            id: id.to_string(),
        }
    }
    /// A turn subject.
    #[must_use]
    pub fn turn(id: &str) -> Self {
        Self {
            kind: SubjectKind::Turn,
            id: id.to_string(),
        }
    }
    /// A pull-request subject.
    #[must_use]
    pub fn pr(repo: &str, number: u64) -> Self {
        Self {
            kind: SubjectKind::Pr,
            id: format!("{repo}#{number}"),
        }
    }
    /// A CI-run subject.
    #[must_use]
    pub fn ci(run: &str) -> Self {
        Self {
            kind: SubjectKind::Ci,
            id: run.to_string(),
        }
    }
    /// A permission subject.
    #[must_use]
    pub fn permission(key: &str) -> Self {
        Self {
            kind: SubjectKind::Permission,
            id: key.to_string(),
        }
    }
    /// A config-key subject.
    #[must_use]
    pub fn config(key: &str) -> Self {
        Self {
            kind: SubjectKind::Config,
            id: key.to_string(),
        }
    }
    /// A global, subjectless event.
    #[must_use]
    pub fn global() -> Self {
        Self {
            kind: SubjectKind::Global,
            id: String::new(),
        }
    }

    /// The stable `"<kind>:<id>"` wire form (T3).
    #[must_use]
    pub fn as_str(&self) -> String {
        if matches!(self.kind, SubjectKind::Global) {
            "global".to_string()
        } else {
            format!("{}:{}", self.kind.as_str(), self.id)
        }
    }

    /// Parses a stored `"<kind>:<id>"` / `"global"` subject back into the
    /// typed handle (T3; the bus's replay arm). An unknown prefix parses
    /// to a [`SubjectKind::Global`] subject carrying the raw string, so a
    /// future catalogue version's stored subject never breaks replay
    /// (forward-compatible; never panics).
    #[must_use]
    pub fn from_store(stored: &str) -> Self {
        if stored == "global" {
            return Self::global();
        }
        let Some((kind_str, id)) = stored.split_once(':') else {
            return Self {
                kind: SubjectKind::Global,
                id: stored.to_string(),
            };
        };
        let kind = match kind_str {
            "repo" => SubjectKind::Repo,
            "session" => SubjectKind::Session,
            "artifact" => SubjectKind::Artifact,
            "turn" => SubjectKind::Turn,
            "pr" => SubjectKind::Pr,
            "ci" => SubjectKind::Ci,
            "permission" => SubjectKind::Permission,
            "config" => SubjectKind::Config,
            _ => SubjectKind::Global,
        };
        Self {
            kind,
            id: id.to_string(),
        }
    }
}

impl SubjectKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Session => "session",
            Self::Artifact => "artifact",
            Self::Turn => "turn",
            Self::Pr => "pr",
            Self::Ci => "ci",
            Self::Permission => "permission",
            Self::Config => "config",
            Self::Global => "global",
        }
    }
}

impl std::fmt::Display for EventSubject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_str())
    }
}

/// One event in the catalogue (T1, T3): a kind, a redacted subject and the
/// epoch-ms it fired. The daemon wraps this in an [`EventEnvelope`] before
/// publishing/replaying so consumers always see a stable sequence id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Event {
    /// What happened (the catalogue kind).
    pub kind: EventKind,
    /// The redacted subject (`<kind>:<id>`).
    pub subject: EventSubject,
    /// Epoch-ms the underlying change fired.
    pub at_ms: u64,
}

impl Event {
    /// Builds a new event.
    #[must_use]
    pub fn new(kind: EventKind, subject: EventSubject, at_ms: u64) -> Self {
        Self {
            kind,
            subject,
            at_ms,
        }
    }

    /// The catalogue kind this event carries.
    #[must_use]
    pub fn kind(&self) -> EventKind {
        self.kind
    }
}

/// The persisted/replayed envelope (T2): an [`Event`] plus the monotonic
/// sequence id the store assigned on append. The `seq` is the cursor
/// currency — replay "after seq N" returns every envelope with `seq > N`
/// in append order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventEnvelope {
    /// The monotonic append sequence id (1-based; the store row id).
    pub seq: i64,
    /// The catalogue version this envelope was recorded under.
    pub version: u32,
    /// The wrapped event.
    pub payload: Event,
}

impl EventEnvelope {
    /// Builds an envelope at the given sequence (the bus owns the seq
    /// assignment; this is the test/codec seam).
    #[must_use]
    pub fn new(seq: i64, payload: Event) -> Self {
        Self {
            seq,
            version: CATALOGUE_VERSION,
            payload,
        }
    }
}
