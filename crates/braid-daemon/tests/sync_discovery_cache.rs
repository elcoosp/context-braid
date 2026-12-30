//! Sync-path discovery reuse: repeated alert-triggering sync bursts must
//! share one repository discovery pass through the bounded TTL cache
//! instead of walking the configured roots on every burst.

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::domain::{AgentStatus, TabContextPayload, TaskHints};
use braid_model::{BraidConfig, TaskPhase};
use braid_platform::FakePlatform;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::broadcast;

const T0: u64 = 1_760_000_000_000;

fn tab(at_ms: u64, task: Option<TaskHints>) -> TabContextPayload {
    TabContextPayload {
        browser: "chrome".into(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: "https://jules.google.com/task/42".into(),
        title: "Fix the flaky widget test".into(),
        context_snippet: String::new(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: at_ms,
        adapter_health: None,
        task,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn hints(phase: TaskPhase, pr: Option<&str>) -> TaskHints {
    TaskHints {
        task_id: "42".into(),
        phase,
        repo_ref: Some("acme/widgets".into()),
        branch: None,
        pr_url: pr.map(str::to_string),
        progress: None,
    }
}

fn state_with_counter() -> (DaemonState, FakePlatform, Arc<AtomicUsize>) {
    let fake = FakePlatform::new();
    fake.clock.set_millis(T0);
    let handles = fake.handles();
    let (push_tx, _) = broadcast::channel(8);
    let mut config = BraidConfig::default();
    config.repos.auto_detect.enabled = false;
    let mut st = DaemonState::new(config, push_tx, handles);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    st.discovery = Arc::new(move |_, _, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(vec![(
            "widgets".to_string(),
            PathBuf::from("/repos/widgets"),
        )])
    });
    st.invalidate_discovery_cache();
    (st, fake, calls)
}

#[test]
fn two_alert_bursts_share_one_discovery_pass() {
    let (mut st, fake, calls) = state_with_counter();
    let pr = "https://github.com/acme/widgets/pull/42";
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::Running, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![tab(
            T0 + 1_000,
            Some(hints(TaskPhase::WaitingReview, Some(pr))),
        )],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![tab(T0 + 2_000, Some(hints(TaskPhase::Failed, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        fake.notifier.recorded().len(),
        2,
        "both task alerts delivered"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the second alert burst reused the cached discovery result"
    );
}

#[test]
fn dashboard_build_and_sync_burst_share_the_same_cache() {
    let (mut st, fake, calls) = state_with_counter();
    let inputs = st.dashboard_inputs();
    let _ = (inputs.discovery)(&inputs.roots, &inputs.pinned, &[]).expect("dashboard discovery");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the first pass scanned");
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::Running, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![tab(T0 + 1_000, Some(hints(TaskPhase::WaitingReview, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(fake.notifier.recorded().len(), 1, "the alert delivered");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the sync burst reused the dashboard's discovery pass"
    );
}

#[test]
fn invalidation_forces_a_fresh_discovery_pass() {
    let (st, _fake, calls) = state_with_counter();
    let inputs = st.dashboard_inputs();
    let _ = (inputs.discovery)(&inputs.roots, &inputs.pinned, &[]).expect("first pass");
    st.invalidate_discovery_cache();
    let inputs = st.dashboard_inputs();
    let _ = (inputs.discovery)(&inputs.roots, &inputs.pinned, &[]).expect("second pass");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "an invalidated cache scans again"
    );
}

#[test]
fn a_snapshot_closure_from_before_a_scanner_swap_never_poisons_the_cache() {
    let (mut st, _fake, _calls) = state_with_counter();
    let old_closure = st.cached_discovery(T0);
    let fresh_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&fresh_calls);
    st.discovery = Arc::new(move |_, _, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(vec![("fresh".to_string(), PathBuf::from("/repos/fresh"))])
    });
    st.invalidate_discovery_cache();
    let _ = (old_closure)(&[], &[], &[]).expect("old snapshot closure still answers");
    let repos = st
        .discovery_cache
        .lookup(&st.discovery, &[], &[], &[], T0)
        .expect("fresh lookup");
    assert_eq!(
        fresh_calls.load(Ordering::SeqCst),
        1,
        "the swapped scanner ran instead of a hit on the old snapshot's result"
    );
    assert_eq!(repos[0].0, "fresh");
}
