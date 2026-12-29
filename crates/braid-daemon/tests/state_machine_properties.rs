//! M25 property suite — state machine and dedup caches
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan line (M25 **T2**): "…state machine never emits duplicate
//! alerts for the same turn; dedup caches stay bounded." Also INV-14
//! (exactly-once user-visible effects) and INV-13 (bounded resources).
//!
//! The end-to-end half drives `process_sync_tabs` over the deterministic
//! `FakePlatform` (M24: fakes, not sleeps): random status bursts for one tab
//! with the fake clock advanced past the 1.5 s working window between bursts.
//! The exactly-once oracle is the durable mirror the caller persists: every
//! `WriteOp::RecordNotification` carries the stable alert id (H-047), and a
//! well-behaved pipeline emits each id at most once per run.

use braid_daemon::session::ALERTS_CAP;
use braid_daemon::{AlertDedup, DaemonState, TabKey, process_sync_tabs};
use braid_model::domain::AgentStatus as Status;
use braid_model::{BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::WriteOp;
use proptest::prelude::*;
use tokio::sync::broadcast;

/// Working-window confirmation threshold used by the daemon policy.
const MIN_WORKING_MS: u64 = 1_500;

fn payload(status: Status, is_focused: bool, at: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: 7,
        tab_id: 42,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com/c/1".into(),
        title: "audit oxide".into(),
        context_snippet: "Running tests".into(),
        status,
        is_focused,
        window_bounds: None,
        updated_at_ms: at,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn daemon(fake: &FakePlatform) -> DaemonState {
    let (tx, _) = broadcast::channel(64);
    // Empty repository root: pure state-machine tests must not scan the
    // host's real repositories on every sync pass.
    let mut config = BraidConfig::default();
    let empty =
        std::env::temp_dir().join(format!("braid-props-empty-repos-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&empty);
    config.repos.root_dir = empty.to_string_lossy().into_owned();
    DaemonState::new(config, tx, fake.handles())
}

proptest! {
    // M25 T2 / INV-14: no stable alert id is ever emitted twice for one run
    // of arbitrary status bursts — the mirror ops the caller would persist
    // contain each dedup key exactly once.
    #[test]
    fn never_two_alerts_for_the_same_dedup_key(
        statuses in proptest::collection::vec(
            prop_oneof![
                4 => Just(Status::Working),
                3 => Just(Status::Idle),
                2 => Just(Status::NeedsAttention),
                1 => Just(Status::Completed),
            ],
            1..24,
        ),
        focus in proptest::collection::vec(any::<bool>(), 1..24),
    ) {
        let fake = FakePlatform::new();
        let mut st = daemon(&fake);
        fake.clock.set_millis(1_760_000_000_000);
        let mut ids: Vec<String> = Vec::new();
        // A completed turn hands the Drop Inbox pass to the background
        // executor (sync.rs), so the burst loop runs inside a runtime; the
        // assertions stay outside the async block.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let Ok(runtime) = runtime else {
            return Err(TestCaseError::Fail("tokio runtime unavailable".into()));
        };
        runtime.block_on(async {
            for (i, status) in statuses.into_iter().enumerate() {
                if i % 2 == 1 {
                    fake.clock.advance(MIN_WORKING_MS + 10);
                }
                let now = st.platform.clock.now_millis();
                let burst =
                    process_sync_tabs(&mut st, vec![payload(status, focus[i % focus.len()], now)], braid_daemon::session::DEFAULT_PROFILE);
                for op in burst {
                    if let WriteOp::RecordNotification { dedup_key, .. } = op {
                        ids.push(dedup_key);
                    }
                }
            }
        });
        ids.sort();
        let duplicates = ids.windows(2).filter(|w| w[0] == w[1]).count();
        let all_ids = format!("{ids:?}");
        prop_assert_eq!(duplicates, 0, "{}", format!("duplicate alert dedup keys: {all_ids}"));
    }
}

// M25 T2 / INV-13: the alert dedup cache stays bounded under arbitrary
// insert churn, and INV-14's insert-freshness: every id reports fresh
// exactly once (until expiry). Fewer cases than the default because each
// case walks the full cap-sized stream.
proptest! {
    #![proptest_config(dedup_churn_config())]
    #[test]
    fn alert_dedup_is_bounded_and_reports_fresh_once(
        ids in proptest::collection::vec("[0-9a-z]{0,6}", ALERTS_CAP + 16),
        stamps in proptest::collection::vec(0u64..10_000, ALERTS_CAP + 16),
    ) {
        let mut dedup = AlertDedup::new();
        let mut seen = std::collections::HashSet::new();
        for (i, id) in ids.into_iter().enumerate() {
            let fresh = dedup.insert(id.clone(), stamps[i]);
            let first_time = seen.insert(id);
            prop_assert_eq!(fresh, first_time, "insert freshness diverged from first-seen");
            prop_assert!(dedup.len() <= ALERTS_CAP, "dedup cache exceeded its cap");
        }
    }
}

/// Small case count for the cap-length churn stream (4k+ inserts per case).
fn dedup_churn_config() -> proptest::test_runner::Config {
    proptest::test_runner::Config::with_cases(32)
}

/// The pure policy (H-071) is deterministic: same inputs, same decision.
#[test]
fn decide_alerts_is_pure_and_stable() {
    use braid_daemon::sync::decide_alerts;
    for status in [
        Status::Working,
        Status::Idle,
        Status::NeedsAttention,
        Status::Completed,
    ] {
        for confirmed in [true, false] {
            let a = decide_alerts(status, confirmed, 5);
            let b = decide_alerts(status, confirmed, 5);
            assert_eq!(
                a, b,
                "pure alert policy diverged for {status:?}/{confirmed}"
            );
        }
    }
}

/// After a full sync pass over heavy churn, the daemon's alert dedup set is
/// still bounded (INV-13 at the state level, mirrors `AlertDedup`).
#[test]
fn daemon_alert_dedup_state_stays_bounded() {
    let fake = FakePlatform::new();
    let mut st = daemon(&fake);
    fake.clock.set_millis(1_760_000_000_000);
    for turn in 0u64..(u64::try_from(ALERTS_CAP).unwrap_or(u64::MAX) + 64) {
        fake.clock.advance(MIN_WORKING_MS + turn % 7);
        let status = if turn % 3 == 0 {
            Status::NeedsAttention
        } else {
            Status::Idle
        };
        let now = st.platform.clock.now_millis();
        process_sync_tabs(
            &mut st,
            vec![payload(status, false, now)],
            braid_daemon::session::DEFAULT_PROFILE,
        );
        assert!(
            st.alert_dedup.len() <= ALERTS_CAP,
            "state dedup exceeded cap"
        );
    }
}

/// Tab keys stay stable across the burst sequence (session identity, M13):
/// the browser epoch does not change without a restart boundary.
#[test]
fn tab_key_epoch_is_stable_without_restart() {
    let fake = FakePlatform::new();
    let mut st = daemon(&fake);
    fake.clock.set_millis(1_760_000_000_000);
    let first = TabKey::new("brave", 7, 42, st.browser_epoch("brave"));
    let now = st.platform.clock.now_millis();
    process_sync_tabs(
        &mut st,
        vec![payload(Status::Working, false, now)],
        braid_daemon::session::DEFAULT_PROFILE,
    );
    let second = TabKey::new("brave", 7, 42, st.browser_epoch("brave"));
    assert_eq!(first, second, "epoch moved without a restart boundary");
}
