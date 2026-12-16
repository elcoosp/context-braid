//! The docs-accuracy gate (M30 A2/A3 — `docs/milestones/M30.md`):
//!
//! - A2 — "Every invariant in AGENTS.md maps to a named test or benchmark."
//! - A3 — "Docs contradict code in zero places (checked by a docs lint that
//!   greps key constants)."
//!
//! Runs as `cargo run -p xtask -- docs-lint` and as a CI step alongside
//! `error-lint`, `codegen --check`, `registry --check` and
//! `divergent-defaults`. The gate is always a check (no write side);
//! `--check` is accepted as a no-op alias so the CI step mirrors the
//! `codegen --check` spelling.
//!
//! # Why a dedicated gate
//!
//! `AGENTS.md`/`README.md` cite concrete constants (the workspace version,
//! the locale count) and ROADMAP §12 lists sixteen invariants (INV-01…INV-16)
//! whose "Enforced by" column names milestones, not tests. None of this is
//! type-checked against the code that defines it: a stale `v0.1.0` in the
//! README, an invariant with no owning test, or the escaped `$HOME` deploy
//! snippet (M30 "Why this matters") all ship silently. This module is the
//! explicit constant + invariant + deploy-snippet registry the roadmap
//! demanded (M30 T1), enforced in CI as a drift gate.
//!
//! The seam is the [`LintRule`] trait: a future constant, invariant or
//! externalized snippet lands as a new impl rather than a scattered edit,
//! matching the M0 gate convention (`error_lint`, `divergent_defaults`).

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// One docs-accuracy finding: a doc/code contradiction, a missing
/// invariant→test mapping, or an un-externalized deploy snippet.
///
/// Surfaced one per line by [`run_docs_lint`] so a CI failure points the
/// reviewer straight at the drifted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Stable rule id (the [`LintRule::id`]).
    pub rule: &'static str,
    /// Repo-relative file path the finding is about.
    pub file: String,
    /// 1-based line number, or `1` for presence/absence checks.
    pub line: usize,
    /// What the rule expects and which milestone row it pins.
    pub reason: String,
}

/// The shared context every [`LintRule`] reads: the workspace root. Rules
/// re-read the same docs the reviewer reads (never build artifacts), so the
/// gate and a human diff see the same bytes.
#[derive(Debug, Clone, Copy)]
pub struct LintCtx<'a> {
    /// Workspace root (`CARGO_MANIFEST_DIR` parent — shared with `main.rs`).
    pub root: &'a Path,
}

impl LintCtx<'_> {
    /// Reads a repo-relative text file, or `None` when it is absent (a rule
    /// decides whether absence is itself a finding).
    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }
}

/// One docs-accuracy rule (the M30 T1 seam).
///
/// Each rule is a pure function over [`LintCtx`] returning its findings; the
/// [`DocsLintRunner`] wires the ordered set the gate enforces. The trait
/// exists so a new constant, invariant or externalized snippet is one impl,
/// not a scattered edit — the same shape `error_lint` and
/// `divergent_defaults` established for the M0/M108 gates.
pub trait LintRule {
    /// Stable rule id surfaced in [`Finding::rule`].
    fn id(&self) -> &'static str;
    /// The findings this rule reports over `ctx`.
    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding>;
}

/// A3: key constants cited in docs match the code source of truth.
///
/// Today two constants are grepped: the workspace version
/// (`[workspace.package].version` in `Cargo.toml`, cited as `vX.Y.Z` in
/// `README.md`) and the locale count (`packages/raycast/src/locales/*` dirs,
/// cited as "`N Locales`" in `AGENTS.md` §5). Both are read live from code so
/// the gate drifts with the code, exactly like `divergent_defaults` reads
/// `ConfigV2::default()`.
pub struct ConstantLintRule;

impl LintRule for ConstantLintRule {
    fn id(&self) -> &'static str {
        "constant"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        if let Some(cargo) = ctx.read("Cargo.toml")
            && let Some(version) = extract_workspace_version(&cargo)
        {
            let readme = ctx.read("README.md").unwrap_or_default();
            if !doc_mentions_version(&readme, &version) {
                findings.push(Finding {
                    rule: self.id(),
                    file: "README.md".to_string(),
                    line: 1,
                    reason: format!(
                        "workspace version `{version}` (Cargo.toml) is not mentioned in README.md — cite `v{version}` (M30 A3)"
                    ),
                });
            }
        }
        let locale_count = count_locale_dirs(ctx.root);
        let agents = ctx.read("AGENTS.md").unwrap_or_default();
        let expected = format!("{locale_count} Locales");
        if !agents.contains(&expected) {
            findings.push(Finding {
                rule: self.id(),
                file: "AGENTS.md".to_string(),
                line: 1,
                reason: format!(
                    "AGENTS.md §5 should state `{expected}` ({locale_count} locale dirs found under packages/raycast/src/locales — M30 A3)"
                ),
            });
        }
        findings
    }
}

/// A3 (the documented M30 drift): `AGENTS.md`'s macOS deploy snippet was
/// corrupted by escaping (`$HOME` written as a literal, so copy-paste set
/// `PLIST` to the string `$HOME/…` instead of the home dir). M30 T2 moves it
/// to `scripts/deploy-local.sh`. The rule flags any inline `launchctl
/// bootout` block left in `AGENTS.md` and a missing `scripts/deploy-local.sh`.
pub struct DeploySnippetRule;

impl LintRule for DeploySnippetRule {
    fn id(&self) -> &'static str {
        "deploy-snippet"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        let agents = ctx.read("AGENTS.md").unwrap_or_default();
        if let Some((index, _)) = agents
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("launchctl bootout"))
        {
            findings.push(Finding {
                rule: self.id(),
                file: "AGENTS.md".to_string(),
                line: index + 1,
                reason: "inline `launchctl bootout` deploy snippet must live in `scripts/deploy-local.sh` — the escaped `$HOME` corrupts copy-paste (M30 T2)".to_string(),
            });
        }
        if !ctx.root.join("scripts/deploy-local.sh").is_file() {
            findings.push(Finding {
                rule: self.id(),
                file: "scripts/deploy-local.sh".to_string(),
                line: 1,
                reason: "deploy script missing — M30 T2 replaces the inline AGENTS.md snippet with this file".to_string(),
            });
        }
        findings
    }
}

/// A2: every invariant (ROADMAP §12, INV-01…INV-16) maps to a named test or
/// benchmark that enforces it. The registry below is the explicit
/// `inv-XX → test path` table M30 demands; a row whose path does not exist is
/// a finding — the mapping is enforced, not aspirational.
pub struct InvariantLintRule;

/// The M30 A2 registry: every invariant maps to a named test or benchmark
/// that lives in the tree. Curated against ROADMAP §12's "Enforced by"
/// milestones so each row points at the test that actually pins the
/// invariant (not just the milestone that introduced it).
const INVARIANT_TESTS: &[(&str, &str)] = &[
    (
        "INV-01",
        "crates/braid-platform/tests/fake_platform_scriptable.rs",
    ),
    ("INV-02", "crates/braid-git/tests/graphics.rs"),
    ("INV-03", "crates/braid-daemon/tests/download_manager.rs"),
    (
        "INV-04",
        "crates/braid-daemon/tests/dashboard_subscription.rs",
    ),
    (
        "INV-05",
        "crates/braid-platform/tests/golden_notifications.rs",
    ),
    (
        "INV-06",
        "crates/braid-daemon/tests/drop_inbox_properties.rs",
    ),
    (
        "INV-07",
        "crates/braid-platform/tests/golden_notifications.rs",
    ),
    ("INV-08", "crates/braid-daemon/tests/logging_redaction.rs"),
    (
        "INV-09",
        "crates/braid-platform/tests/permission_discovery.rs",
    ),
    ("INV-10", "crates/braid-daemon/tests/transport_security.rs"),
    ("INV-11", "crates/braid-store/tests/inspection.rs"),
    ("INV-12", "crates/braid-git/tests/safe_ops.rs"),
    ("INV-13", "crates/braid-store/tests/store_behavior.rs"),
    ("INV-14", "crates/braid-daemon/tests/pr_notification.rs"),
    ("INV-15", "crates/braid-model/tests/adapter_health.rs"),
    ("INV-16", "crates/braid-daemon/benches/state_churn_bench.rs"),
];

impl LintRule for InvariantLintRule {
    fn id(&self) -> &'static str {
        "invariant"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        missing_invariant_paths(ctx.root, INVARIANT_TESTS, self.id())
    }
}

/// Returns one finding per registry row whose `test_path` does not exist in
/// `root`. Extracted from [`InvariantLintRule::check`] so the rule is
/// table-driven and a fixture can exercise it without the real tree.
fn missing_invariant_paths(root: &Path, rows: &[(&str, &str)], rule: &'static str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (inv, test_path) in rows {
        if !root.join(test_path).is_file() {
            findings.push(Finding {
                rule,
                file: (*test_path).to_string(),
                line: 1,
                reason: format!(
                    "{inv} maps to `{test_path}` which does not exist (M30 A2 — every invariant maps to a named test or benchmark)"
                ),
            });
        }
    }
    findings
}

/// The runner wiring the M30 rule set in a stable order (constants → deploy
/// snippet → invariants) so CI output is diff-stable.
pub struct DocsLintRunner {
    rules: Vec<Box<dyn LintRule>>,
}

impl DocsLintRunner {
    /// The default rule set the `docs-lint` CI step enforces.
    #[must_use]
    pub fn new() -> Self {
        Self {
            rules: vec![
                Box::new(ConstantLintRule),
                Box::new(DeploySnippetRule),
                Box::new(InvariantLintRule),
            ],
        }
    }

    /// Runs every rule over `ctx`, returning the merged findings sorted by
    /// `(file, line)` for diff-stable CI output.
    #[must_use]
    pub fn run(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut all = Vec::new();
        for rule in &self.rules {
            all.extend(rule.check(ctx));
        }
        all.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
        all
    }
}

impl Default for DocsLintRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// The M30 A2/A3 gate over the real tree.
///
/// `--check` is a no-op alias so the CI step mirrors the `codegen --check`
/// spelling (the gate is always a check).
///
/// # Errors
///
/// Returns an error listing every finding when the tree is not clean.
pub fn run_docs_lint(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--check") {
        // no-op alias; the gate is always a check.
    }
    let root = repo_root();
    let ctx = LintCtx { root: &root };
    let findings = DocsLintRunner::new().run(&ctx);
    if findings.is_empty() {
        println!(
            "docs-lint ok: constants match code, every invariant maps to a named test, deploy snippet externalized"
        );
        return Ok(());
    }
    eprintln!("docs-lint: {} finding(s) (M30 A2/A3):", findings.len());
    for finding in &findings {
        eprintln!(
            "  {}:{}: [{}] {}",
            finding.file, finding.line, finding.rule, finding.reason
        );
    }
    bail!("docs-accuracy violations found");
}

/// Workspace root, resolved relative to this crate's manifest directory
/// (shared shape with `main.rs` and `error_lint`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Extracts `[workspace.package].version` from `Cargo.toml` text. Reads only
/// the `version = "…"` line inside the `[workspace.package]` table so a stray
/// `version` key elsewhere (a dependency) cannot fool it.
/// Extracts `[workspace.package].version` from `Cargo.toml` text. Reads only
/// the `version = "…"` line inside the `[workspace.package]` table so a stray
/// `version` key elsewhere (a dependency) cannot fool it. Shared with
/// `version_check` (M31) so the release-parity gate and the docs-accuracy gate
/// agree on the canonical version.
#[must_use]
pub fn extract_workspace_version(cargo_toml: &str) -> Option<String> {
    let mut in_table = false;
    for raw in cargo_toml.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_table = line == "[workspace.package]";
            continue;
        }
        if in_table && let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(value) = rest.strip_prefix('=')
                && let Some(quoted) = value.trim().strip_prefix('"')
                && let Some(end) = quoted.find('"')
            {
                return Some(quoted[..end].to_string());
            }
        }
    }
    None
}

/// Counts the locale directories under `packages/raycast/src/locales/`.
fn count_locale_dirs(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root.join("packages/raycast/src/locales")) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .count()
}

/// `true` when `docs` cite the workspace `version` (as `vX.Y.Z` or `X.Y.Z`).
fn doc_mentions_version(docs: &str, version: &str) -> bool {
    docs.contains(&format!("v{version}")) || docs.contains(version)
}

#[cfg(test)]
mod tests {
    use super::{
        DeploySnippetRule, DocsLintRunner, LintCtx, LintRule, count_locale_dirs,
        doc_mentions_version, extract_workspace_version, missing_invariant_paths,
    };
    use std::path::PathBuf;

    /// M30 A3 — "Docs contradict code in zero places (checked by a docs lint
    /// that greps key constants)."
    ///
    /// Pinned first because it is the acceptance row that makes the gate a
    /// gate: a stale `v0.1.0` README contradicting `Cargo.toml`'s `0.2.0` is
    /// exactly the drift the docs lint must catch.
    #[test]
    fn constant_rule_flags_stale_workspace_version() {
        let cargo = "[workspace]\nmembers = [\"crates/braid-model\"]\n\
                     [workspace.package]\nversion = \"0.2.0\"\nedition = \"2024\"\n";
        assert_eq!(
            extract_workspace_version(cargo).as_deref(),
            Some("0.2.0"),
            "the workspace version is read from [workspace.package], not a dependency"
        );
        // A dependency's `version = "1.0"` must not be mistaken for the
        // workspace version.
        let with_dep = "[workspace.package]\nversion = \"0.2.0\"\n\
                        [workspace.dependencies]\nserde = { version = \"1.0\" }\n";
        assert_eq!(
            extract_workspace_version(with_dep).as_deref(),
            Some("0.2.0")
        );
        let stale = "Active beta (`v0.1.0`).";
        assert!(
            !doc_mentions_version(stale, "0.2.0"),
            "a README citing v0.1.0 contradicts Cargo.toml's 0.2.0"
        );
        let fresh = "Active beta (`v0.2.0`).";
        assert!(doc_mentions_version(fresh, "0.2.0"));
    }

    /// M30 A2 — "Every invariant in AGENTS.md maps to a named test or
    /// benchmark."
    ///
    /// A registry row whose test path does not exist is a finding — the
    /// mapping is enforced, not aspirational.
    #[test]
    fn invariant_rule_flags_missing_test_path() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("real.rs"), "fn main(){}")?;
        let rows: &[(&str, &str)] = &[("INV-01", "real.rs"), ("INV-02", "missing.rs")];
        let findings = missing_invariant_paths(dir.path(), rows, "invariant");
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].rule, "invariant");
        assert!(
            findings[0].reason.contains("INV-02"),
            "{}",
            findings[0].reason
        );
        Ok(())
    }

    /// M30 T2 — the inline `launchctl bootout` snippet is flagged wherever it
    /// sits, and a missing `scripts/deploy-local.sh` is a separate finding.
    #[test]
    fn deploy_snippet_rule_flags_inline_block() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        // The real AGENTS.md carries the inline snippet today; mimic it.
        let agents = "## Deploy\nlaunchctl bootout \"gui/$(id -u)\" \"$PLIST\"\n";
        std::fs::write(dir.path().join("AGENTS.md"), agents)?;
        std::fs::create_dir_all(dir.path().join("packages/raycast/src/locales/en"))?;
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace.package]\nversion = \"0.2.0\"\n",
        )?;
        std::fs::write(dir.path().join("README.md"), "v0.2.0")?;
        let ctx = LintCtx { root: dir.path() };
        let findings = DeploySnippetRule.check(&ctx);
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(
            findings
                .iter()
                .any(|f| f.reason.contains("launchctl bootout"))
        );
        assert!(findings.iter().any(|f| f.file == "scripts/deploy-local.sh"));
        Ok(())
    }

    /// The runner aggregates findings from every rule in a stable order.
    #[test]
    fn runner_aggregates_all_rules() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        // A tree with a stale README version AND a missing deploy script AND a
        // missing invariant test exercises all three rules at once.
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace.package]\nversion = \"0.2.0\"\n",
        )?;
        std::fs::write(dir.path().join("README.md"), "stale v0.1.0")?;
        std::fs::write(dir.path().join("AGENTS.md"), "launchctl bootout x\n")?;
        std::fs::create_dir_all(dir.path().join("packages/raycast/src/locales/en"))?;
        let ctx = LintCtx { root: dir.path() };
        let findings = DocsLintRunner::new().run(&ctx);
        // constant (README) + deploy-snippet (inline + missing script) +
        // invariant (16 missing rows) — at least the three constant/deploy
        // findings land before the 16 invariant ones.
        assert!(findings.iter().any(|f| f.rule == "constant"));
        assert!(findings.iter().any(|f| f.rule == "deploy-snippet"));
        assert!(findings.iter().any(|f| f.rule == "invariant"));
        assert!(
            findings
                .windows(2)
                .all(|w| { (w[0].file.clone(), w[0].line) <= (w[1].file.clone(), w[1].line) }),
            "findings are sorted by (file, line) for diff-stable CI output"
        );
        Ok(())
    }

    /// `count_locale_dirs` reads the real tree so the locale constant drifts
    /// with the locales actually shipped (fourteen since the M122 wave 1:
    /// en, fr, zh-CN, zh-TW, pt-BR, ja, de, es, it, nl, pl, ru, tr, ko).
    #[test]
    fn locale_count_reads_the_real_tree() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
        assert_eq!(
            count_locale_dirs(&root),
            14,
            "the M122 wave-1 locales are shipped today"
        );
    }
}
