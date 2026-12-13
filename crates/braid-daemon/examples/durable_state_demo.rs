//! Durable-state demo (M13, `docs/milestones/M13.md`): the daemon's durable
//! families — mutes, tab→repo bindings and notification dedup ids — now
//! survive a restart through the `BraidStore`, while every in-memory cache
//! stays bounded under churn.
//!
//! Run with: `cargo run -p braid-daemon --example durable_state_demo`.
//!
//! The demo drives two `Daemon` instances over the same in-memory store with
//! a `FakePlatform` clock:
//! 1. daemon 1 learns a binding, arms a mute and raises an attention alert;
//! 2. daemon 2 rehydrates from the store — the mute is still armed and the
//!    already-notified turn is suppressed (A2);
//! 3. a browser restart bumps the session epoch, so a reused tab id cannot
//!    inherit the stale binding (A3).

use braid_daemon::{Daemon, dashboard_offlock};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;
use tokio::sync::broadcast;

fn tab(status: AgentStatus, title: &str) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: 5,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: title.to_string(),
        context_snippet: String::new(),
        status,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);

    // --- Daemon 1: learn, mute, notify -----------------------------------
    let fake1 = FakePlatform::new();
    fake1.clock.set_millis(1_000_000);
    let daemon1 = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx.clone(),
        fake1.handles(),
        Arc::clone(&store),
    )
    .await?;
    daemon1
        .registry
        .learn_matches(vec![("brave".into(), 1, 5, "context-braid".into())]);
    let muted = daemon1
        .registry
        .toggle_mute("other-repo".into(), 30 * 60 * 1000)
        .await?;
    println!("daemon1: mute on other-repo armed until {muted}");
    daemon1
        .registry
        .sync_tabs(
            vec![tab(AgentStatus::Idle, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon1
        .registry
        .sync_tabs(
            vec![tab(AgentStatus::NeedsAttention, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon1.registry.flush_store().await?;
    println!(
        "daemon1: {} alert(s) delivered; store holds {} binding(s), {} dedup id(s)",
        fake1.notifier.recorded().len(),
        store.recent_bindings(100)?.len(),
        store.recent_notifications(100)?.len(),
    );
    daemon1.shutdown().await?;

    // --- Daemon 2: rehydrate from the same store -------------------------
    let fake2 = FakePlatform::new();
    fake2.clock.set_millis(1_100_000);
    let daemon2 = Daemon::start_with_store(
        BraidConfig::default(),
        push_tx.clone(),
        fake2.handles(),
        Arc::clone(&store),
    )
    .await?;
    let toggled = daemon2
        .registry
        .toggle_mute("other-repo".into(), 30 * 60 * 1000)
        .await?;
    println!(
        "daemon2: second toggle on other-repo returned muted_until={toggled} — 0 proves the mute survived the restart"
    );
    daemon2
        .registry
        .sync_tabs(
            vec![tab(AgentStatus::NeedsAttention, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon2.registry.flush_store().await?;
    println!(
        "daemon2: {} alert(s) delivered after restart — 0 proves the dedup id was rehydrated (A2)",
        fake2.notifier.recorded().len()
    );

    // --- A3: browser restart detaches reused tab ids ---------------------
    daemon2
        .registry
        .browser_restarted(
            "brave".into(),
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await;
    daemon2.registry.flush_store().await?;
    daemon2
        .registry
        .sync_tabs(
            vec![tab(AgentStatus::Idle, "fresh conversation, same tab id")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    let projects = dashboard_offlock(&daemon2.registry).await?;
    let stale = projects
        .iter()
        .find(|p| p.repo_name == "context-braid")
        .map_or(0, |p| p.tabs.len());
    println!(
        "daemon2: after browser restart the reused tab id appears in {stale} stale project tab(s) — 0 proves A3"
    );
    daemon2.shutdown().await?;
    Ok(())
}
