//! The notification relevance scorer (M112 T1, `docs/milestones/M112.md`):
//! one pure function that ranks how much a notification deserves the
//! user's attention right now. The delivery tail computes it once and the
//! payload carries it (`NotificationPayload.relevance`), so the attention
//! surfaces (M116) and clients rank without re-deriving the signals.
//!
//! Pure function: no I/O, no clock — the caller supplies the context
//! snapshot (kind, focus visibility, occlusion, the event's age against
//! the staleness horizon), exactly like [`crate::notify_policy::evaluate`].

use crate::notify_policy::NotificationKind;

/// The relevance score in `0..=100`.
pub type RelevanceScore = u8;

/// The base score per kind: how much the kind itself asks for the user
/// (the critical set from [`NotificationKind::is_critical`] anchors the
/// top of the band; digests are summaries and rank lowest).
#[must_use]
fn kind_base(kind: NotificationKind) -> u8 {
    match kind {
        NotificationKind::NeedsAttention => 90,
        NotificationKind::Ci => 85,
        NotificationKind::Pr => 70,
        NotificationKind::Artifact => 60,
        NotificationKind::ZipReady => 45,
        NotificationKind::TurnComplete => 40,
        NotificationKind::Digest => 30,
    }
}

/// Computes the relevance score (0–100) for one notification event.
///
/// Signals (M112 T1), in order of weight:
/// - **Kind** (base): a needs-attention event outranks a completed turn.
/// - **Visibility**: a tab the user cannot currently see (`occluded`, or
///   simply not focused-visible) is more relevant to surface — the event
///   may have gone unnoticed. A focused-visible event is already on
///   screen, so its score drops.
/// - **Recency**: an event inside half the staleness horizon is fresh
///   (+5); past the horizon it is going cold (−20, floored at 5) — the
///   escalation tracker handles genuinely stale critical alerts, so the
///   score only reflects rank, never a re-notify.
///
/// The result is deterministic and clamped to `0..=100`.
#[must_use]
pub fn relevance_score(
    kind: NotificationKind,
    focused_visible: bool,
    occluded: bool,
    age_ms: u64,
    stale_after_ms: u64,
) -> RelevanceScore {
    let mut score = i16::from(kind_base(kind));
    if focused_visible {
        score -= 10;
    } else if occluded {
        score += 5;
    } else {
        score += 3;
    }
    let half = stale_after_ms / 2;
    if age_ms <= half {
        score += 5;
    } else if age_ms > stale_after_ms {
        score -= 20;
    }
    // The clamp bounds the i16 into the u8 range, so the conversion is
    // total; the fallback is unreachable and keeps the signature honest.
    u8::try_from(score.clamp(5, 100)).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::{NotificationKind, relevance_score};

    const STALE: u64 = 30 * 60 * 1000;

    #[test]
    fn critical_kinds_anchor_the_top_of_the_band() {
        let attention = relevance_score(NotificationKind::NeedsAttention, false, false, 0, STALE);
        let turn = relevance_score(NotificationKind::TurnComplete, false, false, 0, STALE);
        let digest = relevance_score(NotificationKind::Digest, false, false, 0, STALE);
        assert_eq!(
            attention, 98,
            "needs-attention tops the band (90 + unseen 3 + fresh 5)"
        );
        assert_eq!(turn, 48, "turn-complete stays mid-band");
        assert_eq!(digest, 38, "digest ranks lowest");
        assert!(attention > turn && turn > digest);
    }

    #[test]
    fn an_occluded_tab_scores_above_a_focused_visible_one() {
        let occluded = relevance_score(NotificationKind::Pr, false, true, 0, STALE);
        let visible = relevance_score(NotificationKind::Pr, true, false, 0, STALE);
        let unseen = relevance_score(NotificationKind::Pr, false, false, 0, STALE);
        assert!(occluded > unseen, "covered tabs surface");
        assert!(unseen > visible, "already-visible events drop");
        assert_eq!(occluded, 80, "70 + occluded 5 + fresh 5");
        assert_eq!(visible, 65, "70 − visible 10 + fresh 5");
    }

    #[test]
    fn stale_events_cool_off_but_never_vanish() {
        let fresh = relevance_score(NotificationKind::ZipReady, false, false, 0, STALE);
        let old = relevance_score(NotificationKind::ZipReady, false, false, STALE + 1, STALE);
        assert_eq!(fresh, 53, "45 + unseen 3 + fresh 5");
        assert!(old < fresh);
        assert_eq!(old, 28, "45 + unseen 3 − stale 20");
        assert!(old >= 5, "the floor keeps stale events rankable");
    }

    #[test]
    fn the_score_is_bounded() {
        let hot = relevance_score(NotificationKind::NeedsAttention, false, true, 0, STALE);
        assert!(hot <= 100, "clamped to 100, got {hot}");
        let cold = relevance_score(NotificationKind::Digest, true, false, STALE * 10, STALE);
        assert!(cold >= 5, "floored at 5, got {cold}");
    }
}
