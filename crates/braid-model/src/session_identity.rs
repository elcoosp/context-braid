//! The M72 session identity model (`docs/milestones/M72.md`): a durable
//! `Session` abstraction unifying browser conversations, CLI agent runs
//! and editor agents with stable ids and lifecycle events.
//!
//! > **T1.** Define `Session{id, kind(web|cli|editor), agent_id, platform,
//! > conversation_id, repo/worktree, started_at, last_activity, status,
//! > turns[], artifacts[]}` and its state transitions; derive from
//! > adapters, ASP and process signals.
//! > **T4.** …ensure privacy (titles only, no content).
//!
//! The identity grammar ([`compose_session_id`]) is a pure function of
//! `(kind, platform, profile, conversation)` — no tab id, window id,
//! epoch or pid — so restarting the browser or the daemon keeps the same
//! id for the same conversation URL/ASP session (A1). The record carries
//! metadata only: titles when the reporter published one, never
//! conversation content (INV-11, T4 privacy). The turn list is bounded
//! ([`SESSION_TURNS_CAP`], INV-13).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A session older than this without fresh activity reads as `stale`
/// (INV-15: honest state — never presented as idle).
pub const SESSION_STALE_AFTER_MS: u64 = 30 * 60 * 1000;
/// The sweep horizon (T2: "expire with TTL"); the daemon prunes sessions
/// whose last activity passes this window and mirrors the delete into the
/// store.
pub const SESSION_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// Hard cap for the per-session turn-stamp list (INV-13).
pub const SESSION_TURNS_CAP: usize = 32;

/// The reporting kind (T1): `web|cli|editor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// A browser conversation (adapter or SPA identity derived).
    Web,
    /// A CLI agent run (ASP report or process detection derived).
    Cli,
    /// An editor-embedded agent (companion extension / editor registry).
    Editor,
}

impl SessionKind {
    /// The wire vocabulary (`web` / `cli` / `editor`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Cli => "cli",
            Self::Editor => "editor",
        }
    }
}

/// The honest lifecycle status (T1/INV-15): `live` / `stale` / `unknown` /
/// `blind` (the adapter cannot read the page) plus the user-actioned
/// terminal `archived` (T4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// Fresh activity inside the stale window.
    Live,
    /// No activity inside [`SESSION_STALE_AFTER_MS`] — honest staleness.
    Stale,
    /// No reporter signal at all (predates the reporter's status field).
    Unknown,
    /// The adapter cannot read the page (M37 blind, INV-15).
    Blind,
    /// The user archived the session (T4 `session.archive`); terminal.
    Archived,
}

impl SessionStatus {
    /// The wire vocabulary (`live` / `stale` / `unknown` / `blind` /
    /// `archived`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Stale => "stale",
            Self::Unknown => "unknown",
            Self::Blind => "blind",
            Self::Archived => "archived",
        }
    }

    /// Parses the wire vocabulary (the `session.list` filter).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let state = match name {
            "live" => Self::Live,
            "stale" => Self::Stale,
            "unknown" => Self::Unknown,
            "blind" => Self::Blind,
            "archived" => Self::Archived,
            _ => return None,
        };
        Some(state)
    }
}

/// Composes the stable session id (A1): `web:{platform}|{profile}|{conversation}`,
/// `cli:{platform}|{conversation}` or `editor:{platform}|{conversation}`.
/// The profile rides web ids only — browser profiles scope conversations
/// (M46), while CLI/editor reporters already own their identity.
#[must_use]
pub fn compose_session_id(
    kind: &SessionKind,
    platform: &str,
    profile: &str,
    conversation: &str,
) -> String {
    match kind {
        SessionKind::Web => format!("web:{platform}|{profile}|{conversation}"),
        SessionKind::Cli => format!("cli:{platform}|{conversation}"),
        SessionKind::Editor => format!("editor:{platform}|{conversation}"),
    }
}

/// One turn stamp (T1 `turns[]`): identity and time, metadata only (T4).
/// The M95 timeline serves the same stamps (`session.timeline`): a ring
/// entry is a completed turn (`duration_ms` set when the streak start was
/// seen), the record's open turn is the in-flight one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnStamp {
    /// The stable turn id (the M40 grammar, `key.turn_id(epoch)`).
    pub turn_id: String,
    /// When the turn happened (epoch ms).
    pub at_ms: u64,
    /// The measured duration (T1 "durations"): `now − streak start` at the
    /// confirmed completion. `None` when the start was never seen (event
    /// replay mid-stream) — no fabricated numbers (INV-15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// One durable agent session (T1): the unified web/CLI/editor record the
/// registry keeps, the store mirrors (T2) and the dashboard renders
/// (A3). Privacy: `title` is the only human-readable field, and only when
/// the reporter published one — conversation content never rides the
/// record (T4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRecord {
    /// The stable id ([`compose_session_id`], A1).
    pub id: String,
    /// The reporting kind.
    pub kind: SessionKind,
    /// The agent/platform id (`brave`, `claude-code`, `zed`, …).
    pub agent_id: String,
    /// The profile scope (web sessions; `default` otherwise).
    pub profile: String,
    /// The conversation id or URL/ASP-session fallback.
    pub conversation_id: String,
    /// The bound repository (the learned match / ASP location hint),
    /// refreshed by every observation (T2: bindings operate on sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The linked worktree, when the workspace is one (M68).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The reporter's title, when published (T4: titles only, no content).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The first observation (epoch ms) — survives merges and restarts.
    pub started_at_ms: u64,
    /// The last observation (epoch ms).
    pub last_activity_ms: u64,
    /// The lifecycle status.
    pub status: SessionStatus,
    /// The bounded turn stamps (T1 `turns[]`, INV-13).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TurnStamp>,
    /// The in-flight turn (M95 T1 "statuses"): the working streak's start
    /// stamp while the turn runs, `None` between turns. Bounded to one —
    /// the ring below stays the completed-turn history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_turn: Option<TurnStamp>,
    /// The artifact count the reporters announced (T1 `artifacts[]`
    /// bounded to a count: the artifacts themselves live in the M131
    /// pipeline).
    #[serde(default)]
    pub artifact_count: u32,
    /// The user-actioned terminal state (T4 `session.archive`).
    #[serde(default)]
    pub archived: bool,
}

impl SessionRecord {
    /// Builds a fresh session from one observation (T1).
    #[must_use]
    pub fn new(
        kind: SessionKind,
        agent_id: &str,
        profile: &str,
        conversation: &str,
        repo: Option<&str>,
        title: Option<&str>,
        now_ms: u64,
    ) -> Self {
        Self {
            id: compose_session_id(&kind, agent_id, profile, conversation),
            kind,
            agent_id: agent_id.to_string(),
            profile: profile.to_string(),
            conversation_id: conversation.to_string(),
            repo: repo.map(str::to_string),
            worktree: None,
            title: title.map(str::to_string),
            started_at_ms: now_ms,
            last_activity_ms: now_ms,
            status: SessionStatus::Live,
            turns: Vec::new(),
            open_turn: None,
            artifact_count: 0,
            archived: false,
        }
    }

    /// Applies one observation (T2 merge): refreshes activity, repo and
    /// title (titles only, T4), and revives a stale session. An archived
    /// session is terminal — observations never resurrect it.
    pub fn observe(
        &mut self,
        status: SessionStatus,
        repo: Option<&str>,
        title: Option<&str>,
        now_ms: u64,
    ) {
        if self.archived {
            return;
        }
        self.last_activity_ms = self.last_activity_ms.max(now_ms);
        if repo.is_some() {
            self.repo = repo.map(str::to_string);
        }
        if let Some(title) = title {
            self.title = Some(title.to_string());
        }
        self.status = match status {
            SessionStatus::Stale | SessionStatus::Unknown | SessionStatus::Archived => {
                // Reported degradation rides through; only the user archives.
                if status == SessionStatus::Archived {
                    self.status
                } else {
                    status
                }
            }
            live_or_blind => live_or_blind,
        };
    }

    /// Archives the session (T4 `session.archive`): the terminal state —
    /// observations never resurrect an archived session.
    pub fn archive(&mut self) {
        self.archived = true;
        self.status = SessionStatus::Archived;
    }

    /// Appends one bounded turn stamp (INV-13): beyond
    /// [`SESSION_TURNS_CAP`] the oldest stamp drops (ring behavior).
    pub fn push_turn(&mut self, turn_id: String, at_ms: u64) {
        if self.turns.len() >= SESSION_TURNS_CAP {
            self.turns.remove(0);
        }
        self.turns.push(TurnStamp {
            turn_id,
            at_ms,
            duration_ms: None,
        });
    }

    /// Stamps the in-flight turn (M95 T1 "statuses"): the working streak
    /// opened. One open turn per session — a re-observed start refreshes
    /// the stamp instead of stacking.
    pub fn begin_open_turn(&mut self, turn_id: String, at_ms: u64) {
        self.open_turn = Some(TurnStamp {
            turn_id,
            at_ms,
            duration_ms: None,
        });
    }

    /// Folds the open turn into the completed ring (M95 T1 "durations"):
    /// the confirmed completion carries the M40 turn id (authoritative —
    /// the caller computes it from the epoch), its measured duration
    /// (`None` when the streak start was never seen — event replay
    /// mid-stream, the M185 analytics precedent) and the completion stamp.
    /// Without an open turn the completion still stamps a fresh entry,
    /// never a fabricated duration.
    pub fn complete_open_turn(&mut self, turn_id: String, duration_ms: Option<u64>, at_ms: u64) {
        let stamp = match self.open_turn.take() {
            Some(mut open) => {
                open.turn_id = turn_id;
                open.at_ms = at_ms;
                open.duration_ms = duration_ms;
                open
            }
            None => TurnStamp {
                turn_id,
                at_ms,
                duration_ms: None,
            },
        };
        if self.turns.len() >= SESSION_TURNS_CAP {
            self.turns.remove(0);
        }
        self.turns.push(stamp);
    }

    /// The status the record reads as at `now_ms` (INV-15): archived wins,
    /// then the honest blind state, then staleness past
    /// [`SESSION_STALE_AFTER_MS`], then unknown when nothing was reported.
    #[must_use]
    pub fn aged_status(&self, now_ms: u64) -> SessionStatus {
        if self.archived {
            return SessionStatus::Archived;
        }
        match self.status {
            SessionStatus::Blind | SessionStatus::Unknown => self.status,
            _ if now_ms.saturating_sub(self.last_activity_ms) > SESSION_STALE_AFTER_MS => {
                SessionStatus::Stale
            }
            _ => self.status,
        }
    }
}
