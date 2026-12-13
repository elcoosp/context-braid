//! Anti-glitch / focused-suppression regression test, ported from the former
//! `crates/braid/src/main.rs` (M1) to the deterministic `FakePlatform` per
//! `docs/milestones/M2.md` T4 — no sleeps, no macOS, no test hooks.

use braid_daemon::{DaemonState, TabKey, process_sync_tabs};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

#[tokio::test]
async fn test_anti_glitch_and_focused_suppression() {
    let fake = FakePlatform::new();
    let handles = fake.handles();
    fake.clock.set_millis(1_760_000_000_000);
    let now = handles.clock.now_millis();

    let (push_tx, _) = broadcast::channel(8);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, handles);
    let mk = |status: AgentStatus, is_focused: bool| TabContextPayload {
        browser: "Brave".into(),
        window_id: 301,
        tab_id: 402,
        opener_tab_id: None,
        incognito: false,
        url: "https://google.com".into(),
        title: "audit oxide".into(),
        context_snippet: "Running".into(),
        status,
        is_focused,
        window_bounds: None,
        updated_at_ms: now,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    };
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Idle, false)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(fake.notifier.recorded().len(), 0);
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Working, true)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let session_key = TabKey::new("Brave", 301, 402, st.browser_epoch("Brave"));
    if let Some(session) = st.sessions.edit(&session_key)
        && let Some(ts) = session.working_since_ms
    {
        session.working_since_ms = Some(ts.saturating_sub(1_500));
    }
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Working, true)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Idle, true)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(fake.notifier.recorded().len(), 0);
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Working, false)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let session_key = TabKey::new("Brave", 301, 402, st.browser_epoch("Brave"));
    if let Some(session) = st.sessions.edit(&session_key)
        && let Some(ts) = session.working_since_ms
    {
        session.working_since_ms = Some(ts.saturating_sub(1_500));
    }
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Working, false)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![mk(AgentStatus::Idle, false)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let recorded = fake.notifier.recorded();
    assert_eq!(recorded.len(), 1, "exactly one TurnComplete alert expected");
    assert_eq!(recorded[0].repo_name, "Workspace");
    assert_eq!(recorded[0].kind, braid_platform::AlertKind::TurnComplete);
}
