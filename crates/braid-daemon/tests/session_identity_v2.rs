//! M72 (`docs/milestones/M72.md`) — the daemon session registry: restart
//! stability (A1), session-scoped dedup and mute handling (A2), uniform
//! dashboard rendering (A3) and the `session.*` lifecycle (T4).
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M72.md`:
//! > **A1.** Restarting the browser or daemon keeps the same session id
//! > for the same conversation URL/ASP session.
//! > **A2.** Notification dedup, mutes and bindings operate on sessions;
//! > tab-id reuse cannot cross sessions.
//! > **A3.** Sessions for web, CLI and editor agents are rendered
//! > uniformly in the dashboard API.

use braid_daemon::agent_sessions::{SessionRegistry, SessionSeed, session_alert_dedup_id};
use braid_daemon::state::DaemonState;
use braid_daemon::{Daemon, process_sync_tabs};
use braid_model::session_identity::SessionKind;
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;
use tokio::sync::broadcast;

/// Compact [`SessionSeed`] builder for the observe call sites below.
fn seed<'a>(
    kind: &'a SessionKind,
    agent_id: &'a str,
    conversation: &'a str,
    repo: Option<&'a str>,
    title: Option<&'a str>,
) -> SessionSeed<'a> {
    SessionSeed {
        kind,
        agent_id,
        profile: "default",
        conversation,
        repo,
        title,
    }
}

fn tab(
    browser: &str,
    tab_id: i64,
    conversation: &str,
    status: braid_model::AgentStatus,
) -> TabContextPayload {
    TabContextPayload {
        browser: browser.to_string(),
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

/// M72 A1/T2 — restarting the daemon (and the browser: new epoch, new tab
/// id) keeps the same session id for the same conversation, and the
/// rehydrated record merges with the live one instead of duplicating.
#[tokio::test]
async fn restart_keeps_the_session_identity_and_merges() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000);
    let daemon = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;
    daemon
        .registry
        .sync_tabs(
            vec![tab(
                "brave",
                5,
                "conv-77",
                braid_model::AgentStatus::Working,
            )],
            "default".to_string(),
        )
        .await?;
    daemon.registry.flush_store().await?;
    daemon.shutdown().await?;

    // The restart: a fresh daemon over the same store, the conversation
    // observed again under a new epoch and a new tab id.
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(2_000);
    let daemon = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;
    daemon
        .registry
        .sync_tabs(
            vec![tab(
                "brave",
                9,
                "conv-77",
                braid_model::AgentStatus::Working,
            )],
            "default".to_string(),
        )
        .await?;
    let listed = daemon.registry.session_list(None, None).await?;
    assert_eq!(
        listed.len(),
        1,
        "the conversation is one session: {listed:?}"
    );
    let session = &listed[0];
    assert_eq!(session.conversation_id, "conv-77");
    assert_eq!(
        session.started_at_ms, 1_000,
        "the original start survives the restart (A1)"
    );
    assert_eq!(
        session.last_activity_ms, 2_000,
        "the new burst refreshed the activity"
    );
    daemon.shutdown().await?;
    Ok(())
}

/// M72 A2/T2 — tab-id reuse cannot cross sessions: the same tab id with a
/// different conversation lands in a different session, the session-scoped
/// dedup ids differ per session, and a duplicate observation of the same
/// conversation merges instead of duplicating.
#[test]
fn tab_id_reuse_cannot_cross_sessions_and_dedup_is_session_scoped() {
    let mut registry = SessionRegistry::new();
    let first_id = registry
        .observe(
            &seed(&SessionKind::Web, "brave", "conv-77", Some("api"), None),
            1_000,
        )
        .expect("first observation")
        .id
        .clone();
    let second_id = registry
        .observe(
            &seed(&SessionKind::Web, "brave", "conv-88", Some("web"), None),
            1_100,
        )
        .expect("second observation")
        .id
        .clone();
    assert_ne!(
        first_id, second_id,
        "different conversations, different ids"
    );
    assert_ne!(
        session_alert_dedup_id(&first_id, 1, 1),
        session_alert_dedup_id(&second_id, 1, 1),
        "the session-scoped dedup id follows the session, not the tab id"
    );
    assert_eq!(
        registry.len(),
        2,
        "no merge happened: distinct conversations"
    );

    // Merging duplicates (T2): the same conversation observed again (any
    // tab id) refreshes the same record.
    let merged = registry
        .observe(
            &seed(
                &SessionKind::Web,
                "brave",
                "conv-77",
                Some("api"),
                Some("new title"),
            ),
            1_200,
        )
        .expect("merge")
        .clone();
    assert_eq!(merged.id, first_id, "the conversation key is stable");
    assert_eq!(merged.last_activity_ms, 1_200, "activity refreshed");
    assert_eq!(registry.len(), 2, "still two sessions");
}

/// M72 A2 — the mute path operates on sessions: a muted repo silences the
/// session's alert, an unmuted sibling session still notifies (the
/// `FakePlatform` records every delivered payload).
#[tokio::test]
async fn mutes_apply_through_the_session_layer() {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    st.muted_until_ms.insert("api".to_string(), 999_999);
    // The bindings feed the session's repo (A2: bindings operate on
    // sessions) and the alert's repo label.
    st.learn_repo_matches(
        &[
            ("brave".to_string(), 1, 1, "api".to_string()),
            ("brave".to_string(), 1, 2, "web".to_string()),
        ],
        1_000,
    );

    // The anti-glitch first-seen pass (idle), then the attention burst —
    // `api` is muted, `web` is not.
    process_sync_tabs(
        &mut st,
        vec![
            tab("brave", 1, "conv-77", braid_model::AgentStatus::Idle),
            tab("brave", 2, "conv-88", braid_model::AgentStatus::Idle),
        ],
        "default",
    );
    fake.clock.set_millis(2_000);
    process_sync_tabs(
        &mut st,
        vec![
            tab(
                "brave",
                1,
                "conv-77",
                braid_model::AgentStatus::NeedsAttention,
            ),
            tab(
                "brave",
                2,
                "conv-88",
                braid_model::AgentStatus::NeedsAttention,
            ),
        ],
        "default",
    );
    let delivered = fake.notifier.recorded();
    let repos: Vec<&str> = delivered
        .iter()
        .map(|payload| payload.repo_name.as_str())
        .collect();
    assert!(
        !repos.contains(&"api"),
        "the muted repo's session alert is silenced: {repos:?}"
    );
    assert!(
        repos.contains(&"web"),
        "the unmuted sibling session still notifies: {repos:?}"
    );
}

/// M72 A3/T4 — web, CLI and editor sessions render uniformly (one summary
/// shape, `kind` discriminates) and `archive` publishes its lifecycle
/// event.
#[test]
fn dashboard_renders_all_session_kinds_uniformly() {
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
    let registry = &mut st.session_registry;
    registry
        .observe(
            &seed(&SessionKind::Web, "brave", "conv-77", Some("api"), None),
            1_000,
        )
        .expect("web session");
    registry
        .observe(
            &seed(
                &SessionKind::Cli,
                "claude-code",
                "sess-9",
                Some("api"),
                None,
            ),
            1_100,
        )
        .expect("cli session");
    registry
        .observe(
            &seed(&SessionKind::Editor, "zed", "/code/api", Some("api"), None),
            1_200,
        )
        .expect("editor session");

    let mut events = registry.subscribe();
    let web_id = "web:brave|default|conv-77";
    assert!(
        registry.archive(web_id, 1_300),
        "archive reports the change"
    );
    let event = events.try_recv().expect("the archive publishes an event");
    assert_eq!(event.session_id, web_id);
    assert_eq!(
        registry
            .list(None, Some("archived"))
            .iter()
            .map(|session| session.id.as_str())
            .collect::<Vec<_>>(),
        vec![web_id],
        "the archived filter isolates the archived session"
    );

    // A3: one summary shape for every kind (the uniform dashboard data).
    let summaries = registry.list(None, None);
    assert_eq!(summaries.len(), 3, "web + cli + editor all render");
    let kinds: Vec<&str> = summaries.iter().map(|s| s.kind.as_str()).collect();
    assert!(
        kinds.contains(&"web") && kinds.contains(&"cli") && kinds.contains(&"editor"),
        "uniform kinds ride the summary: {kinds:?}"
    );
    for session in &summaries {
        assert!(
            session.id.starts_with("web:")
                || session.id.starts_with("cli:")
                || session.id.starts_with("editor:"),
            "every summary carries the stable identity grammar: {}",
            session.id
        );
        assert!(session.last_activity_ms > 0);
    }
}
