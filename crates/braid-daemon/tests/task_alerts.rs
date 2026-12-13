//! M43 T3/A1 (`docs/milestones/M43.md`): the coding-agent task alerts —
//! the daemon phase-entry policy, the exactly-once dedup and the PR deep
//! link on the notification payload.
//!
//! Plan pins, quoted verbatim:
//! - **T3** "Add notifications for 'PR ready for review' / 'task failed'
//!   with deep links."
//! - **A1** "A task that completes while the tab is in the background
//!   triggers exactly one notification with the PR link."
//!
//! Uses the deterministic `FakePlatform` (M24): no sleeps, no macOS.

use braid_daemon::{DaemonState, process_sync_tabs};
use braid_model::domain::{AgentStatus, TabContextPayload, TaskHints};
use braid_model::{BraidConfig, TaskPhase};
use braid_platform::FakePlatform;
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

fn state(clock_ms: u64) -> (DaemonState, FakePlatform) {
    let fake = FakePlatform::new();
    fake.clock.set_millis(clock_ms);
    let handles = fake.handles();
    let (push_tx, _) = broadcast::channel(8);
    let st = DaemonState::new(BraidConfig::default(), push_tx, handles);
    (st, fake)
}

#[test]
fn waiting_review_entry_never_double_alerts() {
    let pr = "https://github.com/acme/widgets/pull/42";
    // Warm the session: the first burst never notifies (is_first_seen).
    let (mut st, fake) = state(T0);
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::WaitingReview, Some(pr))))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert!(
        fake.notifier.recorded().is_empty(),
        "the first burst never notifies (the session is still fresh)"
    );

    // A repeat of the same phase must never re-alert (INV-14).
    let (mut st, fake) = state(T0);
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::WaitingReview, Some(pr))))],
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
    assert!(
        fake.notifier.recorded().is_empty(),
        "no alert for a same-phase repeat after the silent first burst"
    );

    // pr_opened carries no second alert: the review entry is the alert.
    let (mut st, fake) = state(T0);
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::PrOpened, Some(pr))))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    process_sync_tabs(
        &mut st,
        vec![tab(T0 + 1_000, Some(hints(TaskPhase::PrOpened, Some(pr))))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert!(
        fake.notifier.recorded().is_empty(),
        "a sticky terminal phase fires no second alert (A1: exactly one)"
    );
}

#[test]
fn a_live_session_alerts_once_with_the_pr_url() {
    let pr = "https://github.com/acme/widgets/pull/42";
    let (mut st, fake) = state(T0);
    // Warm the session (first burst is always silent).
    process_sync_tabs(
        &mut st,
        vec![tab(T0, Some(hints(TaskPhase::Running, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(fake.notifier.recorded().len(), 0);

    // The task moves to waiting_review in the background: one alert with
    // the PR deep link (A1/T3).
    process_sync_tabs(
        &mut st,
        vec![tab(
            T0 + 1_000,
            Some(hints(TaskPhase::WaitingReview, Some(pr))),
        )],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let recorded = fake.notifier.recorded();
    assert_eq!(recorded.len(), 1, "exactly one task alert (A1)");
    assert_eq!(
        recorded[0].url, pr,
        "the notification deep-links to the PR (A1)"
    );
    assert!(
        matches!(recorded[0].kind, braid_platform::AlertKind::TaskReview),
        "the alert kind is the dedicated task-review alert (T3)"
    );

    // A failed phase later fires its own alert once (T3).
    process_sync_tabs(
        &mut st,
        vec![tab(T0 + 2_000, Some(hints(TaskPhase::Failed, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let recorded = fake.notifier.recorded();
    assert_eq!(recorded.len(), 2, "the failed phase entry alerts once (T3)");
    assert!(
        matches!(recorded[1].kind, braid_platform::AlertKind::TaskFailed),
        "the second alert is the task-failed alert"
    );

    // Sticky terminal: no more alerts afterwards (INV-14).
    process_sync_tabs(
        &mut st,
        vec![tab(T0 + 3_000, Some(hints(TaskPhase::Failed, None)))],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    assert_eq!(
        fake.notifier.recorded().len(),
        2,
        "sticky failed never re-alerts (INV-14)"
    );
}
