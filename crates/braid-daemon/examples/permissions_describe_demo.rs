//! Permissions-center demo (M97, `docs/milestones/M97.md`): runs the
//! `permissions.describe` assembly against a scripted fake platform in a
//! scratch run dir — grants one permission, plants a stale-grant ledger
//! and an applied update, then prints the `{kind, state, stale, deep_link}`
//! table the center renders. `doctor`'s `tcc.stale` check reads the same
//! evidence.
//!
//! Run with: `cargo run -p braid-daemon --example permissions_describe_demo`.

use braid_daemon::doctor::{DoctorContext, DoctorOptions, remedy_text, run_doctor};
use braid_daemon::permissions_describe::{finalize, permissions_probe};
use braid_daemon::permissions_ledger::record_grants;
use braid_daemon::update::{UpdateOutcome, UpdateState, write_update_state};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use std::time::{SystemTime, UNIX_EPOCH};

struct FixedClock(u64);

impl braid_platform::Clock for FixedClock {
    fn now_millis(&self) -> u64 {
        self.0
    }
}

fn main() -> anyhow::Result<()> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let run_dir = std::env::temp_dir().join(format!(
        "braid-permissions-demo-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&run_dir)?;

    let mut config = BraidConfig::default();
    let socket = run_dir.join("braid.sock");
    config.daemon.socket_path = socket.to_string_lossy().into_owned();

    // The fake platform: accessibility granted, screen recording denied
    // (on Linux the real preflights are not exposed — Unknown, INV-15).
    let platform = FakePlatform::new();
    platform.permissions.set_state(
        braid_platform::PermissionKind::Accessibility,
        braid_platform::PermissionState::Granted,
    );

    // T2's evidence: the grant was confirmed at 1_000, the update applied
    // at 2_000 — the still-held grant predates the update → stale.
    record_grants(&run_dir, &["accessibility".to_string()], 1_000)?;
    write_update_state(
        &run_dir,
        &UpdateState {
            status: UpdateOutcome::Applied,
            version: "0.5.0-beta.2".to_string(),
            epoch_ms: 2_000,
        },
    )?;

    // The doctor link (T2) first, against the planted stale evidence: the
    // grant was last confirmed at 1_000, the update applied at 2_000 —
    // `tcc.stale` warns with the re-grant remedy.
    let mut config = BraidConfig::default();
    let socket = run_dir.join("braid.sock");
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    let context = DoctorContext {
        config,
        handles: platform.handles(),
        log_dir: run_dir.join("logs"),
        home_dir: run_dir.join("home"),
        search_path: String::new(),
        now_ms: 5_000,
        config_path: None,
        secrets_to_scrub: Vec::new(),
        drop_config_path: None,
        secret_store: None,
    };
    let results = run_doctor(&context, &DoctorOptions::default())?;
    println!("== braid doctor — tcc.* checks (planted stale evidence) ==");
    for result in results.iter().filter(|r| r.id.starts_with("tcc.")) {
        println!(
            "{:>17}  {:>7}  {}",
            result.id,
            format!("{:?}", result.status).to_lowercase(),
            result.evidence
        );
        if let Some(remedy) = &result.remedy_id {
            println!("    remedy: {}", remedy_text(remedy, "en"));
        }
    }

    // The describe the permissions center renders on open (the daemon
    // answers `permissions.describe`; here the same assembly runs inline).
    // The read re-confirms the still-held grant at 5_000 — the staleness
    // flag shows once (positive evidence), then the next read is fresh.
    let answer = permissions_probe(
        &*platform.handles().permissions,
        &FixedClock(5_000),
        &socket.to_string_lossy(),
    );
    let described = finalize(&answer, &run_dir)?;
    println!("\n== permissions.describe @ {} (M97) ==", run_dir.display());
    for entry in &described.permissions {
        println!(
            "{:>17}  {:>8}  stale={:<5}  {}",
            format!("{:?}", entry.kind).to_lowercase(),
            format!("{:?}", entry.state).to_lowercase(),
            entry.stale,
            entry.why
        );
        for degrade in &entry.degrades {
            println!("    degrades: {degrade}");
        }
        println!("    grant: {} ({})", entry.guidance_key, entry.deep_link);
    }
    std::fs::remove_dir_all(&run_dir).ok();
    Ok(())
}
