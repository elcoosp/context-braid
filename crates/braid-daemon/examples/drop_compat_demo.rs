//! Demonstrates the Drop compatibility suite (M157, `docs/milestones/M157.md`):
//! the versioned matrix drives method selection (T3), and a capability
//! regression is detected and reported (A2). Run with
//! `cargo run -p braid-daemon --example drop_compat_demo`.

use braid_daemon::drop_compat::{
    DropMethodSelector, MatrixMethodSelector, RecordingReporter, RegressionReporter,
    SandboxCapabilityMatrix, detect_regressions, select_capability,
};
use braid_daemon::drop_transport::DropSettings;

fn main() -> anyhow::Result<()> {
    let matrix = SandboxCapabilityMatrix::default_matrix();
    println!("matrix version: {}", matrix.version);
    for platform in &matrix.platforms {
        println!(
            "  {} — shell={}, python={}, github={}, arbitrary={}",
            platform.platform,
            platform.has_shell,
            platform.has_python,
            platform.can_reach_github,
            platform.can_reach_arbitrary_https
        );
    }

    let selector = MatrixMethodSelector::new();
    let github = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    for platform in ["codex-cli", "python-only-sandbox", "locked-sandbox"] {
        let choice = selector.select(&matrix, &github, platform);
        let cap = select_capability(&matrix, &github, platform);
        println!(
            "{platform}: capability={cap:?} transport={kind} — {rationale}",
            kind = choice.transport_kind,
            rationale = choice.rationale
        );
    }

    // M157 A2 — a regression: the current matrix drops the shell on codex-cli.
    let mut current = matrix.clone();
    if let Some(platform) = current.find_mut("codex-cli") {
        platform.has_shell = false;
    }
    let regressions = detect_regressions(&matrix, &current);
    println!("detected {} regression(s)", regressions.len());
    let reporter = RecordingReporter::new();
    for regression in &regressions {
        // RegressionReporter::report_regression is async — block on it via a
        // tiny current-thread runtime (the demo is a CLI, not a daemon).
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(reporter.report_regression(regression))?;
        println!(
            "  reported: {} lost {:?}",
            regression.platform, regression.lost_capabilities
        );
    }
    println!("recorded {} report(s)", reporter.reports().len());

    // The probe prompt the user runs to extend the matrix (T1).
    println!(
        "\n# probe prompt:\n{}",
        braid_daemon::drop_compat::capability_probe_prompt()
    );
    Ok(())
}
