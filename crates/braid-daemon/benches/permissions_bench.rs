//! Permissions-center benchmark (M97, `docs/milestones/M97.md`): the
//! `permissions.describe` assembly — probe answer → staleness finalize →
//! wire result — over the fake probe and a scratch run dir, the same
//! shape the daemon serves per request. Runs with
//! `cargo test -p braid-daemon --benches`.

use braid_daemon::permissions_describe::{finalize, permissions_probe};
use braid_daemon::update::{UpdateOutcome, UpdateState, write_update_state};
use braid_platform::FakePermissionProbe;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct FixedClock(u64);

impl braid_platform::Clock for FixedClock {
    fn now_millis(&self) -> u64 {
        self.0
    }
}

fn scratch_run_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "braid-permissions-bench-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("scratch run dir");
    dir
}

fn main() -> anyhow::Result<()> {
    const ITERATIONS: u32 = 2_000;
    println!("== braid permissions.describe bench (M97) ==");
    let probe = FakePermissionProbe::default();
    probe.set_state(
        braid_platform::PermissionKind::Accessibility,
        braid_platform::PermissionState::Granted,
    );
    probe.set_state(
        braid_platform::PermissionKind::ScreenRecording,
        braid_platform::PermissionState::Denied,
    );
    let run_dir = scratch_run_dir("describe");
    // One applied update: the finalize reads it and re-confirms the
    // grant into the ledger every iteration (the real per-request shape).
    write_update_state(
        &run_dir,
        &UpdateState {
            status: UpdateOutcome::Applied,
            version: "0.5.0-beta.2".to_string(),
            epoch_ms: 1_000,
        },
    )?;

    let start = Instant::now();
    for tick in 0..ITERATIONS {
        let answer = permissions_probe(
            &probe,
            &FixedClock(10_000 + u64::from(tick)),
            "/run/braid.sock",
        );
        let described = black_box(finalize(&answer, &run_dir)?);
        black_box(described.checked_at_ms);
    }
    let elapsed = start.elapsed();
    let per_call = elapsed / ITERATIONS;
    println!(
        "{ITERATIONS} describe assemblies in {elapsed:?} — {per_call:?}/call (probe + ledger read/write + staleness)"
    );
    // Recorded, not gated (the M27 convention): the budgets gate enforces
    // the loadtest metrics; this number is the per-call mean for reference
    // — the describe is a cold-ish read (two preflight probes + two small
    // file reads + one atomic write) riding the `config.describe`-class
    // 1 ms read budget.
    std::fs::remove_dir_all(&run_dir).ok();
    Ok(())
}
