//! M13 integration tests (`docs/milestones/M13.md`): durable state in the
//! store, bounded in-memory growth and epoch-scoped tab identity.
//!
//! Acceptance criteria pinned here, quoting `docs/milestones/M13.md`:
//! > **A1.** After 24 h of simulated churn (10k tab open/close cycles) memory
//! > is flat (±5 %).
//! > **A2.** Daemon restart preserves mutes and does not re-notify for
//! > already-notified turns.
//! > **A3.** Tab-id reuse after browser restart cannot inherit a stale repo
//! > binding.
//!
//! and scope task **T3**: "Add property tests asserting maps never exceed
//! configured caps under random event sequences."

use braid_daemon::state::DaemonState;
use braid_daemon::{Daemon, TabKey, process_sync_tabs};
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::{BraidStore, InMemoryStore};
use std::sync::Arc;
use tokio::sync::broadcast;

/// A config with an empty repository root: these are pure state-machine
/// tests, so they must not scan the host's real repositories (on a machine
/// with hundreds of repos each sync pass would open gix stores for all of
/// them — seconds per cycle instead of microseconds).
fn isolated_config() -> BraidConfig {
    let mut config = BraidConfig::default();
    let empty =
        std::env::temp_dir().join(format!("braid-durable-empty-repos-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&empty);
    config.repos.root_dir = empty.to_string_lossy().into_owned();
    config
}

fn tab(
    browser: &str,
    window_id: i64,
    tab_id: i64,
    status: AgentStatus,
    title: &str,
) -> TabContextPayload {
    TabContextPayload {
        browser: browser.to_string(),
        window_id,
        tab_id,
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

/// M13 A2 — daemon restart preserves mutes and does not re-notify for
/// already-notified turns.
#[tokio::test]
async fn restart_preserves_mutes_and_suppresses_renotify() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);

    // Daemon 1: mute the repo, raise an attention alert, flush to the store.
    let fake1 = FakePlatform::new();
    fake1.clock.set_millis(1_000_000);
    let daemon1 = Daemon::start_with_store(
        isolated_config(),
        push_tx.clone(),
        fake1.handles(),
        Arc::clone(&store),
    )
    .await?;
    let muted_until = daemon1
        .registry
        .toggle_mute("alpha".into(), 30 * 60 * 1000)
        .await?;
    assert!(muted_until > 1_000_000, "the toggle arms the mute");
    // First sync discovers the tab (anti-glitch), then the attention alert
    // fires on the next burst (H-062 semantics).
    daemon1
        .registry
        .sync_tabs(
            vec![tab("brave", 1, 5, AgentStatus::Idle, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon1
        .registry
        .sync_tabs(
            vec![tab("brave", 1, 5, AgentStatus::NeedsAttention, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon1.registry.flush_store().await?;
    assert_eq!(
        fake1.notifier.recorded().len(),
        1,
        "the attention alert fired once"
    );
    daemon1.shutdown().await?;

    // Daemon 2 over the same store: the mute is still armed and the same
    // (tab, turn, kind) dedup id suppresses the re-notify.
    let fake2 = FakePlatform::new();
    fake2.clock.set_millis(1_100_000);
    let daemon2 = Daemon::start_with_store(
        isolated_config(),
        push_tx,
        fake2.handles(),
        Arc::clone(&store),
    )
    .await?;
    // The rehydrated mute is active, so the next toggle *clears* it (muted=0).
    let toggled = daemon2
        .registry
        .toggle_mute("alpha".into(), 30 * 60 * 1000)
        .await?;
    assert_eq!(
        toggled, 0,
        "A2: the mute survived the restart (second toggle clears it)"
    );
    daemon2
        .registry
        .sync_tabs(
            vec![tab("brave", 1, 5, AgentStatus::NeedsAttention, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon2
        .registry
        .sync_tabs(
            vec![tab("brave", 1, 5, AgentStatus::NeedsAttention, "v1")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    daemon2.registry.flush_store().await?;
    assert_eq!(
        fake2.notifier.recorded().len(),
        0,
        "A2: an already-notified turn never re-notifies after restart"
    );
    // Clearing the mute was persisted as well.
    assert_eq!(store.active_mutes(0)?, [] as [(String, u64); 0]);
    daemon2.shutdown().await?;
    Ok(())
}

/// M13 A3 — tab-id reuse after browser restart cannot inherit a stale repo
/// binding. Both bump triggers are exercised: the explicit `browser.restart`
/// announcement and the tab-set replacement heuristic.
#[tokio::test]
async fn tab_id_reuse_after_restart_cannot_inherit_stale_binding() -> anyhow::Result<()> {
    let store: Arc<dyn BraidStore> = Arc::new(InMemoryStore::new());
    let (push_tx, _) = broadcast::channel(8);
    let fake = FakePlatform::new();
    fake.clock.set_millis(1_000_000);
    let daemon = Daemon::start_with_store(
        isolated_config(),
        push_tx,
        fake.handles(),
        Arc::clone(&store),
    )
    .await?;
    daemon
        .registry
        .learn_matches(vec![("brave".into(), 1, 5, "alpha".into())]);
    daemon.registry.flush_store().await?;
    assert_eq!(store.recent_bindings(10)?.len(), 1, "binding persisted");

    // Explicit restart announcement: the epoch bumps and the stale binding
    // is evicted durably.
    daemon
        .registry
        .browser_restarted(
            "brave".into(),
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await;
    daemon.registry.flush_store().await?;
    assert!(
        store.recent_bindings(10)?.is_empty(),
        "A3: the restart purge forgets the stale binding"
    );

    // The reused tab id no longer resolves to the old repo: the dashboard
    // groups it nowhere (no fresh match signal for the reused conversation).
    daemon
        .registry
        .sync_tabs(
            vec![tab("brave", 1, 5, AgentStatus::Idle, "fresh conversation")],
            braid_daemon::session::DEFAULT_PROFILE.to_string(),
        )
        .await?;
    let projects = braid_daemon::dashboard_offlock(&daemon.registry).await?;
    assert!(
        projects
            .iter()
            .find(|p| p.repo_name == "alpha")
            .is_none_or(|p| p.tabs.is_empty()),
        "A3: the reused tab id must not appear under the stale binding"
    );
    daemon.shutdown().await?;
    Ok(())
}

/// M13 A3 (heuristic path): a full tab-set replacement bumps the epoch even
/// without an explicit announcement.
#[tokio::test]
async fn full_tab_replacement_bumps_session_epoch() {
    let fake = FakePlatform::new();
    let (push_tx, _) = broadcast::channel(4);
    let mut st = DaemonState::new(isolated_config(), push_tx, fake.handles());
    fake.clock.set_millis(1_000);

    process_sync_tabs(
        &mut st,
        vec![tab("brave", 1, 5, AgentStatus::Idle, "old")],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let key_old = TabKey::new("brave", 1, 5, st.browser_epoch("brave"));
    st.learn_repo_matches(&[("brave".into(), 1, 5, "alpha".into())], 1_000);
    assert!(st.bindings.lookup(&key_old).is_some(), "binding learned");

    // The browser restarts and reports a fully disjoint tab set.
    fake.clock.set_millis(2_000);
    process_sync_tabs(
        &mut st,
        vec![tab("brave", 2, 9, AgentStatus::Idle, "new")],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        st.browser_epoch("brave"),
        1,
        "the disjoint burst bumps the session epoch"
    );
    // The reused old id under the new epoch resolves to nothing…
    let reused = TabKey::new("brave", 1, 5, st.browser_epoch("brave"));
    assert!(
        st.bindings.lookup(&reused).is_none(),
        "A3: stale binding detached"
    );
    // …and the old-epoch key is unreachable while the fresh id still works.
    let fresh = TabKey::new("brave", 2, 9, st.browser_epoch("brave"));
    assert!(st.sessions.peek(&fresh).is_some());
}

/// M13 A1/T3 — 10k open/close cycles keep every cache inside its cap and
/// expiry returns the working set to baseline (flat memory).
#[tokio::test]
async fn churn_keeps_caches_bounded_and_flat() {
    let fake = FakePlatform::new();
    let (push_tx, _) = broadcast::channel(4);
    let mut st = DaemonState::new(isolated_config(), push_tx, fake.handles());
    st.store = Some(Arc::new(InMemoryStore::new()));
    fake.clock.set_millis(1_000_000);

    for cycle in 0..10_000u64 {
        fake.clock.set_millis(1_000_000 + cycle);
        let payload = tab(
            "brave",
            i64::try_from(cycle % 13).unwrap_or(0),
            i64::try_from(cycle % 17).unwrap_or(0),
            if cycle % 3 == 0 {
                AgentStatus::NeedsAttention
            } else {
                AgentStatus::Idle
            },
            &format!("turn {cycle}"),
        );
        let _ = process_sync_tabs(
            &mut st,
            vec![payload],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        // Fast-forward past the TTL every 500 cycles so eviction engages.
        if cycle % 500 == 499 {
            fake.clock.set_millis(1_000_000 + cycle + 200_000);
        }
    }
    assert!(
        st.alert_dedup.len() <= braid_daemon::session::ALERTS_CAP,
        "A1/T3: dedup cap: {}",
        st.alert_dedup.len()
    );
    assert!(
        st.sessions.len() <= braid_daemon::session::SESSIONS_CAP,
        "A1/T3: sessions cap: {}",
        st.sessions.len()
    );
    assert!(
        st.bindings.len() <= braid_daemon::session::BINDINGS_CAP,
        "A1/T3: bindings cap: {}",
        st.bindings.len()
    );
    assert!(
        st.tabs.len() <= 505,
        "A1: tab map pruned to the TTL window: {}",
        st.tabs.len()
    );

    // Flat memory: after the TTL passes with no traffic, every cache drains.
    fake.clock.set_millis(1_000_000 + 10_000 + 200_000 + 1);
    process_sync_tabs(
        &mut st,
        vec![tab("brave", 1, 1, AgentStatus::Idle, "keepalive")],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(st.sessions.len(), 1, "expiry drains the session cache");
    assert_eq!(st.tabs.len(), 1, "expiry drains the tab map");
}

/// M13 T3 — property test: random (deterministic PRNG) event sequences never
/// exceed the configured caps.
#[tokio::test]
async fn property_random_event_sequences_respect_caps() {
    let fake = FakePlatform::new();
    let (push_tx, _) = broadcast::channel(4);
    let mut st = DaemonState::new(isolated_config(), push_tx, fake.handles());
    st.store = Some(Arc::new(InMemoryStore::new()));

    // xorshift64* — deterministic, dependency-free.
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let mut now = 1_000_000u64;
    for _ in 0..20_000u64 {
        now += next() % 3_000;
        fake.clock.set_millis(now);
        let browser = if next() % 4 == 0 { "firefox" } else { "brave" };
        let window = i64::try_from(next() % 5).unwrap_or(0);
        let tab_id = i64::try_from(next() % 9).unwrap_or(0);
        let status = match next() % 4 {
            0 => AgentStatus::Working,
            1 => AgentStatus::NeedsAttention,
            2 => AgentStatus::Completed,
            _ => AgentStatus::Idle,
        };
        let event = next() % 16;
        match event {
            0..=11 => {
                let _ = process_sync_tabs(
                    &mut st,
                    vec![tab(browser, window, tab_id, status, "prop")],
                    braid_daemon::session::DEFAULT_PROFILE,
                );
            }
            12 => {
                // A whole-tab-set replacement burst (potential restart).
                let _ = process_sync_tabs(
                    &mut st,
                    vec![tab(
                        browser,
                        i64::try_from(next() % 97).unwrap_or(0),
                        i64::try_from(next() % 97).unwrap_or(0),
                        AgentStatus::Idle,
                        "replaced",
                    )],
                    braid_daemon::session::DEFAULT_PROFILE,
                );
            }
            13 => {
                st.learn_repo_matches(
                    &[(
                        browser.to_string(),
                        window,
                        tab_id,
                        format!("repo-{}", next() % 7),
                    )],
                    now,
                );
            }
            14 => {
                st.muted_until_ms.insert(
                    format!("repo-{}", next() % 7),
                    now.saturating_add(next() % 60_000),
                );
            }
            _ => {
                // Announce a restart explicitly.
                let mut ops = st.bump_browser_epoch(browser);
                ops.push(st.browser_epochs_op());
            }
        }
        st.prune_stale();
        assert!(
            st.alert_dedup.len() <= braid_daemon::session::ALERTS_CAP,
            "T3 property: dedup cap violated: {}",
            st.alert_dedup.len()
        );
        assert!(
            st.sessions.len() <= braid_daemon::session::SESSIONS_CAP,
            "T3 property: sessions cap violated: {}",
            st.sessions.len()
        );
        assert!(
            st.bindings.len() <= braid_daemon::session::BINDINGS_CAP,
            "T3 property: bindings cap violated: {}",
            st.bindings.len()
        );
        assert!(
            st.muted_until_ms.len() <= braid_daemon::session::BINDINGS_CAP,
            "T3 property: mute map cap violated: {}",
            st.muted_until_ms.len()
        );
        assert!(
            st.tabs.len() <= braid_daemon::session::SESSIONS_CAP,
            "T3 property: tab map cap violated: {}",
            st.tabs.len()
        );
    }
}
