//! M24 A2/A3 — deterministic scenarios over the [`Scenario`] DSL
//! (`docs/milestones/M24.md`): time-dependent daemon logic exercised with a
//! scripted [`FakeClock`] timeline — no sleeps for synchronization, the
//! clock is set by the scenario.
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **M24 A2** — "All time-dependent logic is testable without `sleep`."
//!   (see `mute_window_expires_on_the_scripted_clock`)
//! - **M24 A3** — "A scenario DSL example reproduces the bug 'second ZIP
//!   within 30 s delayed' in < 30 lines." (see `second_zip_within_30s_is_captured`)

use braid_daemon::Daemon;
use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_platform::FakePlatform;
use braid_platform::scenario::Scenario;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn zip_tab(artifact: &str, at_ms: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "chromium".to_string(),
        window_id: 1,
        tab_id: i64::try_from(artifact.len()).unwrap_or(1),
        opener_tab_id: None,
        incognito: false,
        url: format!("https://chat.example.com/c/solo-session/{artifact}"),
        title: format!("solo-session artifact {artifact}"),
        context_snippet: String::new(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: at_ms,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Bounded readiness poll (harness synchronization, not logic timing): the
/// M11 refresh pipeline publishes recompositions on its own cadence, so
/// dashboard reads wait until `pred` holds (20 ms cadence, 3 s cap).
fn wait_dashboard(
    registry: &braid_daemon::RegistryHandle,
    handle: &tokio::runtime::Handle,
    mut pred: impl FnMut(&[braid_model::domain::ProjectWorkspace]) -> bool,
) -> anyhow::Result<Vec<braid_model::domain::ProjectWorkspace>> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snapshot = handle.block_on(registry.dashboard_snapshot())?;
        if pred(&snapshot) {
            return Ok((*snapshot).clone());
        }
        if Instant::now() >= deadline {
            anyhow::bail!("dashboard never satisfied the scenario predicate");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// **M24 A2** — "All time-dependent logic is testable without `sleep`." The
/// mute window is a pure function of the scripted clock: arm it at t=1 s,
/// observe it armed at t=2 s, and expired once the clock passes its
/// deadline — the timeline itself never waits.
#[test]
fn mute_window_expires_on_the_scripted_clock() -> anyhow::Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    let handle = rt.handle().clone();
    let platform = FakePlatform::new();
    let repo_root = std::env::temp_dir().join(format!(
        "braid-m24-a2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    let repo_dir = repo_root.join("solo-session");
    std::fs::create_dir_all(&repo_dir)?;
    gix::init(&repo_dir)?;
    let mut config = braid_model::BraidConfig::default();
    config.repos.root_dir = repo_root.to_string_lossy().into_owned();
    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = rt.block_on(async { Daemon::start(config, push_tx, platform.handles()).await })?;
    let registry = daemon.registry.clone();

    // Observations are taken *inside* the scripted steps: the M11 snapshot
    // store reflects the last published recomposition, so the armed state is
    // read while the scripted clock is still inside the mute window. The
    // bounded `wait_dashboard` poll is harness synchronization (recompose
    // lag), not logic timing — the clock is set by the scenario, never by a
    // real wait.
    let mute_states = std::cell::RefCell::new(Vec::<(u64, u64)>::new());
    let armed_seen = std::cell::Cell::new(false);
    let expired_seen = std::cell::Cell::new(false);
    Scenario::on(platform)
        .with(1_000, |fake| {
            let _ = &fake;
            let until = handle
                .block_on(registry.toggle_mute("solo-session".to_string(), 10_000))
                .map_err(|err| anyhow::anyhow!("mute toggle failed: {err:#}"))
                .unwrap_or(0);
            mute_states.borrow_mut().push((1_000, until));
        })
        .with(2_000, |fake| {
            let _ = handle.block_on(registry.sync_tabs(
                vec![zip_tab("artifact-1", 2_000)],
                braid_daemon::session::DEFAULT_PROFILE.to_string(),
            ));
            let _ = fake;
            // At t=2 s (inside the window) the dashboard shows the repo muted.
            let armed = wait_dashboard(&registry, &handle, |projects| {
                projects
                    .iter()
                    .any(|p| p.repo_name == "solo-session" && p.muted_until_ms > 2_000)
            });
            armed_seen.set(
                armed.is_ok_and(|projects| projects.iter().any(|p| p.repo_name == "solo-session")),
            );
        })
        .with(11_000, |fake| {
            let _ = handle.block_on(registry.sync_tabs(
                vec![zip_tab("artifact-2", 11_000)],
                braid_daemon::session::DEFAULT_PROFILE.to_string(),
            ));
            let _ = fake;
            // At t=11 s (past the deadline) the mute has expired — the same
            // logic that needed a real 10 s wait now runs synchronously.
            let expired = wait_dashboard(&registry, &handle, |projects| {
                projects
                    .iter()
                    .any(|p| p.repo_name == "solo-session" && p.muted_until_ms == 0)
            });
            expired_seen.set(
                expired
                    .is_ok_and(|projects| projects.iter().any(|p| p.repo_name == "solo-session")),
            );
        })
        .run(|_fake, _at_ms| {});

    let recorded = mute_states.borrow();
    assert!(
        recorded.first().is_some_and(|(_, until)| *until > 1_000),
        "the mute window is armed relative to the scripted clock: {recorded:?}"
    );
    drop(recorded);
    assert!(armed_seen.get(), "armed mute is visible on the dashboard");
    assert!(
        expired_seen.get(),
        "expired mute is pruned from the dashboard"
    );
    let _ = std::fs::remove_dir_all(&repo_root);
    Ok(())
}

/// **M24 A3** — "A scenario DSL example reproduces the bug 'second ZIP
/// within 30 s delayed' in < 30 lines." (M0 finding H-051: a global 30 s
/// per-tab limiter delayed/missed a second ZIP.) The daemon-side half of the
/// pipeline must accept the second, different artifact inside the window
/// (nothing dropped); a byte-identical replay deduplicates exactly once
/// (H-062). The scenario block below is the < 30-line example.
#[test]
fn second_zip_within_30s_is_captured() -> anyhow::Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    let handle = rt.handle().clone();
    let platform = FakePlatform::new();
    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = rt.block_on(async {
        Daemon::start(
            braid_model::BraidConfig::default(),
            push_tx,
            platform.handles(),
        )
        .await
    })?;
    let registry = Arc::new(daemon.registry.clone());

    // ---- M24 A3: the < 30-line H-051 scenario -------------------------
    let outcomes = std::cell::RefCell::new(Vec::new());
    Scenario::on(platform)
        .with(1, |_| {
            // Artifact #1 lands at t=0 (the scenario clock reads t=0).
            let outcome = handle.block_on(registry.sync_tabs(
                vec![zip_tab("zip-1", 0)],
                braid_daemon::session::DEFAULT_PROFILE.to_string(),
            ));
            outcomes
                .borrow_mut()
                .push((0, outcome.ok().map(|o| (o.accepted, o.deduplicated))));
        })
        .with(5_000, |_| {
            // Artifact #2 five seconds later — inside the 30 s window
            // H-051 used to drop it in.
            let outcome = handle.block_on(registry.sync_tabs(
                vec![zip_tab("zip-2", 5_000)],
                braid_daemon::session::DEFAULT_PROFILE.to_string(),
            ));
            outcomes
                .borrow_mut()
                .push((5_000, outcome.ok().map(|o| (o.accepted, o.deduplicated))));
        })
        .with(6_000, |_| {
            // A byte-identical replay of artifact #2 deduplicates (H-062)
            // instead of double-counting the artifact.
            let outcome = handle.block_on(registry.sync_tabs(
                vec![zip_tab("zip-2", 5_000)],
                braid_daemon::session::DEFAULT_PROFILE.to_string(),
            ));
            outcomes
                .borrow_mut()
                .push((6_000, outcome.ok().map(|o| (o.accepted, o.deduplicated))));
        })
        .run(|_, _| {});
    // ---- end of the < 30-line example ---------------------------------
    let recorded = outcomes.into_inner();
    assert_eq!(recorded.len(), 3, "every scripted step ran");
    assert_eq!(recorded[0].1, Some((1, 0)), "artifact #1 accepted");
    assert_eq!(
        recorded[1].1,
        Some((1, 0)),
        "artifact #2 accepted within the window"
    );
    assert_eq!(
        recorded[2].1,
        Some((0, 1)),
        "identical replay deduplicated (H-062)"
    );
    Ok(())
}
