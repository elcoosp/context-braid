//! M95 T1 (`docs/milestones/M95.md`) — the turn timeline seam:
//! `session.timeline` serves the bounded metadata history the session
//! detail view renders.
//!
//! Plan task pinned here, quoting `docs/milestones/M95.md`:
//! > **T1.** Timeline of turns with durations and statuses (metadata
//! > only), artifact list, git diff summary, branch/PR/CI cards, binding
//! > explanation, notes.
//!
//! The stamps ride the durable session record the M72 sync path keeps:
//! a working streak opens the record's open turn (`working`), a confirmed
//! completion folds it into the ring with its measured duration
//! (`completed`), and the read pages the newest tail (INV-13's ring cap).

use braid_daemon::Daemon;
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;
use tokio::sync::broadcast;

fn tab(tab_id: i64, conversation: &str, status: braid_model::AgentStatus) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".to_string(),
        window_id: 1,
        tab_id,
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/{conversation}"),
        title: format!("agent thread {conversation}"),
        context_snippet: String::new(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: Some(conversation.to_string()),
        remote_host: None,
    }
}

async fn start(fake: &FakePlatform) -> anyhow::Result<Daemon> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);
    // The default notification floor (1 200 ms) is the confirmation window
    // the turn machine needs; the tests advance the fake clock past it.
    Daemon::start_with_store(BraidConfig::default(), push_tx, fake.handles(), store).await
}

#[tokio::test]
async fn timeline_reports_working_then_completed_with_durations() -> anyhow::Result<()> {
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000);
    let daemon = start(&fake).await?;

    // The streak opens: the record gains the open (`working`) turn.
    daemon
        .registry
        .sync_tabs(
            vec![tab(5, "conv-77", braid_model::AgentStatus::Working)],
            "default".to_string(),
        )
        .await?;
    let session = daemon
        .registry
        .session_list(None, None)
        .await?
        .into_iter()
        .next()
        .expect("the sync observed one session");
    let open = daemon.registry.session_timeline(&session.id, None).await?;
    assert_eq!(
        open.open_turn.as_ref().map(|turn| turn.status.as_str()),
        Some("working"),
        "M95 T1: the in-flight turn is an honest `working` entry"
    );
    assert!(
        open.open_turn
            .as_ref()
            .is_some_and(|turn| turn.duration_ms.is_none()),
        "a working turn carries no fabricated duration"
    );
    assert!(open.turns.is_empty(), "nothing completed yet");

    // The confirmed completion folds the open turn into the ring with its
    // measured duration.
    fake.clock.set_millis(1_000 + 1_200 + 800);
    daemon
        .registry
        .sync_tabs(
            vec![tab(5, "conv-77", braid_model::AgentStatus::Working)],
            "default".to_string(),
        )
        .await?;
    fake.clock.set_millis(4_000);
    daemon
        .registry
        .sync_tabs(
            vec![tab(5, "conv-77", braid_model::AgentStatus::Completed)],
            "default".to_string(),
        )
        .await?;

    let timeline = daemon.registry.session_timeline(&session.id, None).await?;
    assert!(
        timeline.open_turn.is_none(),
        "the completion closed the turn"
    );
    assert_eq!(timeline.turns.len(), 1, "one completed turn rides the ring");
    let finished = &timeline.turns[0];
    assert_eq!(finished.status, "completed");
    assert_eq!(
        finished.duration_ms,
        Some(4_000 - 1_000),
        "the measured duration (completion − streak start)"
    );
    assert_eq!(
        timeline.ring_cap, 32,
        "the served bound is the model's INV-13 ring cap"
    );

    // A fresh streak re-opens the timeline while the ring keeps history.
    fake.clock.set_millis(5_000);
    daemon
        .registry
        .sync_tabs(
            vec![tab(5, "conv-77", braid_model::AgentStatus::Working)],
            "default".to_string(),
        )
        .await?;
    let again = daemon.registry.session_timeline(&session.id, None).await?;
    assert_eq!(
        again.open_turn.map(|turn| turn.status),
        Some("working".to_string()),
        "the next streak is the honest open entry"
    );
    assert_eq!(again.turns.len(), 1, "the completed history persists");
    daemon.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn timeline_absence_and_limit_are_honest() -> anyhow::Result<()> {
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000);
    let daemon = start(&fake).await?;

    // Unknown ids answer empty — never a fabricated history (INV-15).
    let missing = daemon
        .registry
        .session_timeline("web:brave|default|nope", None)
        .await?;
    assert!(missing.turns.is_empty() && missing.open_turn.is_none());

    daemon
        .registry
        .sync_tabs(
            vec![tab(5, "conv-77", braid_model::AgentStatus::Working)],
            "default".to_string(),
        )
        .await?;
    let session = daemon
        .registry
        .session_list(None, None)
        .await?
        .into_iter()
        .next()
        .expect("one session");

    // Complete two turns, then page the newest tail.
    for (at, status) in [
        (2_500u64, braid_model::AgentStatus::Working),
        (3_000, braid_model::AgentStatus::Completed),
        (4_000, braid_model::AgentStatus::Working),
        (5_400, braid_model::AgentStatus::Working),
        (6_000, braid_model::AgentStatus::Completed),
    ] {
        fake.clock.set_millis(at);
        daemon
            .registry
            .sync_tabs(vec![tab(5, "conv-77", status)], "default".to_string())
            .await?;
    }
    let full = daemon.registry.session_timeline(&session.id, None).await?;
    assert_eq!(full.turns.len(), 2, "two confirmed completions");
    let paged = daemon
        .registry
        .session_timeline(&session.id, Some(1))
        .await?;
    assert_eq!(paged.turns.len(), 1, "the limit pages the newest tail");
    assert_eq!(
        paged.turns[0].turn_id, full.turns[1].turn_id,
        "the newest completed turn rides the page"
    );
    daemon.shutdown().await?;
    Ok(())
}
