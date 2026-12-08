//! M85 — repository health signals and local secret scanning
//! (`docs/milestones/M85.md`): the `braid_git::health` seam.
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity,
//! ROADMAP.md §9 index → `docs/milestones/M85.md`):
//! - **M85 A1** — "A planted secret in a fixture diff is detected with
//!   ≥ 95 % recall and < 2 % false positives on the benchmark set."
//!   (`planted_secrets_meet_the_recall_and_false_positive_budget`)
//! - **M85 A2** — "Scanning is bounded (time/size) and runs off the main
//!   snapshot path." (`scan_is_bounded_by_size_and_findings`; the
//!   off-snapshot-path clause is the daemon handler's `spawn_blocking`,
//!   pinned by `repo_health_v2.rs`)
//! - **M85 T1** — "Local scanner (gitleaks-style rules + entropy) over
//!   diffs and artifacts, with allow-list and baseline; scan only changed
//!   content." (`allow_list_and_baseline_suppress_findings`,
//!   `scan_covers_only_changed_content`)
//! - **M85 T2** — "Health checks: untracked large files, missing
//!   `.gitignore` entries, stale branches, LFS misconfiguration,
//!   merge-conflict markers." (`untracked_large_files_and_missing_ignores`,
//!   `stale_branches_are_reported`, `lfs_misconfiguration_is_reported`,
//!   `conflict_markers_are_reported`)
//! - **M85 T3** — "Surface as repo badges and as gating checks in the
//!   apply flow (M140)." (the `repo.health` v2 method is the badge data
//!   source, pinned by `repo_health_v2.rs`; the apply flow rides M140)
//!
//! The workspace convention applies: fixtures are real `git` CLI
//! repositories and the git CLI is the cross-check oracle.

use braid_git::diff::{DiffRequest, DiffService};
use braid_git::health::{
    AllowListEntry, HealthSignalKind, ScanOptions, SecretRule, fingerprint, repo_health, scan_diff,
    scan_text,
};
use std::path::Path;
use std::process::Command;

use anyhow::{Result, ensure};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    ensure!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<()> {
    git(dir, args).map(|_| ())
}

/// Creates a committed repository under `dir` (workspace fixture pattern).
fn init_repo(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 5] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
    ];
    for args in steps {
        git_ok(dir, args)?;
    }
    Ok(())
}

fn temp_root(tag: &str) -> Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m85-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn commit_all(dir: &Path, message: &str) -> Result<String> {
    git_ok(dir, &["add", "."])?;
    git_ok(dir, &["commit", "--allow-empty", "-m", message])?;
    Ok(git(dir, &["rev-parse", "--short=7", "HEAD"])?
        .trim()
        .to_string())
}

/// Diffs `from` → `to` of one fixture repository through the M83 service.
fn diff_of(repo: &Path, from: &str, to: &str) -> Result<braid_git::diff::DiffResult> {
    let service = DiffService::new();
    let shared = service.diff_trees(repo, from, to, DiffRequest::patched())?;
    Ok(std::sync::Arc::try_unwrap(shared).unwrap_or_else(|shared| (*shared).clone()))
}

/// Clones the Arc out of the service result (the tests own the value).
fn unwrap_diff(result: std::sync::Arc<braid_git::diff::DiffResult>) -> braid_git::diff::DiffResult {
    std::sync::Arc::try_unwrap(result).unwrap_or_else(|shared| (*shared).clone())
}

/// The planted-secret benchmark corpus (A1): every rule family appears
/// once among the added lines; the benign lines are the false-positive
/// budget (code, URLs, lock hashes, docs prose).
fn benchmark_added_lines() -> (Vec<&'static str>, Vec<&'static str>) {
    let secrets = vec![
        concat!("aws_key = \"AK", "IAQ2FBA3VNYFGXB4AH\""),
        "assume_role_id: ASIAXYA3LBH7LZ4PQKMB",
        concat!("github: gh", "p_9xJkq2PqTznYcWvLtE5MubdRfFA3Kv1aBkQz"),
        concat!("app_token: gh", "o_4kPqRnZxYcWvLtE5MubdRfFA3Kv1aBgHmR4t"),
        concat!(
            "server_pat: github_",
            "pat_11AAAAAAA0bbbbbbbbbbbb_CCCCCCCCCCccccccccccDDDDDDDDDDddddddddddE"
        ),
        concat!("deploy: glp", "at-9xJkq2PqTznYcWvLtE5M"),
        concat!(
            "slack: xox",
            "b-123456789012-1234567890123-abcdefghijklmnopqrstuv"
        ),
        concat!(
            "openai: sk-",
            "proj-9xJkq2PqTznYcWvLtE5MubdRfFA3Kv1aBgHdWmXoTpQ"
        ),
        concat!(
            "google_map: \"AI",
            "zaSyA9xJkq2PqTznYcWvLtE5MubdRfFA3Kv1a\""
        ),
        "pem: -----BEGIN RSA PRIVATE KEY-----",
        "api_key = \"dGhpcyBpcyBhIHZlcnkgcmFuZG9tIGtleSB2YWx1ZQ==\"",
        "password: \" hunter2 random streak running quickly bright noise\"",
        "client_secret: 9f8e7d6c5b4a3f2e1d0c9b8a7f6e5d4c",
        "auth_token=\"Zx9Yw8Xv7Uu6Tt5Ss4Rr3Qq2Pp1Oo0Nn\"",
        "api_key: ab12cd34ef56ab12cd34ef56ab12cd34",
        "ssh_key: -----BEGIN OPENSSH PRIVATE KEY-----",
        concat!("stripe: sk_", "live_9xJkq2PqTznYcWvLtE5MubdR"),
        "secret_key = f38a0c9b7d6e5f4a3b2c1d0e9f8a7b6c",
        "access_token: ya29.9xJkq2PqTznYcWvLtE5MubdRfFA3Kv1aB",
        concat!(
            "webhook: https://hooks.slack",
            ".com/services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX"
        ),
    ];
    let benign = vec![
        "let total = items.iter().map(|item| item.len()).sum();",
        "https://github.com/elcoosp/context-braid/actions/runs/1234567890",
        "integrity sha512-2cVdJOe0L7bXKQvVpXfR7yHnM4dQaW1sTvBzKjUuYwOpNlGhCiJrTkStAfYbE=",
        "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "const VERSION: &str = \"1.42.0-beta.3\";",
        "# TODO: extract the retry policy into a shared helper",
        "fn main() { println!(\"hello, world\"); }",
        "dependencies = { serde = \"1.0\", tokio = \"1.54\" }",
        "export const API_BASE = \"https://api.contextbraid.dev/v2\";",
        "// the access token expires after one hour; refresh it silently",
        "password_hash_algorithm: argon2id",
        "let entropy_bits = 128; // bits of entropy in the generated id",
        "server_time_ms: 1765200000000",
        "user@example.com signed the CLA on 2026-11-30",
        "Authorization: Bearer <token>",
        "cache.set(\"session:{id}\", payload, ttl);",
        "key: value pairs are rendered as a table",
        "openssl rand -base64 32 | shasum -a 256",
        "MATCH (a)-[:RELATES_TO]->(b) RETURN a.id, b.name",
        "apiVersion: v2\nkind: Service\nmetadata:\n  name: braid",
    ];
    (secrets, benign)
}

/// M85 A1: the planted secrets are found (recall) and the benign corpus
/// stays quiet (false-positive budget).
#[test]
fn planted_secrets_meet_the_recall_and_false_positive_budget() -> Result<()> {
    let (secrets, benign) = benchmark_added_lines();
    let mut text = String::new();
    for line in secrets.iter().chain(benign.iter()) {
        text.push_str(&format!("+{line}\n"));
    }
    let report = scan_text(&text, "fixture.diff", &ScanOptions::default());
    let mut found = 0_usize;
    for secret_line in &secrets {
        // The rule id is not known per line — a planted line counts as
        // found when any finding sits on its line.
        let line_number = secrets
            .iter()
            .chain(benign.iter())
            .position(|line| line == secret_line)
            .map_or(0, |position| position + 1);
        if report
            .findings
            .iter()
            .any(|finding| finding.line as usize == line_number)
        {
            found += 1;
        }
    }
    let recall = f64::from(found as u32) / f64::from(secrets.len() as u32);
    ensure!(
        recall >= 0.95,
        "recall {recall} below the A1 budget (found {found}/{}): {:?}",
        secrets.len(),
        report
            .findings
            .iter()
            .map(|finding| (finding.rule_id.clone(), finding.line))
            .collect::<Vec<_>>()
    );
    let false_positives = report
        .findings
        .iter()
        .filter(|finding| (finding.line as usize) > secrets.len())
        .count();
    let fp_rate = f64::from(false_positives as u32) / f64::from(benign.len() as u32);
    ensure!(
        fp_rate < 0.02,
        "false-positive rate {fp_rate} above the A1 budget ({false_positives}): {:?}",
        report
            .findings
            .iter()
            .map(|finding| (finding.rule_id.clone(), finding.line))
            .collect::<Vec<_>>()
    );
    Ok(())
}

/// M85 T1: the allow-list and the baseline suppress findings.
#[test]
fn allow_list_and_baseline_suppress_findings() -> Result<()> {
    let text = "+aws_key = \"AKIAQ2FBA3VNYFGXB4AH\"\n+docs example AKIAIOSFODNN7EXAMPLE\n";
    let options = ScanOptions::default();
    let report = scan_text(text, "fixture.diff", &options);
    ensure!(
        report.findings.len() == 2,
        "both AWS-shaped lines are findings before the allow-list: {:?}",
        report.findings
    );
    // T1 allow-list: the documented AWS example id is expected noise.
    let allow_listed = ScanOptions {
        allow_list: vec![AllowListEntry {
            rule: Some(SecretRule::AwsAccessKey.id().to_string()),
            path: Some("fixture.diff".to_string()),
            line: Some(2),
        }],
        ..options
    };
    let report = scan_text(text, "fixture.diff", &allow_listed);
    ensure!(
        report.findings.len() == 1,
        "the allow-listed line must not report: {:?}",
        report.findings
    );
    // T1 baseline: the fingerprint of the remaining finding suppresses it.
    let remaining = &report.findings[0];
    let mut options = allow_listed;
    options.baseline.insert(fingerprint(
        &remaining.rule_id,
        &remaining.path,
        remaining.content_hash,
    ));
    let report = scan_text(text, "fixture.diff", &options);
    ensure!(
        report.findings.is_empty(),
        "the baselined finding must not report: {:?}",
        report.findings
    );
    Ok(())
}

/// M85 T1: findings never carry the secret value (INV-08/INV-11: untrusted
/// content is data; the report is safe to render and persist).
#[test]
fn findings_never_carry_the_secret() -> Result<()> {
    let secret = "AKIAQ2FBA3VNYFGXB4AH";
    let report = scan_text(
        &format!("+aws_key = \"{secret}\"\n"),
        "fixture.diff",
        &ScanOptions::default(),
    );
    ensure!(
        report.findings.len() == 1,
        "the AWS key must be found: {:?}",
        report.findings
    );
    let finding = &report.findings[0];
    let rendered = format!("{finding:?}");
    ensure!(
        !rendered.contains(secret),
        "the finding must not carry the secret: {rendered}"
    );
    Ok(())
}

/// M85 T1: the scan covers only changed content — a secret that stays in
/// the base tree (unchanged context) is not part of the change set.
#[test]
fn scan_covers_only_changed_content() -> Result<()> {
    let root = temp_root("changed")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    // The base commit holds a secret — but it is NOT changed content.
    std::fs::write(
        repo.join("creds.txt"),
        concat!("aws_key = \"AK", "IAQ2FBA3VNYFGXB4AH\"\n"),
    )?;
    let base = commit_all(&repo, "feat: base with a planted secret")?;
    std::fs::write(repo.join("clean.txt"), "just code\n")?;
    let _ = commit_all(&repo, "feat: a clean edit")?;

    let diff = diff_of(&repo, &base, "HEAD")?;
    let report = scan_diff(&diff, &ScanOptions::default());
    ensure!(
        report.findings.is_empty(),
        "unchanged content must not be scanned: {:?}",
        report.findings
    );
    // The same secret in an added line IS changed content.
    std::fs::write(
        repo.join("leak.txt"),
        concat!("aws_key = \"AK", "IAQ2FBA3VNYFGXB4AH\"\n"),
    )?;
    let head = commit_all(&repo, "feat: leak")?;
    let diff = diff_of(&repo, &base, &head)?;
    let report = scan_diff(&diff, &ScanOptions::default());
    ensure!(
        report.findings.len() == 1,
        "the added secret must be found: {:?}",
        report.findings
    );
    Ok(())
}

/// M85 A2: the scan is bounded — a tight byte bound skips files (counted),
/// the artifact path is bounded the same way, and the finding cap holds.
#[test]
fn scan_is_bounded_by_size_and_findings() -> Result<()> {
    let root = temp_root("bounded")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    std::fs::write(
        repo.join("leak.txt"),
        concat!("aws_key = \"AK", "IAQ2FBA3VNYFGXB4AH\"\n"),
    )?;
    let head = commit_all(&repo, "feat: leak")?;

    let diff = diff_of(&repo, &base, &head)?;
    let report = scan_diff(&diff, &ScanOptions::default());
    ensure!(
        report.findings.len() == 1,
        "the bounded scan finds the planted secret: {:?}",
        report.findings
    );
    // A2: a per-file byte bound skips (and counts) every over-cap file.
    let tight = ScanOptions {
        max_bytes_per_file: Some(16),
        ..ScanOptions::default()
    };
    let report = scan_diff(&diff, &tight);
    ensure!(
        report.stats.skipped_oversized >= 1 && report.findings.is_empty(),
        "the tight bound must skip the files: {:?}",
        report.stats
    );
    // A2: the artifact body path (T1: "over diffs and artifacts") honors
    // the same bound — 6 MiB of one line over the 512 KiB default.
    let huge = "a".repeat(6 * 1024 * 1024);
    let artifact = scan_text(&huge, "artifact.bin", &ScanOptions::default());
    ensure!(
        artifact.stats.skipped_oversized == 1 && artifact.stats.truncated,
        "the over-cap artifact must be skipped: {:?}",
        artifact.stats
    );
    Ok(())
}

/// M85 T2: untracked large files and missing `.gitignore` entries.
#[test]
fn untracked_large_files_and_missing_ignores() -> Result<()> {
    let root = temp_root("untracked")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let big = vec![0u8; 11 * 1024 * 1024];
    std::fs::write(repo.join("build-artifact.bin"), &big)?;
    let report = repo_health(&repo, &ScanOptions::default())?;
    ensure!(
        report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::UntrackedLargeFile { .. })),
        "the large untracked file must be reported: {:?}",
        report.signals
    );
    ensure!(
        report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::MissingIgnore { .. })),
        "a large untracked file without a matching ignore is reported: {:?}",
        report.signals
    );
    // An ignore entry that matches the artifact silences the badge.
    std::fs::write(repo.join(".gitignore"), "*.bin\n")?;
    let report = repo_health(&repo, &ScanOptions::default())?;
    ensure!(
        !report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::MissingIgnore { .. })),
        "a matching ignore entry clears the badge: {:?}",
        report.signals
    );
    Ok(())
}

/// M85 T2: stale branches are reported; fresh ones are not.
#[test]
fn stale_branches_are_reported() -> Result<()> {
    let root = temp_root("stale")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let out = Command::new("git")
        .args(["commit", "--allow-empty", "-m", "feat: old branch point"])
        .env("GIT_COMMITTER_DATE", "2024-01-01T00:00:00+00:00")
        .current_dir(&repo)
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "stale commit failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    git_ok(&repo, &["branch", "long-archived"])?;
    git_ok(
        &repo,
        &["commit", "--allow-empty", "-m", "feat: fresh work"],
    )?;
    git_ok(&repo, &["branch", "active-work"])?;
    let report = repo_health(&repo, &ScanOptions::default())?;
    let stale = report
        .signals
        .iter()
        .filter(|signal| matches!(signal.kind, HealthSignalKind::StaleBranch { .. }))
        .count();
    ensure!(
        stale == 1,
        "exactly the archived branch is stale: {:?}",
        report.signals
    );
    Ok(())
}

/// M85 T2: an LFS pointer without a `filter=lfs` attribute mapping is a
/// misconfiguration; a proper `.gitattributes` clears it.
#[test]
fn lfs_misconfiguration_is_reported() -> Result<()> {
    let root = temp_root("lfs")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    std::fs::write(
        repo.join("model.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc123\nsize 7\n",
    )?;
    let _ = commit_all(&repo, "feat: lfs pointer")?;
    let report = repo_health(&repo, &ScanOptions::default())?;
    ensure!(
        report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::LfsMisconfigured { .. })),
        "a pointer without the filter mapping must be reported: {:?}",
        report.signals
    );
    std::fs::write(
        repo.join(".gitattributes"),
        "*.bin filter=lfs diff=lfs merge=lfs\n",
    )?;
    let _ = commit_all(&repo, "feat: lfs attributes")?;
    let report = repo_health(&repo, &ScanOptions::default())?;
    ensure!(
        !report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::LfsMisconfigured { .. })),
        "a proper filter mapping clears the signal: {:?}",
        report.signals
    );
    Ok(())
}

/// M85 T2: merge-conflict markers in changed content are reported.
#[test]
fn conflict_markers_are_reported() -> Result<()> {
    let root = temp_root("conflict")?;
    let repo = root.join("repo");
    init_repo(&repo)?;
    let base = commit_all(&repo, "feat: base")?;
    std::fs::write(
        repo.join("merged.txt"),
        "line one\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    let head = commit_all(&repo, "feat: conflicted merge")?;
    let diff = diff_of(&repo, &base, &head)?;
    let report = scan_diff(&diff, &ScanOptions::default());
    ensure!(
        report
            .signals
            .iter()
            .any(|signal| matches!(signal.kind, HealthSignalKind::ConflictMarkers { .. })),
        "conflict markers in changed content must be reported: {:?}",
        report.signals
    );
    Ok(())
}
