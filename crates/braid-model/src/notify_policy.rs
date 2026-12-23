//! The notification policy engine (M110, `docs/milestones/M110.md`): one
//! model + one pure decision function that decides what notifies, when,
//! how and where — per repo, project, platform, kind and time.
//!
//! The engine replaces the scattered pre-M110 suppression checks (the
//! global `notify_when_focused` flag, the per-repo mute map read inline in
//! the sync path, the hard-coded 30-minute mute durations) with explicit,
//! serialisable [`NotificationPolicy`] entries evaluated by [`evaluate`].
//! Every outcome carries a recorded reason: a notify names the winning
//! policy, a digest names its window, a suppression returns a
//! [`SuppressReason`] with a stable [`SuppressReason::code`] for the
//! decision log (A1: "every suppression has a recorded reason").
//!
//! Evaluation order (first match wins, most specific scope first):
//! mute window → scope/kind/condition candidacy → rate limit → digest
//! window → escalation → notify. Pure function: no I/O, no clock, no
//! platform calls; the caller supplies the context snapshot.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The notification categories the policy engine decides on (M110 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// The agent needs the user (`needs_attention`).
    NeedsAttention,
    /// A confirmed working turn finished (`turn_complete`).
    TurnComplete,
    /// A conversation produced a downloadable ZIP (`zip_ready`).
    ZipReady,
    /// A forge CI event on a watched branch (`ci`).
    Ci,
    /// A pull-request / task-review event (`pr`).
    Pr,
    /// An artifact entered the inbox (`artifact`).
    Artifact,
    /// The M186 weekly insights digest (`digest`).
    Digest,
}

impl NotificationKind {
    /// The stable `snake_case` wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsAttention => "needs_attention",
            Self::TurnComplete => "turn_complete",
            Self::ZipReady => "zip_ready",
            Self::Ci => "ci",
            Self::Pr => "pr",
            Self::Artifact => "artifact",
            Self::Digest => "digest",
        }
    }

    /// Parses a wire name back into a kind; `None` for unknown names
    /// (forward compatibility: callers ignore unknown kinds, never panic).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "needs_attention" => Self::NeedsAttention,
            "turn_complete" => Self::TurnComplete,
            "zip_ready" => Self::ZipReady,
            "ci" => Self::Ci,
            "pr" => Self::Pr,
            "artifact" => Self::Artifact,
            "digest" => Self::Digest,
            _ => return None,
        })
    }

    /// Whether the kind participates in escalation for unacknowledged
    /// alerts: needs-attention and CI failures demand a human.
    #[must_use]
    pub fn is_critical(self) -> bool {
        matches!(self, Self::NeedsAttention | Self::Ci)
    }
}

/// The scopes a policy can bind to (M110 T1); the engine picks the most
/// specific matching policy (session > platform > repo > project > global).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PolicyScope {
    /// Every notification.
    Global,
    /// Notifications whose repo belongs to the named project.
    Project(String),
    /// Notifications for one repository label.
    Repo(String),
    /// Notifications reported by one platform/browser id.
    Platform(String),
    /// Notifications of one stable session id (M72 identity).
    Session(String),
}

impl PolicyScope {
    /// Specificity rank for the winner search (higher wins).
    #[must_use]
    pub fn specificity(&self) -> u8 {
        match self {
            Self::Global => 0,
            Self::Project(_) => 1,
            Self::Repo(_) => 2,
            Self::Platform(_) => 3,
            Self::Session(_) => 4,
        }
    }

    /// Whether this scope covers the given context identities.
    #[must_use]
    pub fn matches(&self, repo: &str, platform: &str, session: &str, project: &str) -> bool {
        match self {
            Self::Global => true,
            Self::Project(p) => p == project,
            Self::Repo(r) => r == repo,
            Self::Platform(pl) => pl == platform,
            Self::Session(s) => s == session,
        }
    }
}

/// A local-time blackout window in minutes-of-day; `start > end` wraps
/// midnight (e.g. 22:00–07:00). The start minute is inclusive, the end
/// minute exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct QuietHours {
    /// Window start, minutes since local midnight (0–1439).
    pub start_minute: u16,
    /// Window end, minutes since local midnight (0–1439, exclusive).
    pub end_minute: u16,
}

impl QuietHours {
    /// Whether `minute_of_day` falls inside the window.
    #[must_use]
    pub fn contains(self, minute_of_day: u16) -> bool {
        if self.start_minute == self.end_minute {
            return minute_of_day == self.start_minute;
        }
        if self.start_minute < self.end_minute {
            minute_of_day >= self.start_minute && minute_of_day < self.end_minute
        } else {
            minute_of_day >= self.start_minute || minute_of_day < self.end_minute
        }
    }
}

/// The per-policy condition set (M110 T1): every `Some` requirement must
/// hold for the policy to fire; the context fields bind to the daemon's
/// composed predicates (`focused_visible` = the tab is focused *and* its
/// window is unobstructed on screen — the pre-M110 suppression predicate).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct PolicyConditions {
    /// Required `focused_visible` state; `Some(false)` = never notify for
    /// a tab the user can see.
    pub focused: Option<bool>,
    /// Required occluded state (`true` = the tab's window is covered).
    pub occluded: Option<bool>,
    /// Required macOS Focus mode state; `Some(false)` = hold notifications
    /// while a Focus filter is active.
    pub focus_mode: Option<bool>,
    /// The local-time blackout window; the policy fires only outside it.
    pub quiet_hours: Option<QuietHours>,
    /// Required low-power state; `Some(false)` = stay quiet on battery.
    pub low_power: Option<bool>,
}

impl PolicyConditions {
    /// Whether every `Some` requirement holds for `ctx`.
    #[must_use]
    pub fn matches(&self, ctx: &PolicyContext) -> bool {
        self.violation(ctx).is_none()
    }

    /// The first violated requirement, if any (drives the recorded
    /// suppression reason).
    fn violation(&self, ctx: &PolicyContext) -> Option<Violation> {
        if self.focused.is_some_and(|want| ctx.focused_visible != want) {
            return Some(Violation::Focused);
        }
        if self.occluded.is_some_and(|want| ctx.occluded != want) {
            return Some(Violation::Occluded);
        }
        if self.focus_mode.is_some_and(|want| ctx.focus_mode != want) {
            return Some(Violation::FocusMode);
        }
        if self.low_power.is_some_and(|want| ctx.low_power != want) {
            return Some(Violation::LowPower);
        }
        if self
            .quiet_hours
            .is_some_and(|q| q.contains(ctx.minute_of_day))
        {
            return Some(Violation::QuietHours);
        }
        None
    }
}

/// How a delivered notification presents itself (M110 T1 action set).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PolicyAction {
    /// The platform banner notification.
    Banner,
    /// The platform alert sound.
    Sound,
    /// The app badge count (delivered with the native app, M117).
    Badge,
    /// Coalesce into the digest window instead of notifying immediately.
    Digest,
    /// Record the decision without any platform effect.
    Silent,
}

/// Coalescing window (M110 T3): notifications within one window collapse
/// into a single digest delivery at `now + every_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct DigestWindow {
    /// Digest window length in milliseconds.
    pub every_ms: u64,
}

/// Sliding-window rate limit (M110 T3): at most `max_per_window`
/// notifications per `window_ms` for the policy's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct RateLimit {
    /// Maximum notifications inside one window.
    pub max_per_window: u32,
    /// Sliding window length in milliseconds.
    pub window_ms: u64,
}

/// Escalation for unacknowledged critical kinds (M110 T3): once the alert
/// has been active for `after_ms`, the delivery gains `add_actions` for up
/// to `max_rounds` escalation rounds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct Escalation {
    /// Active duration after which the delivery escalates.
    pub after_ms: u64,
    /// Actions added on each escalation round.
    pub add_actions: Vec<PolicyAction>,
    /// Maximum escalation rounds (the cap keeps the re-notify loop
    /// bounded, INV-13).
    pub max_rounds: u32,
}

/// One notification policy (M110 T1): what notifies, when, how and where
/// for its scope. An empty `kinds` filter (`None`) covers every kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct NotificationPolicy {
    /// Stable policy id; recorded as the notify reason.
    pub id: String,
    /// The scope this policy binds to.
    pub scope: PolicyScope,
    /// Optional kind filter; `None` = every kind.
    pub kinds: Option<Vec<NotificationKind>>,
    /// Conditions that must hold for the policy to fire.
    pub conditions: PolicyConditions,
    /// The delivery actions on a notify decision.
    pub actions: Vec<PolicyAction>,
    /// Optional digest window (T3 coalescing).
    pub digest: Option<DigestWindow>,
    /// Optional sliding-window rate limit (T3).
    pub rate_limit: Option<RateLimit>,
    /// Optional escalation for unacknowledged critical kinds (T3).
    pub escalation: Option<Escalation>,
    /// M114 A2 (`docs/milestones/M114.md`: "Sounds configurable per kind and
    /// per policy"): the sound this policy's notifications play — the
    /// winning policy's choice outranks `[notifications.sound]` (the
    /// per-kind section), `None` keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<crate::config_notify::SoundChoice>,
    /// Disabled policies never win; their refusal is recorded.
    pub enabled: bool,
}

/// The context snapshot one decision is evaluated against. The daemon
/// composes the predicates (`focused_visible`, `occluded`) from the tab
/// payload and the platform occlusion seam exactly like the pre-M110
/// inline checks did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PolicyContext {
    /// The notification kind being decided.
    pub kind: NotificationKind,
    /// Repository label of the notification.
    pub repo: String,
    /// Project label of the repo (empty when unmatched).
    pub project: String,
    /// Reporter platform/browser id.
    pub platform_id: String,
    /// Stable session id (M72; empty when the reporter published none).
    pub session_id: String,
    /// The tab is focused AND its window is unobstructed on screen.
    pub focused_visible: bool,
    /// The tab's window is covered by another window.
    pub occluded: bool,
    /// A macOS Focus mode filter is active.
    pub focus_mode: bool,
    /// The machine is on battery / low-power mode.
    pub low_power: bool,
    /// Local minute-of-day for quiet-hours checks (0–1439).
    pub minute_of_day: u16,
    /// Epoch-ms decision time (read once per burst, INV-01).
    pub now_ms: u64,
    /// The repo's mute window end, when active.
    pub muted_until_ms: Option<u64>,
    /// Recent notify timestamps for the rate-limit window (ascending).
    pub recent_notify_ms: Vec<u64>,
    /// When the critical alert became active unacknowledged, if tracked.
    pub active_since_ms: Option<u64>,
    /// Escalation rounds already delivered for the active alert.
    pub escalation_round: u32,
}

/// Why an evaluation refused to notify. Every variant carries the data the
/// decision log records; `code` returns the stable reason token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SuppressReason {
    /// No enabled policy covers the scope and kind.
    NoPolicy,
    /// A disabled policy covers the whole scope.
    ScopeDisabled { policy_id: String },
    /// A disabled policy covers exactly this kind on this scope.
    KindDisabled { policy_id: String },
    /// The repo is inside its user-requested mute window.
    Muted { until_ms: u64 },
    /// The tab is focused and visible; the policy holds notifications.
    FocusedTab { policy_id: String },
    /// The tab's window is occluded; the policy holds notifications.
    Occluded { policy_id: String },
    /// A Focus mode filter is active; the policy holds notifications.
    FocusMode { policy_id: String },
    /// Inside the policy's quiet-hours window.
    QuietHours {
        policy_id: String,
        until_minute: u16,
    },
    /// The machine is low on power; the policy holds notifications.
    LowPower { policy_id: String },
    /// The policy's rate limit is exhausted for this window.
    RateLimited {
        policy_id: String,
        retry_after_ms: u64,
    },
}

impl SuppressReason {
    /// The stable recorded reason token (A1: "every suppression has a
    /// recorded reason").
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoPolicy => "no_policy",
            Self::ScopeDisabled { .. } => "scope_disabled",
            Self::KindDisabled { .. } => "kind_disabled",
            Self::Muted { .. } => "muted",
            Self::FocusedTab { .. } => "focused_tab",
            Self::Occluded { .. } => "occluded",
            Self::FocusMode { .. } => "focus_mode",
            Self::QuietHours { .. } => "quiet_hours",
            Self::LowPower { .. } => "low_power",
            Self::RateLimited { .. } => "rate_limited",
        }
    }
}

/// The engine's decision for one context (M110 T2): explainable in every
/// branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Decision {
    /// Deliver now with these actions; the reason names the winning policy
    /// (or `escalated:<round>` for an escalation round).
    Notify {
        /// The winning policy id.
        policy_id: String,
        /// The delivery action set.
        actions: Vec<PolicyAction>,
        /// The recorded reason.
        reason: String,
    },
    /// Coalesce into the digest window; deliver at `deliver_at_ms`.
    Digest {
        /// The policy owning the digest window.
        policy_id: String,
        /// Epoch-ms the coalesced digest becomes due.
        deliver_at_ms: u64,
        /// The recorded reason.
        reason: String,
    },
    /// Hold the notification; the reason records why.
    Suppress {
        /// The recorded suppression reason.
        reason: SuppressReason,
    },
}

/// The first violated condition of a candidacy check (internal).
enum Violation {
    Focused,
    Occluded,
    FocusMode,
    LowPower,
    QuietHours,
}

/// Evaluates the policy set for one context (M110 T2 — pure function).
///
/// Order: the repo mute window (a user action) outranks everything; then
/// enabled policies matching scope and kind are tried most-specific
/// first (config order breaks ties); the first candidate whose conditions
/// hold wins and runs its rate limit, digest window and escalation gates.
/// When nothing fires, the recorded reason is the first condition
/// violation, else the first disabled policy's refusal, else `no_policy`.
#[must_use]
pub fn evaluate(policies: &[NotificationPolicy], ctx: &PolicyContext) -> Decision {
    // 1. The mute gate: a user-requested mute window silences the repo.
    if let Some(until) = ctx.muted_until_ms
        && until > ctx.now_ms
    {
        return Decision::Suppress {
            reason: SuppressReason::Muted { until_ms: until },
        };
    }

    // 2. Candidacy: enabled policies matching scope and kind, most
    //    specific first; diagnostics record why nothing matched.
    let mut candidates: Vec<(usize, &NotificationPolicy)> = Vec::new();
    let mut first_violation: Option<(String, Violation)> = None;
    let mut first_disabled: Option<(String, bool)> = None; // (id, kind-scoped)
    for (idx, policy) in policies.iter().enumerate() {
        if !policy
            .scope
            .matches(&ctx.repo, &ctx.platform_id, &ctx.session_id, &ctx.project)
        {
            continue;
        }
        let kind_allowed = policy
            .kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&ctx.kind));
        if !policy.enabled {
            if first_disabled.is_none() {
                // A disabled policy that declares exactly this kind owns the
                // kind's silence; an unfiltered one silences the scope.
                let kind_owned = policy
                    .kinds
                    .as_ref()
                    .is_some_and(|kinds| kinds.contains(&ctx.kind));
                first_disabled = Some((policy.id.clone(), kind_owned));
            }
            continue;
        }
        if !kind_allowed {
            continue;
        }
        match policy.conditions.violation(ctx) {
            Some(violation) => {
                if first_violation.is_none() {
                    first_violation = Some((policy.id.clone(), violation));
                }
            }
            None => candidates.push((idx, policy)),
        }
    }
    candidates.sort_by_key(|(idx, policy)| (std::cmp::Reverse(policy.scope.specificity()), *idx));

    // 3. The winner runs its gates: rate limit → digest → escalation.
    if let Some((_, policy)) = candidates.first().copied() {
        if let Some(limit) = policy.rate_limit {
            let mut recent: Vec<u64> = ctx
                .recent_notify_ms
                .iter()
                .copied()
                .filter(|t| ctx.now_ms.saturating_sub(*t) < limit.window_ms)
                .collect();
            recent.sort_unstable();
            let max = usize::try_from(limit.max_per_window).unwrap_or(usize::MAX);
            if recent.len() >= max {
                let retry_after = if max == 0 {
                    1
                } else {
                    let need = recent.len() - max + 1;
                    let expire = recent[need - 1];
                    limit
                        .window_ms
                        .saturating_sub(ctx.now_ms.saturating_sub(expire))
                        .max(1)
                };
                return Decision::Suppress {
                    reason: SuppressReason::RateLimited {
                        policy_id: policy.id.clone(),
                        retry_after_ms: retry_after,
                    },
                };
            }
        }
        if let Some(window) = policy.digest {
            return Decision::Digest {
                policy_id: policy.id.clone(),
                deliver_at_ms: ctx.now_ms.saturating_add(window.every_ms),
                reason: format!("digest:{}", policy.id),
            };
        }
        let mut actions = policy.actions.clone();
        let mut reason = policy.id.clone();
        if let (Some(escalation), true) = (policy.escalation.as_ref(), ctx.kind.is_critical()) {
            let active_for = ctx
                .active_since_ms
                .map_or(0, |since| ctx.now_ms.saturating_sub(since));
            if active_for >= escalation.after_ms && ctx.escalation_round < escalation.max_rounds {
                let round = ctx.escalation_round + 1;
                let mut merged = BTreeSet::new();
                for action in policy.actions.iter().chain(escalation.add_actions.iter()) {
                    merged.insert(*action);
                }
                actions = merged.into_iter().collect();
                reason = format!("escalated:{round}");
            }
        }
        return Decision::Notify {
            policy_id: policy.id.clone(),
            actions,
            reason,
        };
    }

    // 4. Nothing fired: record the most informative refusal.
    if let Some((policy_id, violation)) = first_violation {
        let reason = match violation {
            Violation::Focused => SuppressReason::FocusedTab { policy_id },
            Violation::Occluded => SuppressReason::Occluded { policy_id },
            Violation::FocusMode => SuppressReason::FocusMode { policy_id },
            Violation::LowPower => SuppressReason::LowPower { policy_id },
            Violation::QuietHours => SuppressReason::QuietHours {
                policy_id: policy_id.clone(),
                until_minute: policies
                    .iter()
                    .find(|p| p.id == policy_id)
                    .and_then(|p| p.conditions.quiet_hours)
                    .map_or(0, |q| q.end_minute),
            },
        };
        return Decision::Suppress { reason };
    }
    if let Some((policy_id, kind_scoped)) = first_disabled {
        return Decision::Suppress {
            reason: if kind_scoped {
                SuppressReason::KindDisabled { policy_id }
            } else {
                SuppressReason::ScopeDisabled { policy_id }
            },
        };
    }
    Decision::Suppress {
        reason: SuppressReason::NoPolicy,
    }
}
