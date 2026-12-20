//! M66 T1 (`docs/milestones/M66.md`) acceptance tests for the auto-detection
//! sources of the repository discovery engine.
//!
//! The first test pins the plan line verbatim:
//! > **T1.** Support `repos.roots[]` with per-root depth and ignore globs
//! > (`.gitignore`-style), explicit pinned repos, auto-detection from editor
//! > workspaces and shell cwd history; validate `.git` dir/file via
//! > `gix::discover`.
//!
//! Fixtures shell out to the `git` CLI (same convention as
//! `tests/repo_discovery.rs`) and build throwaway `$HOME` trees; everything
//! else runs through [`braid_git::auto_detect`] and
//! [`braid_git::discovery`].

use anyhow::{Result, ensure};
use braid_git::auto_detect::{
    AutoDetectInputs, MAX_CANDIDATES, candidate_paths, history_targets_from,
};
use braid_git::discovery::{DiscoveredRepo, RepoRoot, discover, discover_from};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// Creates a non-bare git repository with one commit at `repo_dir`.
fn init_temp_git_repo(repo_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(repo_dir)?;
    run_git(repo_dir, &["init", "-b", "main"])?;
    run_git(repo_dir, &["config", "user.email", "ci@contextbraid.dev"])?;
    run_git(repo_dir, &["config", "user.name", "CI"])?;
    std::fs::write(repo_dir.join("README.md"), "# Demo Cockpit\n")?;
    run_git(repo_dir, &["add", "."])?;
    run_git(repo_dir, &["commit", "-m", "feat: initial commit"])?;
    Ok(())
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// Writes a minimal `JetBrains` `recentProjects.xml` naming `project_dir`
/// (the `$USER_HOME$` form the IDE itself stores — the recorded path is
/// home-relative, exactly like the IDE's own recents file).
fn write_jetbrains_recents(home: &Path, project_dir: &Path) -> Result<()> {
    anyhow::ensure!(
        project_dir.starts_with(home),
        "fixture project must live under the fake home"
    );
    let relative = project_dir
        .strip_prefix(home)
        .map(|rest| format!("/{}", rest.to_string_lossy()))
        .map_err(|_| anyhow::anyhow!("fixture project must live under the fake home"))?;
    let dir = home
        .join(".config")
        .join("JetBrains")
        .join("IntelliJIdea2024.2")
        .join("options");
    fs::create_dir_all(&dir)?;
    let project = relative;
    let mut raw = String::from(
        "<application>\n  <component name=\"RecentProjectsManager\">\n    \
         <option name=\"additionalInfo\">\n      <map>\n        \
         <entry key=\"$USER_HOME$",
    );
    raw.push_str(&project);
    raw.push_str(
        "\">\n          <value>\n            \
         <RecentProjectMetaInfo opened=\"true\" />\n          </value>\n        \
         </entry>\n      </map>\n    </option>\n  </component>\n</application>\n",
    );
    fs::write(dir.join("recentProjects.xml"), raw)?;
    Ok(())
}

/// Writes a zsh-style history naming the given directories through `cd`.
fn write_zsh_history(home: &Path, targets: &[&str]) -> Result<()> {
    let mut raw = String::new();
    for (tick, target) in targets.iter().enumerate() {
        let stamp = 1_000_000 + tick;
        let line = format!(": 17{stamp:08}:0;cd {target}\n");
        raw.push_str(&line);
    }
    fs::write(home.join(".zsh_history"), raw)?;
    Ok(())
}

/// The acceptance criterion: with **no configured roots at all**, the two
/// declared sources surface real repositories — the `cd` history names one,
/// the editor recents name another — and neither a plain directory nor a
/// stale path leaks into the result. Every emitted repo is validated through
/// `gix::discover` (T1) and honestly flagged as auto-detected.
#[test]
fn auto_detected_repos_surface_without_configured_roots() -> Result<()> {
    let home = TempDir::new()?;
    let home = home.path();

    // Source 1 — shell cwd history names a real repository and a plain
    // directory (which must never surface).
    let alpha = home.join("w").join("alpha");
    init_temp_git_repo(&alpha)?;
    let plain = home.join("w").join("notes");
    fs::create_dir_all(&plain)?;
    write_zsh_history(home, &["~/w/alpha", "~/w/notes", "~/w/gone-with-the-wind"])?;

    // Source 2 — the editor recents name a second real repository.
    let beta = home.join("w").join("beta");
    init_temp_git_repo(&beta)?;
    write_jetbrains_recents(home, &beta)?;

    let inputs = AutoDetectInputs::new(home);
    let candidates = candidate_paths(&inputs);

    let names: Vec<String> = candidates
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    ensure!(
        names.iter().any(|name| name == "alpha") && names.iter().any(|name| name == "beta"),
        "both sources must contribute candidates: {names:?}"
    );
    ensure!(
        !names.iter().any(|name| name == "notes"),
        "a plain directory from the history must not surface: {names:?}"
    );
    ensure!(
        !names.iter().any(|name| name == "gone-with-the-wind"),
        "a stale history path must not surface: {names:?}"
    );

    // The auto stage of the discovery engine validates and emits.
    let empty: [RepoRoot; 0] = [];
    let report = discover_from(&empty, &[], &candidates);
    let listed: Vec<&DiscoveredRepo> = report
        .repos
        .iter()
        .filter(|repo| repo.name == "alpha" || repo.name == "beta")
        .collect();
    ensure!(
        listed.len() == 2,
        "both auto-detected repos must be listed: {:?}",
        report.repos
    );
    for repo in listed {
        ensure!(
            repo.auto_detected && !repo.pinned,
            "an auto-detected repo must be honest about its provenance: {repo:?}"
        );
    }
    ensure!(
        report.issues.is_empty(),
        "valid fixtures must not produce issues: {:?}",
        report.issues
    );

    // The plain `discover` path (no auto candidates) stays empty — the old
    // signature and semantics are unchanged for existing callers.
    let plain_report = discover(&empty, &[]);
    ensure!(
        plain_report.repos.is_empty(),
        "discover without candidates must not invent repos: {:?}",
        plain_report.repos
    );
    Ok(())
}

/// The parser behind the shell-history source covers the three shells the
/// integration writes (`zsh` extended format, bash plain lines, fish `- cmd:`
/// lines), ignores non-`cd` commands and the direction-less forms, keeps a
/// quoted absolute target with its spaces, and drops relative targets (which
/// cannot be resolved without the long-gone cwd).
#[test]
fn shell_history_parsing_covers_zsh_bash_and_fish() {
    let raw = ": 1700000000:0;cd ~/code/alpha\n\
               cd /opt/work/beta\n\
               - cmd: cd ~/gamma\n\
               git status\n\
               cd -\n\
               cd\n\
               cd '/opt/quoted dir'\n\
               cd relative/dir\n\
               echo not-a-cd\n";
    let targets = history_targets_from(raw);
    ensure_contains(
        &targets,
        &[
            "~/code/alpha",
            "/opt/work/beta",
            "~/gamma",
            "/opt/quoted dir",
        ],
    );
    ensure_absent(
        &targets,
        &["-", "git status", "echo not-a-cd", "relative/dir"],
    );
}

/// INV-13: the history read is bounded — a hostile or overgrown history
/// contributes at most its most recent tail, and invalid UTF-8 never panics.
#[test]
fn shell_history_reads_are_bounded_and_total() -> Result<()> {
    let home = TempDir::new()?;
    let history = home.path().join(".zsh_history");
    // A padding blob of non-cd lines pushes the interesting entry towards
    // the tail beyond the byte budget.
    let pad = "echo padding\n".repeat(80_000);
    fs::write(&history, format!("{pad}: 1700000000:0;cd ~/deep/repo\n"))?;
    let targets = history_targets_from(&fs::read_to_string(&history)?);
    ensure!(
        targets.contains(&"~/deep/repo".to_string()),
        "the most recent tail must survive the bound: {} entries",
        targets.len()
    );

    // Invalid UTF-8 in the middle of the file is tolerated (lossy read).
    let hostile = home.path().join(".bash_history");
    let mut bytes = b"cd ~/fine/one\n".to_vec();
    bytes.extend_from_slice(&[0xFF, 0xFE, 0x0A]);
    bytes.extend_from_slice(b"cd ~/fine/two\n");
    fs::write(&hostile, bytes)?;
    let raw = String::from_utf8_lossy(&fs::read(&hostile)?).into_owned();
    let targets = history_targets_from(&raw);
    ensure_contains(&targets, &["~/fine/one", "~/fine/two"]);
    Ok(())
}

/// The candidate list is capped (INV-13): an overgrown history can never
/// push more than [`MAX_CANDIDATES`] candidates into one discovery pass.
#[test]
fn auto_candidates_respect_the_cap() -> Result<()> {
    let home = TempDir::new()?;
    let targets: Vec<String> = (0..MAX_CANDIDATES * 2)
        .map(|index| format!("~/bulk/repo-{index}"))
        .collect();
    let mut raw = String::new();
    for target in &targets {
        raw.push_str("cd ");
        raw.push_str(target);
        raw.push('\n');
    }
    fs::write(home.path().join(".zsh_history"), raw)?;
    let inputs = AutoDetectInputs::new(home.path());
    let candidates = candidate_paths(&inputs);
    ensure!(
        candidates.len() <= MAX_CANDIDATES,
        "the candidate cap must hold: {} candidates",
        candidates.len()
    );
    Ok(())
}

/// Disabling a source in the config-shaped inputs removes its candidates —
/// the per-source opt-out documented in PRIVACY.md is enforced by the
/// mechanism, not just the UI.
#[test]
fn disabled_sources_produce_no_candidates() -> Result<()> {
    let home = TempDir::new()?;
    let repo = home.path().join("w").join("alpha");
    init_temp_git_repo(&repo)?;
    write_zsh_history(home.path(), &["~/w/alpha"])?;
    write_jetbrains_recents(home.path(), &repo)?;

    let mut inputs = AutoDetectInputs::new(home.path());
    inputs.shell_history = false;
    ensure!(
        candidate_paths(&inputs)
            .iter()
            .all(|path| path.file_name().is_some_and(|name| name == "alpha")),
        "history-off must leave only the editor candidates"
    );
    inputs.editors = false;
    ensure!(
        candidate_paths(&inputs).is_empty(),
        "both sources off must yield no candidates"
    );
    Ok(())
}

/// Dedup semantics: a repo inside a configured root keeps the root walk's
/// entry (root wins over auto); a pinned repo keeps its pin; and a bare
/// repository reached only through the history is skipped exactly like a
/// bare repo inside a root (M66 T3).
#[test]
fn auto_stage_dedupes_against_roots_pins_and_bare_repos() -> Result<()> {
    let root = TempDir::new()?;
    let home = TempDir::new()?;

    let in_root = root.path().join("shared");
    init_temp_git_repo(&in_root)?;
    let pinned = root.path().join("pinned");
    init_temp_git_repo(&pinned)?;
    let bare = home.path().join("bare-repo");
    fs::create_dir_all(&bare)?;
    run_git(&bare, &["init", "--bare"])?;
    let only_auto = home.path().join("only-auto");
    init_temp_git_repo(&only_auto)?;

    write_zsh_history(
        home.path(),
        &[
            &in_root.to_string_lossy(),
            &pinned.to_string_lossy(),
            &bare.to_string_lossy(),
            &only_auto.to_string_lossy(),
        ],
    )?;

    let roots = [RepoRoot::new(root.path())];
    let report = discover_from(
        &roots,
        std::slice::from_ref(&pinned),
        &candidate_paths(&AutoDetectInputs::new(home.path())),
    );

    let shared: Vec<&DiscoveredRepo> = report
        .repos
        .iter()
        .filter(|repo| repo.name == "shared")
        .collect();
    ensure!(
        shared.len() == 1,
        "the root walk and the history must agree on one entry: {:?}",
        report.repos
    );
    ensure!(
        !shared[0].auto_detected,
        "the root walk wins the provenance for a root repo"
    );

    let pinned_entries: Vec<&DiscoveredRepo> = report
        .repos
        .iter()
        .filter(|repo| repo.name == "pinned")
        .collect();
    ensure!(
        pinned_entries.len() == 1 && pinned_entries[0].pinned,
        "the pin wins and the auto stage adds nothing: {pinned_entries:?}"
    );

    let auto_only: Vec<&DiscoveredRepo> = report
        .repos
        .iter()
        .filter(|repo| repo.name == "only-auto")
        .collect();
    ensure!(
        auto_only.len() == 1 && auto_only[0].auto_detected,
        "the history-only repo is auto-detected: {auto_only:?}"
    );
    ensure!(
        !report.repos.iter().any(|repo| repo.name == "bare-repo"),
        "a bare auto candidate must be skipped: {:?}",
        report.repos
    );
    ensure!(
        report.bare_skipped >= 1,
        "the bare auto candidate must be counted, not silently dropped"
    );
    Ok(())
}

/// The persisted catalogue keeps its compatibility: the `auto_detected`
/// flag round-trips, and a catalogue JSON written before this milestone
/// (no flag) rehydrates as `false` (the additive serde convention M87
/// established for `child_of`).
#[test]
fn auto_detected_is_additive_in_persisted_catalogues() -> anyhow::Result<()> {
    let repo = DiscoveredRepo {
        name: "alpha".to_string(),
        path: PathBuf::from("/tmp/alpha"),
        pinned: false,
        child_of: None,
        submodule: false,
        auto_detected: true,
    };
    let text = serde_json::to_string(&repo)?;
    ensure!(
        text.contains("auto_detected"),
        "the flag must serialize: {text}"
    );
    let parsed: DiscoveredRepo = serde_json::from_str(&text)?;
    ensure!(parsed.auto_detected, "the flag must round-trip");

    let legacy = r#"{"name":"legacy","path":"/tmp/legacy","pinned":false}"#;
    let parsed: DiscoveredRepo = serde_json::from_str(legacy)?;
    ensure!(
        !parsed.auto_detected,
        "a pre-M66-auto catalogue entry must rehydrate as non-auto"
    );
    Ok(())
}

fn ensure_contains(haystack: &[String], needles: &[&str]) {
    for needle in needles {
        assert!(
            haystack.contains(&(*needle).to_string()),
            "{needle:?} must be present in {haystack:?}"
        );
    }
}

fn ensure_absent(haystack: &[String], needles: &[&str]) {
    for needle in needles {
        assert!(
            !haystack.contains(&(*needle).to_string()),
            "{needle:?} must be absent from {haystack:?}"
        );
    }
}
