//! M72 (`docs/milestones/M72.md`) — the session identity model: stable ids
//! (A1), the lifecycle state machine, and the privacy/bounds contract of
//! the persisted record.
//!
//! Plan acceptance criterion pinned here, quoting `docs/milestones/M72.md`:
//! > **A1.** Restarting the browser or daemon keeps the same session id
//! > for the same conversation URL/ASP session.

use braid_model::session_identity::{
    SESSION_STALE_AFTER_MS, SESSION_TTL_MS, SESSION_TURNS_CAP, SessionKind, SessionRecord,
    SessionStatus, compose_session_id,
};

/// M72 A1 — the id is a pure function of `(kind, platform, profile,
/// conversation)`: no tab id, window id, epoch or pid anywhere in the
/// grammar, so a browser or daemon restart keeps the id for the same
/// conversation URL/ASP session.
#[test]
fn session_id_is_restart_stable_for_the_same_conversation() {
    let web = compose_session_id(&SessionKind::Web, "brave", "default", "conv-77");
    assert_eq!(
        compose_session_id(&SessionKind::Web, "brave", "default", "conv-77"),
        web,
        "the same conversation composes the same id across restarts"
    );
    assert_ne!(
        compose_session_id(&SessionKind::Web, "brave", "default", "conv-78"),
        web,
        "a different conversation is a different session"
    );
    assert_ne!(
        compose_session_id(&SessionKind::Web, "brave", "work", "conv-77"),
        web,
        "a different profile is a different session (M46 scoping)"
    );
    assert_ne!(
        compose_session_id(&SessionKind::Web, "chrome", "default", "conv-77"),
        web,
        "a different platform is a different session"
    );
    assert!(
        compose_session_id(&SessionKind::Cli, "claude-code", "default", "sess-9")
            .starts_with("cli:"),
        "the kind prefixes the grammar: {}",
        compose_session_id(&SessionKind::Cli, "claude-code", "default", "sess-9")
    );
    assert!(
        compose_session_id(&SessionKind::Editor, "zed", "default", "/code/api")
            .starts_with("editor:"),
        "editor sessions compose like the others"
    );
}

/// M72 T1 — the lifecycle transitions: a fresh observation is live, age
/// past the stale threshold degrades honestly (INV-15), new activity
/// revives, and an archived session is terminal.
#[test]
fn lifecycle_transitions_live_stale_and_terminal_archived() {
    let mut session = SessionRecord::new(
        SessionKind::Web,
        "brave",
        "default",
        "conv-77",
        Some("api"),
        Some("the title"),
        1_000,
    );
    assert_eq!(session.status, SessionStatus::Live, "fresh sessions live");
    assert_eq!(
        session.aged_status(1_000 + SESSION_STALE_AFTER_MS),
        SessionStatus::Live,
        "at the threshold it is still live"
    );
    assert_eq!(
        session.aged_status(1_000 + SESSION_STALE_AFTER_MS + 1),
        SessionStatus::Stale,
        "INV-15: stale is honest, never presented as idle"
    );

    session.observe(SessionStatus::Live, Some("api"), None, 2_000);
    assert_eq!(
        session.aged_status(2_000 + SESSION_STALE_AFTER_MS),
        SessionStatus::Live,
        "new activity revives the session"
    );

    session.archive();
    assert_eq!(
        session.aged_status(9_999_999),
        SessionStatus::Archived,
        "archived is terminal"
    );
    session.observe(SessionStatus::Live, None, None, 10_000_000);
    assert!(
        session.archived,
        "observations cannot resurrect an archived session"
    );

    // The TTL bound is the sweep horizon (T2: expire with TTL); the
    // relation is a compile-time invariant, so it lives in a const assert
    // (the `assertions_on_constants` pedantic spelling).
    const { assert!(SESSION_TTL_MS > SESSION_STALE_AFTER_MS) }
}

/// M72 T2/T4 (INV-13, privacy): the turn list is bounded metadata — counts
/// and stamps only, never conversation content.
#[test]
fn turns_are_bounded_metadata_only() {
    let mut session = SessionRecord::new(
        SessionKind::Cli,
        "claude-code",
        "default",
        "sess-9",
        None,
        None,
        0,
    );
    for turn in 0..(SESSION_TURNS_CAP + 8) {
        session.push_turn(format!("turn-{turn}"), u64::try_from(turn).unwrap_or(0));
    }
    assert!(
        session.turns.len() <= SESSION_TURNS_CAP,
        "INV-13: the turn list is bounded ({})",
        session.turns.len()
    );
    let document = serde_json::to_string(&session).expect("records serialize");
    for banned in ["content", "snippet", "prompt", "conversation_body"] {
        assert!(
            !document.to_lowercase().contains(banned),
            "the persisted record carries no {banned} field (T4: titles only)"
        );
    }
    assert!(document.contains("turn-32"), "the newest stamps survive");
}

/// M95 T1 (`docs/milestones/M95.md`), quoting the plan:
/// > **T1.** Timeline of turns with durations and statuses (metadata only),
/// > artifact list, git diff summary, branch/PR/CI cards, binding
/// > explanation, notes.
///
/// The turn timeline rides the durable record: an open turn stamps as
/// `working` (start known, no duration yet), a completion folds it into
/// the bounded ring with its duration (metadata only — no conversation
/// content anywhere), and the additive fields round-trip through the
/// persisted document so old mirrors deserialize unchanged.
#[test]
fn turn_timeline_stamps_durations_and_statuses() {
    let mut session = SessionRecord::new(
        SessionKind::Web,
        "brave",
        "default",
        "m95-detail",
        None,
        None,
        1_000,
    );
    // The working streak opens: the open turn carries its start, no
    // duration yet (the honest "working" state, INV-15).
    session.begin_open_turn("brave|default|1|2|0|1|1".to_string(), 1_500);
    assert_eq!(
        session.open_turn.as_ref().map(|turn| turn.turn_id.as_str()),
        Some("brave|default|1|2|0|1|1"),
        "the open turn is the in-flight timeline entry"
    );
    assert!(
        session
            .open_turn
            .as_ref()
            .is_some_and(|turn| turn.duration_ms.is_none()),
        "a working turn has no duration yet"
    );
    // The confirmed completion folds the open turn into the ring with the
    // measured duration (T1 "durations").
    session.complete_open_turn("brave|default|1|2|0|1|1".to_string(), Some(74_000), 3_100);
    assert!(
        session.open_turn.is_none(),
        "the completion clears the open turn"
    );
    let finished = session.turns.last().expect("the completed turn stamped");
    assert_eq!(finished.turn_id, "brave|default|1|2|0|1|1");
    assert_eq!(finished.duration_ms, Some(74_000));
    assert_eq!(finished.at_ms, 3_100, "the completion stamp rides the ring");

    // A completion without a seen start (event-bus replay mid-stream, the
    // M185 analytics precedent) still stamps a completed turn — with no
    // fabricated duration.
    session.complete_open_turn("brave|default|1|2|0|1|2".to_string(), None, 3_200);
    let replayed = session.turns.last().expect("the replayed turn stamped");
    assert_eq!(
        replayed.turn_id, "brave|default|1|2|0|1|2",
        "the replay stamps the caller's authoritative turn id"
    );
    assert_eq!(
        replayed.duration_ms, None,
        "no invented duration for an unseen start"
    );

    // The additive fields round-trip (old stored documents deserialize:
    // serde defaults, T2's durable mirror).
    let document = serde_json::to_string(&session).expect("records serialize");
    let revived: SessionRecord =
        serde_json::from_str(&document).expect("the additive fields round-trip");
    assert_eq!(revived.turns.len(), session.turns.len());
    assert_eq!(
        revived.turns.first().and_then(|turn| turn.duration_ms),
        Some(74_000),
        "durations survive the durable mirror"
    );
    assert!(
        !document.to_lowercase().contains("content"),
        "the timeline stays metadata only (T4)"
    );
}
