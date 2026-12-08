//! M88 demo (`docs/milestones/M88.md`): drive the freshness tracker
//! through one good refresh and the plan's degradation scenarios —
//! airplane mode, an expired credential, a 403 secondary rate limit and a
//! DNS failure — printing the exact state the dashboard payload carries.
//!
//! Run: `cargo run -p braid-git --example forge_freshness_demo`

use braid_git::forge::ForgeError;
use braid_git::forge_freshness::{Field, FreshnessTracker};

fn main() {
    let tracker = FreshnessTracker::new(
        std::time::Duration::from_secs(120),
        std::time::Duration::from_secs(15),
        std::time::Duration::from_secs(600),
    );

    // T1: a good fetch is live.
    tracker.record_success("mono", Field::Receipts);
    println!(
        "mono/receipts           {:?}",
        tracker.classify("mono", Field::Receipts)
    );

    // T3 airplane mode: last-good data survives, the field goes stale.
    tracker.record_failure(
        "mono",
        Field::Receipts,
        &anyhow::Error::new(ForgeError::Network("connection refused".into())),
    );
    println!(
        "mono/receipts (offline) {:?}",
        tracker.classify("mono", Field::Receipts)
    );

    // T3 401: no data ever fetched — the credential state is first-class.
    tracker.record_failure(
        "fresh-clone",
        Field::BranchCi,
        &anyhow::Error::new(ForgeError::Auth),
    );
    println!(
        "fresh-clone/branch_ci   {:?}",
        tracker.classify("fresh-clone", Field::BranchCi)
    );

    // A2: a 403 secondary limit surfaces the reset time.
    tracker.record_failure(
        "busy-repo",
        Field::BranchPr,
        &anyhow::Error::new(ForgeError::RateLimit {
            retry_after_secs: Some(1800),
        }),
    );
    println!(
        "busy-repo/branch_pr     {:?}",
        tracker.classify("busy-repo", Field::BranchPr)
    );

    // T3 DNS failure.
    tracker.record_failure(
        "moved-host",
        Field::RunEvents,
        &anyhow::Error::new(ForgeError::Network(
            "dns lookup failed for api.github.com".into(),
        )),
    );
    println!(
        "moved-host/run_events   {:?}",
        tracker.classify("moved-host", Field::RunEvents)
    );

    // T2: the backoff windows widen per consecutive failure (15 s base).
    for attempt in 1..=3_u32 {
        tracker.record_failure(
            "busy-repo",
            Field::RunEvents,
            &anyhow::Error::new(ForgeError::Timeout),
        );
        println!(
            "busy-repo/run_events attempt {attempt}: backoff {:?} · due {}",
            tracker.backoff_window("busy-repo", Field::RunEvents),
            tracker.refresh_due("busy-repo", Field::RunEvents),
        );
    }

    // T2: "work offline" refuses every attempt; payloads stay honest.
    braid_git::forge_freshness::set_forge_offline(true);
    println!(
        "offline payload for busy-repo: {:?}",
        braid_git::forge_freshness::payloads("busy-repo")
    );
    braid_git::forge_freshness::set_forge_offline(false);
}
