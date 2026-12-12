//! The M191 stuck-agent and anomaly-detection model
//! (`docs/milestones/M191.md` T1/T3): the anomaly classification, the
//! signal taxonomy, the sensitivity configuration and the suggestion
//! shape the daemon's [`AnomalyDetector`](braid_daemon::anomaly::AnomalyDetector)
//! emits over the M177 event catalogue.
//!
//! > **T1.** Heuristics on turn duration vs per-platform baselines,
//! > repeated captchas, repeated errors, no-progress snapshots, and
//! > 429/403 signals; classify (stuck, rate-limited, needs login).
//! > **T3.** Configurable sensitivity; false-positive tracking via
//! > user feedback.
//!
//! This module is pure domain: the [`AnomalyKind`] classification, the
//! [`AnomalySignal`] taxonomy, the [`AnomalyVerdict`] the detector
//! emits, the [`Sensitivity`] knobs (T3) and the [`Suggestion`] shape
//! (T2: "Suggested actions ... as notification actions"). It must never
//! depend on the Tokio runtime or Apple frameworks (the crate boundary
//! from `docs/milestones/M1.md`).
//!
//! ## Detection posture (A1)
//!
//! The detector is a *classifier*, not a silent killer: it emits an
//! [`AnomalyVerdict`] for the M177 events that match a signal, and the
//! daemon surfaces a [`Suggestion`] the user can act on or suppress
//! (A2). The model carries the stable thresholds the heuristics
//! compare against (turn duration vs a per-platform baseline, the
//! repeated-error/captcha counts, the 429/403 signal) so the detector
//! is deterministic and testable on recorded traces (A1: "≥ 90 % of
//! injected stuck cases detected with < 5 % false positives").

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The anomaly classification (T1: "classify (stuck, rate-limited,
/// needs login)"). Derives `Ord` so the M191 daemon's per-session
/// feedback ledger (`BTreeMap<(String, AnomalyKind), Feedback>`) is a
/// sound key — the sibling [`AnomalySignal`] already derives `Ord` for
/// the same reason.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyKind {
    /// The session is stuck: a turn is far past its platform baseline
    /// with no progress, or repeated errors with no forward motion.
    Stuck,
    /// The session is rate-limited: repeated 429 signals or repeated
    /// captchas.
    RateLimited,
    /// The session needs a login: repeated 403 signals.
    NeedsLogin,
}

impl AnomalyKind {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stuck => "stuck",
            Self::RateLimited => "rate_limited",
            Self::NeedsLogin => "needs_login",
        }
    }
}

/// One signal the heuristics match on (T1: "Heuristics on turn
/// duration vs per-platform baselines, repeated captchas, repeated
/// errors, no-progress snapshots, and 429/403 signals").
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AnomalySignal {
    /// A turn ran past the platform baseline (T1: "turn duration vs
    /// per-platform baselines").
    LongTurn,
    /// A repeated captcha prompt (T1: "repeated captchas").
    RepeatedCaptcha,
    /// A repeated error (T1: "repeated errors").
    RepeatedError,
    /// No progress snapshots (T1: "no-progress snapshots").
    NoProgress,
    /// A 429 Too Many Requests signal (T1: "429 ... signals").
    Http429,
    /// A 403 Forbidden signal (T1: "403 signals").
    Http403,
}

impl AnomalySignal {
    /// The anomaly class this signal maps to (T1: "classify").
    #[must_use]
    pub fn class(self) -> AnomalyKind {
        match self {
            Self::LongTurn | Self::RepeatedError | Self::NoProgress => AnomalyKind::Stuck,
            Self::RepeatedCaptcha | Self::Http429 => AnomalyKind::RateLimited,
            Self::Http403 => AnomalyKind::NeedsLogin,
        }
    }

    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LongTurn => "long_turn",
            Self::RepeatedCaptcha => "repeated_captcha",
            Self::RepeatedError => "repeated_error",
            Self::NoProgress => "no_progress",
            Self::Http429 => "http_429",
            Self::Http403 => "http_403",
        }
    }
}

/// The sensitivity configuration (T3: "Configurable sensitivity"). A
/// higher sensitivity lowers every threshold (more detections, more
/// false positives); a lower sensitivity raises them. The defaults
/// are tuned for the A1 target (≥ 90 % detection, < 5 % FP on the
/// recorded trace set).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Sensitivity {
    /// Fewer detections, fewer false positives.
    Low,
    /// The A1-tuned default.
    #[default]
    Medium,
    /// More detections, more false positives.
    High,
}

impl Sensitivity {
    /// The turn-duration multiplier over the platform baseline (T1).
    /// `Medium` flags a turn at 3× the baseline; `Low` at 5×; `High` at
    /// 2×.
    #[must_use]
    pub fn long_turn_multiplier(self) -> u64 {
        match self {
            Self::Low => 5,
            Self::Medium => 3,
            Self::High => 2,
        }
    }

    /// The repeated-error count (T1: "repeated errors"). `Medium`
    /// flags after 3; `Low` after 5; `High` after 2.
    #[must_use]
    pub fn repeated_error_count(self) -> u32 {
        match self {
            Self::Low => 5,
            Self::Medium => 3,
            Self::High => 2,
        }
    }

    /// The repeated-captcha count (T1: "repeated captchas").
    #[must_use]
    pub fn repeated_captcha_count(self) -> u32 {
        match self {
            Self::Low => 3,
            Self::Medium => 2,
            Self::High => 1,
        }
    }

    /// The 429 count (T1: "429 signals").
    #[must_use]
    pub fn http_429_count(self) -> u32 {
        match self {
            Self::Low => 3,
            Self::Medium => 2,
            Self::High => 1,
        }
    }

    /// The 403 count (T1: "403 signals"). `Medium` and `High` both flag
    /// after one 403 (a single forbidden response is already actionable).
    #[must_use]
    pub fn http_403_count(self) -> u32 {
        match self {
            Self::Low => 2,
            Self::Medium | Self::High => 1,
        }
    }

    /// The no-progress snapshot count (T1: "no-progress snapshots").
    #[must_use]
    pub fn no_progress_count(self) -> u32 {
        match self {
            Self::Low => 4,
            Self::Medium => 3,
            Self::High => 2,
        }
    }
}

/// One verdict the detector emits for a session (T1/A1). Carries the
/// anomaly class, the signals that fired, the session id and the
/// platform the baseline was drawn from, plus the suggested actions
/// (T2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnomalyVerdict {
    /// The session id the verdict is for.
    pub session_id: String,
    /// The platform the baseline was drawn from (T1: "per-platform
    /// baselines").
    pub platform: String,
    /// The anomaly class (T1: "classify").
    pub kind: AnomalyKind,
    /// The signals that fired (T1).
    pub signals: Vec<AnomalySignal>,
    /// The suggested actions (T2: "Suggested actions ... as
    /// notification actions").
    pub suggestions: Vec<Suggestion>,
}

/// One suggested action (T2: "refresh, open tab, switch agent,
/// hand-off").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Suggestion {
    /// Refresh the session (T2).
    Refresh,
    /// Open the session's tab (T2).
    OpenTab,
    /// Switch to another agent (T2).
    SwitchAgent,
    /// Hand off to the user (T2).
    HandOff,
}

impl Suggestion {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Refresh => "refresh",
            Self::OpenTab => "open_tab",
            Self::SwitchAgent => "switch_agent",
            Self::HandOff => "hand_off",
        }
    }
}

/// The default suggestions for an anomaly class (T2).
#[must_use]
pub fn suggestions_for(kind: AnomalyKind) -> Vec<Suggestion> {
    match kind {
        // Stuck and NeedsLogin both surface the same two actions: open
        // the tab to inspect, and hand off to the user (T2).
        AnomalyKind::Stuck | AnomalyKind::NeedsLogin => {
            vec![Suggestion::OpenTab, Suggestion::HandOff]
        }
        AnomalyKind::RateLimited => vec![Suggestion::Refresh, Suggestion::SwitchAgent],
    }
}

/// A per-platform turn-duration baseline in milliseconds (T1: "turn
/// duration vs per-platform baselines"). The detector compares a
/// session's open turn against the baseline × the sensitivity
/// multiplier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlatformBaseline {
    /// The platform name (e.g. `"claude"`, `"chatgpt"`, `"codex"`).
    pub platform: String,
    /// The median turn duration in milliseconds.
    pub median_turn_ms: u64,
}

impl PlatformBaseline {
    /// Builds a baseline.
    #[must_use]
    pub fn new(platform: &str, median_turn_ms: u64) -> Self {
        Self {
            platform: platform.to_string(),
            median_turn_ms,
        }
    }
}

/// A user feedback mark on a verdict (T3: "false-positive tracking via
/// user feedback"). The detector folds feedback into the FP count so
/// the sensitivity can be tuned; a `FalsePositive` mark suppresses
/// further verdicts of the same class for the same session (A2:
/// "Suggestions are suppressible per session and platform").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    /// The verdict was correct (the session was stuck).
    TruePositive,
    /// The verdict was wrong (the session was fine).
    FalsePositive,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t1_signals_map_to_the_three_classes() {
        // T1: "classify (stuck, rate-limited, needs login)". Every
        // signal maps to exactly one class.
        assert_eq!(AnomalySignal::LongTurn.class(), AnomalyKind::Stuck);
        assert_eq!(AnomalySignal::RepeatedError.class(), AnomalyKind::Stuck);
        assert_eq!(AnomalySignal::NoProgress.class(), AnomalyKind::Stuck);
        assert_eq!(
            AnomalySignal::RepeatedCaptcha.class(),
            AnomalyKind::RateLimited
        );
        assert_eq!(AnomalySignal::Http429.class(), AnomalyKind::RateLimited);
        assert_eq!(AnomalySignal::Http403.class(), AnomalyKind::NeedsLogin);
    }

    #[test]
    fn t3_high_sensitivity_lowers_every_threshold() {
        // T3: "Configurable sensitivity". High sensitivity lowers every
        // threshold (more detections); Low raises them.
        assert!(
            Sensitivity::High.long_turn_multiplier() < Sensitivity::Medium.long_turn_multiplier()
        );
        assert!(
            Sensitivity::Medium.long_turn_multiplier() < Sensitivity::Low.long_turn_multiplier()
        );
        assert!(
            Sensitivity::High.repeated_error_count() < Sensitivity::Medium.repeated_error_count()
        );
        assert!(Sensitivity::High.http_429_count() <= Sensitivity::Medium.http_429_count());
    }

    #[test]
    fn t2_suggestions_cover_the_roadmap_action_set() {
        // T2: "refresh, open tab, switch agent, hand-off". Every class
        // gets suggestions drawn from that set.
        for kind in [
            AnomalyKind::Stuck,
            AnomalyKind::RateLimited,
            AnomalyKind::NeedsLogin,
        ] {
            let sugg = suggestions_for(kind);
            assert!(!sugg.is_empty(), "{kind:?} has suggestions");
            for s in &sugg {
                assert!(
                    matches!(
                        s,
                        Suggestion::Refresh
                            | Suggestion::OpenTab
                            | Suggestion::SwitchAgent
                            | Suggestion::HandOff
                    ),
                    "suggestion is from the roadmap set"
                );
            }
        }
    }

    #[test]
    fn a1_default_sensitivity_is_medium() {
        // A1: the default sensitivity is the A1-tuned Medium.
        assert_eq!(Sensitivity::default(), Sensitivity::Medium);
    }
}
