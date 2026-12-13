//! M37 — adapter health checks and selector-rot detection
//! (`docs/milestones/M37.md`) T4: blind-time metrics per adapter in the
//! local insights store, and T1's honest-state plumbing through
//! `sync_tabs`.
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **T4** — "Add metrics for blind-time per adapter in the local insights
//!   store."
//! - **A1 (partial, daemon half)** — a simulated DOM change flips health to
//!   `degraded`/`blind` and the state the daemon keeps reflects it; the UI
//!   half is pinned by the extension/Raycast suites.
//!
//! Uses the deterministic `FakePlatform` (M24): no sleeps, no macOS. Each
//! test cites the milestone id it exercises so reviewers can verify
//! plan-fidelity against `docs/milestones/M37.md`.

use braid_daemon::{DaemonState, metrics, process_sync_tabs};
use braid_model::{AdapterHealth, AdapterHealthState, AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

/// The metrics registry is process-global, so every test that installs a
/// fresh one holds this lock for its whole run (the tests never await
/// inside, so holding a std guard is safe).
static REGISTRY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn blind(adapter_id: &str) -> AdapterHealth {
    AdapterHealth {
        state: AdapterHealthState::Blind,
        adapter_id: adapter_id.into(),
        failed_checks: vec!["prompt-bubble".into()],
    }
}

fn healthy(adapter_id: &str) -> AdapterHealth {
    AdapterHealth {
        state: AdapterHealthState::Ok,
        adapter_id: adapter_id.into(),
        failed_checks: Vec::new(),
    }
}

fn payload(now: u64, health: Option<AdapterHealth>) -> TabContextPayload {
    TabContextPayload {
        browser: "Brave".into(),
        window_id: 301,
        tab_id: 402,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai/c/demo".into(),
        title: "demo".into(),
        context_snippet: "fixture prompt".into(),
        status: AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now,
        adapter_health: health,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn blind_ms_for(adapter: &str) -> Option<u64> {
    let snapshot = metrics::global().snapshot();
    snapshot
        .metrics
        .into_iter()
        .find(|sample| {
            sample.name == metrics::ADAPTER_BLIND_TIME_MS
                && sample.labels.get("adapter").map(String::as_str) == Some(adapter)
        })?
        .value
}

#[tokio::test]
async fn m37_t4_blind_time_accumulates_while_streak_stays_blind() {
    let _registry_guard = REGISTRY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    metrics::set_global(metrics::MetricsRegistry::new().into());
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let handles = fake.handles();
    let (push_tx, _) = broadcast::channel(8);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, handles);

    // First blind report anchors the streak and accumulates nothing.
    process_sync_tabs(
        &mut st,
        vec![payload(T0, Some(blind("zai")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        blind_ms_for("zai"),
        None,
        "the anchor report must not count yet"
    );

    // The streak continues: 5 s later the tab is still blind for z.ai.
    fake.clock.set_millis(T0 + 5_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 5_000, Some(blind("zai")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        blind_ms_for("zai"),
        Some(5_000),
        "M37 T4: consecutive blind reports accumulate the inter-report delta"
    );

    // Still blind 3 s later: 5 s + 3 s.
    fake.clock.set_millis(T0 + 8_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 8_000, Some(blind("zai")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(blind_ms_for("zai"), Some(8_000));
}

#[tokio::test]
async fn m37_t4_recovery_and_adapter_switch_reset_the_streak() {
    let _registry_guard = REGISTRY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    metrics::set_global(metrics::MetricsRegistry::new().into());
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let handles = fake.handles();
    let (push_tx, _) = broadcast::channel(8);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, handles);

    process_sync_tabs(
        &mut st,
        vec![payload(T0, Some(blind("zai")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    fake.clock.set_millis(T0 + 4_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 4_000, Some(healthy("zai")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        blind_ms_for("zai"),
        None,
        "an ok report must stop the blind streak from accumulating"
    );

    // A blind streak for a different adapter is independent (per-adapter metric).
    fake.clock.set_millis(T0 + 6_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 6_000, Some(blind("gemini")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    fake.clock.set_millis(T0 + 9_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 9_000, Some(blind("gemini")))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        blind_ms_for("gemini"),
        Some(3_000),
        "M37 T4: blind time is tracked per adapter"
    );
    assert_eq!(
        blind_ms_for("zai"),
        None,
        "z.ai never accumulated past the anchor"
    );
}

#[tokio::test]
async fn m37_t1_payload_without_health_keeps_metrics_untouched() {
    let _registry_guard = REGISTRY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    metrics::set_global(metrics::MetricsRegistry::new().into());
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let handles = fake.handles();
    let (push_tx, _) = broadcast::channel(8);
    let mut st = DaemonState::new(BraidConfig::default(), push_tx, handles);

    // A v0.2 extension payload (adapter_health: None) must be a no-op for the
    // blind-time metric — old clients never invent blind time.
    process_sync_tabs(
        &mut st,
        vec![payload(T0, None)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    fake.clock.set_millis(T0 + 60_000);
    process_sync_tabs(
        &mut st,
        vec![payload(T0 + 60_000, None)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        blind_ms_for("zai"),
        None,
        "payloads without adapter_health must not accumulate blind time"
    );
}
