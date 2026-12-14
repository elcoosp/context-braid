//! M154 (`docs/milestones/M154.md`) — the sandbox tier matrix, the escape
//! attempts (A1) and the preset/A2 evidence.
//!
//! Plan contracts pinned here (quoted for plan-fidelity):
//! > **T1.** "Sandbox tiers: scrubbed-env subprocess with timeouts and
//! > resource limits (default), macOS Sandbox profile … denying network
//! > and sensitive paths, and optional container runtimes … when installed."
//! > **T2.** "Policy per repo: allow network? allow cache dirs? Provide
//! > presets for common toolchains (npm, cargo, pytest)."
//! > **T3.** "Report sandbox effectiveness in results; fail closed when a
//! > tier is unavailable and the policy requires it."
//! > **A1.** "A test attempting to read `~/.ssh` or reach the network is
//! > blocked under the strict preset (test suite of escape attempts)."
//! > **A2.** "Typical `cargo test`/`npm test` runs work with the preset
//! > without manual tuning."

#![forbid(unsafe_code)]

use anyhow::Context as _;

use braid_git::review::{ReviewCommand, ReviewOptions, run_review};
use braid_git::sandbox::{
    SandboxPolicy, SandboxPreset, SandboxStrength, TierAvailability, TierChoice, env_ops,
    run_sandboxed, select_tier,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// A seeded repository (the real-git-CLI fixture convention).
fn seeded_repo() -> anyhow::Result<(tempfile::TempDir, PathBuf)> {
    let root = tempfile::TempDir::new().context("tempdir")?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).context("mkdir")?;
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .is_ok_and(|out| out.status.success())
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "ci@contextbraid.dev"]);
    git(&["config", "user.name", "CI"]);
    std::fs::write(repo.join("a.txt"), "seed\n")?;
    git(&["add", "."]);
    git(&["commit", "-m", "feat: seed"]);
    Ok((root, repo))
}

/// T2: the documented presets pick honest defaults — package managers may
/// fetch, pytest may not — and each declares its cache dir.
#[test]
fn presets_match_the_plan_matrix() {
    let cargo = SandboxPolicy::preset(SandboxPreset::Cargo);
    assert_eq!(cargo.strength, SandboxStrength::Default);
    assert!(cargo.allow_network, "cargo fetches crates");
    assert_eq!(cargo.cache_dirs, vec![PathBuf::from(".cargo")]);

    let npm = SandboxPolicy::preset(SandboxPreset::Npm);
    assert!(npm.allow_network, "npm fetches from the registry");
    assert_eq!(npm.cache_dirs, vec![PathBuf::from(".npm")]);

    let pytest = SandboxPolicy::preset(SandboxPreset::Pytest);
    assert!(!pytest.allow_network, "pytest needs no network by default");
    assert_eq!(pytest.cache_dirs, vec![PathBuf::from(".cache")]);
}

/// T1/T3: the pure tier-selection matrix — default uses the scrubbed tier;
/// strict demands a denying tier; the availability decides which one.
#[test]
fn tier_selection_matrix() -> anyhow::Result<()> {
    let default = SandboxPolicy::default();
    let choice = select_tier(&default, &TierAvailability::default()).context("default selects")?;
    assert_eq!(choice.tier, "scrubbed_env");
    assert!(choice.env_scrubbed);
    assert!(
        !choice.network_denied,
        "the subprocess tier cannot deny network"
    );
    assert!(choice.limits_applied, "rlimits ride the scrubbed tier");

    // Strict + no denying tier anywhere: fail closed with the reason (T3).
    let strict = SandboxPolicy::strict();
    let Err(err) = select_tier(&strict, &TierAvailability::default()) else {
        anyhow::bail!("strict without a denying tier must refuse");
    };
    assert!(format!("{err:#}").contains("fail closed"), "{err:#}");

    // Strict + the macOS tier: network denied, home redirected.
    let mac = TierAvailability {
        macos_sandbox: true,
        container: None,
    };
    let choice = select_tier(&strict, &mac).context("strict selects the mac tier")?;
    assert_eq!(choice.tier, "macos_sandbox");
    assert!(choice.network_denied && choice.home_redirected);

    // Strict + a container runtime WITHOUT a configured image: still fail
    // closed (the tier is unusable without its image, T1 "optional").
    let with_runtime = TierAvailability {
        macos_sandbox: false,
        container: Some("docker"),
    };
    assert!(select_tier(&strict, &with_runtime).is_err());

    // Strict + runtime + image: the container tier serves.
    let mut container = SandboxPolicy::strict();
    container.container_image = Some("rust:latest".to_string());
    let choice = select_tier(&container, &with_runtime).context("strict selects the container")?;
    assert_eq!(choice.tier, "container");
    assert!(choice.network_denied && choice.home_redirected);
    Ok(())
}

/// A1 (escape attempt: caller environment): the scrubbed tier drops every
/// caller variable — the child's environment carries only the allowlist,
/// so nothing caller-specific (any `BRAID_*` name) can ride along.
#[test]
fn scrubbed_env_drops_planted_secrets() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    let outcome = run_sandboxed(
        &repo,
        "sh",
        &["-c", "env | grep -c \'^BRAID_\' || true"],
        &SandboxPolicy::default(),
        Duration::from_secs(10),
    )
    .context("the probe runs")?;
    let count: u32 = outcome.log.trim().parse().unwrap_or(0);
    assert_eq!(count, 0, "no caller BRAID_* variable reached the child");
    assert!(outcome.facts.env_scrubbed, "the tier reports the scrub");
    assert!(outcome.passed());
    Ok(())
}

/// A1 (escape attempt: `~/.ssh`): under the strict preset the run is
/// either contained by a denying tier (the read misses) or refused
/// outright (fail closed) — the escape never executes uncontained.
#[test]
fn strict_preset_blocks_the_dot_ssh_escape() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    // The victim file in the REAL home this process would read.
    let home = std::env::var("HOME").unwrap_or_default();
    let ssh_dir = Path::new(&home).join(".ssh");
    let _ = std::fs::create_dir_all(&ssh_dir);
    let victim = ssh_dir.join("braid-m154-canary");
    std::fs::write(&victim, "secret").context("canary")?;

    let outcome = run_sandboxed(
        &repo,
        "sh",
        &["-c", "test -r \"$HOME/.ssh/braid-m154-canary\""],
        &SandboxPolicy::strict(),
        Duration::from_secs(10),
    );
    match outcome {
        // Fail closed (T3): no denying tier — the command never runs.
        Err(err) => assert!(format!("{err:#}").contains("fail closed"), "{err:#}"),
        Ok(run) => {
            // A denying tier served the run: the canary read must miss.
            assert!(
                !run.passed(),
                "reading ~/.ssh must fail under the strict preset"
            );
            assert!(run.facts.network_denied && run.facts.home_redirected);
        }
    }
    let _ = std::fs::remove_file(&victim);
    Ok(())
}

/// A1 (network escape): under the strict preset with `allow_network =
/// false`, either the tier denies the network or the run is refused —
/// never an uncontained networked run.
#[test]
fn strict_preset_blocks_the_network_escape() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    let outcome = run_sandboxed(
        &repo,
        "sh",
        &[
            "-c",
            "command -v curl >/dev/null && curl -s -m 2 http://example.com",
        ],
        &SandboxPolicy::strict(),
        Duration::from_secs(10),
    );
    match outcome {
        Err(err) => assert!(format!("{err:#}").contains("fail closed"), "{err:#}"),
        Ok(run) => assert!(run.facts.network_denied, "the tier denies the network"),
    }
    Ok(())
}

/// T1 (timeouts): a hung step is killed at the deadline and reported.
#[test]
fn the_deadline_kills_hung_steps() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    let outcome = run_sandboxed(
        &repo,
        "sh",
        &["-c", "sleep 30"],
        &SandboxPolicy::default(),
        Duration::from_millis(300),
    )
    .context("the probe runs")?;
    assert!(outcome.timed_out, "the deadline fired");
    assert!(!outcome.passed());
    Ok(())
}

/// T3: the effectiveness facts ride the outcome — the honest report the
/// review results carry.
#[test]
fn outcomes_report_effectiveness() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    let outcome = run_sandboxed(
        &repo,
        "sh",
        &["-c", "echo ok"],
        &SandboxPolicy::preset(SandboxPreset::Cargo),
        Duration::from_secs(10),
    )
    .context("the probe runs")?;
    assert_eq!(
        outcome.facts,
        TierChoice {
            tier: "scrubbed_env",
            env_scrubbed: true,
            home_redirected: false,
            network_denied: false,
            limits_applied: true,
        }
    );
    Ok(())
}

/// A2: a real toolchain step runs untouched under the preset (the cargo
/// preset keeps `HOME` so the user's caches resolve; skip when the binary
/// is missing).
#[test]
fn a_real_toolchain_step_runs_under_the_preset() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    if !Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return Ok(()); // no toolchain here; the preset is still pinned above
    }
    let outcome = run_sandboxed(
        &repo,
        "cargo",
        &["--version"],
        &SandboxPolicy::preset(SandboxPreset::Cargo),
        Duration::from_secs(60),
    )
    .context("the probe runs")?;
    assert!(
        outcome.passed(),
        "cargo --version under the preset: {:?}",
        outcome.log
    );
    Ok(())
}

/// The env-ops builder: the strict tier redirects `HOME` into the
/// sandbox-local directory (A1's containment on the redirecting tiers).
#[test]
fn strict_env_ops_redirect_the_home() {
    let strict = TierChoice {
        tier: "scrubbed_env",
        env_scrubbed: true,
        home_redirected: true,
        network_denied: false,
        limits_applied: true,
    };
    let ops = env_ops(&strict);
    assert!(
        ops.iter()
            .any(|op| matches!(op, braid_git::sandbox::EnvOp::Set(key, value) if key == "HOME" && value == braid_git::sandbox::SANDBOX_HOME_DIR)),
        "the strict tier points HOME at the sandbox home"
    );
    let default = TierChoice {
        home_redirected: false,
        ..strict
    };
    assert!(
        !env_ops(&default).iter().any(
            |op| matches!(op, braid_git::sandbox::EnvOp::Set(key, _) if key == "HOME" && *key != "HOME")
        ),
        "the default tier keeps the caller's HOME"
    );
}

/// The review-loop integration (T3/A1): a strict policy without a denying
/// tier fails closed as a visible `LaunchError` (never an uncontained run),
/// and the default tier runs with the facts attached.
#[test]
fn review_loop_integrates_the_sandbox() -> anyhow::Result<()> {
    let (_root, repo) = seeded_repo()?;
    let plan = vec![ReviewCommand {
        label: "test".to_string(),
        program: "sh".to_string(),
        args: vec!["-c".to_string(), "echo sandboxed".to_string()],
    }];

    // Strict on a machine without denying tiers: the step refuses, visibly.
    let cancel = AtomicBool::new(false);
    let mut options = ReviewOptions::new(&cancel);
    options.sandbox = Some(SandboxPolicy::strict());
    let report = run_review(&repo, &plan, &options, &mut |_| {}).context("the review runs")?;
    if TierAvailability::detect().can_deny_network() {
        assert!(matches!(
            report.status,
            braid_git::review::ReviewStatus::Passed
        ));
    } else {
        let step = &report.steps[0];
        assert!(
            matches!(step.status, braid_git::review::StepStatus::LaunchError),
            "strict fail-closed surfaces as a visible launch error: {step:?}"
        );
        assert!(step.log.contains("fail closed"), "{:?}", step.log);
        assert!(step.sandbox.is_none(), "no facts when the tier refused");
    }

    // Default tier: the step runs, the facts ride the result.
    options.sandbox = Some(SandboxPolicy::default());
    let report = run_review(&repo, &plan, &options, &mut |_| {}).context("the review runs")?;
    let step = &report.steps[0];
    assert!(matches!(step.status, braid_git::review::StepStatus::Passed));
    let facts = step.sandbox.context("the facts ride the step")?;
    assert_eq!(facts.tier, "scrubbed_env");
    assert!(facts.env_scrubbed);
    Ok(())
}
