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
/// snippet → invariants → guide sections → documented commands) so CI output
/// is diff-stable.
pub struct DocsLintRunner {
    rules: Vec<Box<dyn LintRule>>,
}

impl DocsLintRunner {
    /// The default rule set the `docs-lint` CI step enforces (M30 accuracy +
    /// the M31 release-notes seam).
    #[must_use]
    pub fn new() -> Self {
        Self {
            rules: vec![
                Box::new(ConstantLintRule),
                Box::new(DeploySnippetRule),
                Box::new(InvariantLintRule),
                Box::new(SectionLintRule),
                Box::new(CommandLintRule),
                Box::new(ReleaseNotesRule),
                Box::new(AppAdrRule),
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
            "docs-lint ok: constants match code, every invariant maps to a named test, deploy snippet externalized, the M89 app-ADR seam is pinned"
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

/// T1 (the documented M30 drift, second wave): AGENTS.md documents the
/// architecture, commands, invariants, deployment, localization, debugging,
/// icons and the release ritual — but the M30 T1 deliverables "milestone
/// workflow", "ADR process (`docs/adr/`)", "glossary" and the PR-template
/// pointer were never added, and §4 does not name the tests that enforce the
/// invariants. [`SectionLintRule`] makes those sections a gate: removing one
/// is a CI failure, not a silent regression.
pub struct SectionLintRule;

/// The M30 T1 sections AGENTS.md must carry, as `(required marker, reason)`
/// pairs. Markers are the heading titles the rewritten guide uses (without
/// the section number, so the rule is stable under renumbering but not under
/// deletion).
const SECTION_REQUIREMENTS: &[(&str, &str)] = &[
    (
        "Milestone workflow",
        "M30 T1 — the milestone workflow (status-line protocol, branch naming, one-milestone PR train) must be documented in AGENTS.md",
    ),
    (
        "ADR process",
        "M30 T1 — the ADR process (docs/adr/) must be documented in AGENTS.md",
    ),
    (
        "Glossary",
        "M30 T1 — the glossary must be documented in AGENTS.md",
    ),
    (
        ".github/pull_request_template.md",
        "M30 T1 — AGENTS.md must point at the PR template",
    ),
];

impl LintRule for SectionLintRule {
    fn id(&self) -> &'static str {
        "sections"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        let Some(agents) = ctx.read("AGENTS.md") else {
            findings.push(Finding {
                rule: self.id(),
                file: "AGENTS.md".to_string(),
                line: 1,
                reason: "AGENTS.md is missing — M30 T1 rewrites it as the agent guide".to_string(),
            });
            return findings;
        };
        let lines: Vec<&str> = agents.lines().collect();
        for (marker, why) in SECTION_REQUIREMENTS {
            if !agents.contains(marker) {
                findings.push(Finding {
                    rule: self.id(),
                    file: "AGENTS.md".to_string(),
                    line: 1,
                    reason: format!("`{marker}` missing — {why}"),
                });
            }
        }
        for (inv, test_path) in INVARIANT_TESTS {
            let cited = lines
                .iter()
                .any(|line| line.contains(inv) && line.contains(test_path));
            if !cited {
                findings.push(Finding {
                    rule: self.id(),
                    file: "AGENTS.md".to_string(),
                    line: 1,
                    reason: format!(
                        "{inv} must cite its enforcing test `{test_path}` in the AGENTS.md invariants registry (M30 A2 — every invariant maps to a named test)"
                    ),
                });
            }
        }
        findings
    }
}

/// T1: "commands (verified by a CI job that executes them in dry-run)". The
/// enforceable reading: every build/lint/test command AGENTS.md §2 documents
/// must be executed by some workflow in `.github/workflows/` (the CI job set)
/// or resolve to a script/recipe that exists — otherwise the doc drifts from
/// what CI actually runs and a fresh clone + `just check` (A1) silently stops
/// covering the documented commands. [`CommandLintRule`] pins that with the
/// same normalization a reviewer applies by eye: `-p` ≡ `--package`,
/// `--target <triple>` dropped (platform qualifier), inline `#` comments and
/// whitespace ignored, and a `pnpm <script>` in a section directory resolved
/// through the nearest `package.json` into its `pnpm --filter <pkg>` form.
pub struct CommandLintRule;

/// Documented commands CI cannot literally execute, each with the reason and
/// the CI ground that covers it. Explicit, reviewed, reasoned — the same
/// convention `divergent_defaults` uses for its default overrides.
const COMMAND_ALLOWLIST: &[(&str, &str)] = &[
    (
        "pnpm --filter context-braid-raycast run i18n:extract",
        "lingui extract regenerates source catalogs from code; CI verifies the outputs instead — compiled catalogs (`exec lingui compile --typescript`) plus the M121 unified locale/key parity check (`node scripts/i18n/check.mjs`) run on every PR (ci.yml js)",
    ),
    (
        "pnpm --filter context-braid-raycast run i18n:check",
        "superseded in CI by the M121 unified pipeline check `node scripts/i18n/check.mjs` (locale list + key parity on all four surfaces), which runs on every PR (ci.yml js)",
    ),
    (
        "npx ray lint",
        "the Raycast CLI lint bundles ESLint + Prettier + tsc + store metadata; CI runs the same ground directly (`exec tsc --noEmit` + vitest, ci.yml js) and store metadata is validated at publish",
    ),
];

/// Collapses whitespace, strips an inline `# …` comment, rewrites the `-p`
/// alias to `--package` and drops `--target <triple>` pairs so the same
/// command spelled differently in docs and workflows matches.
fn normalize_command(line: &str) -> String {
    let no_comment = line.split_once('#').map_or(line, |(code, _)| code);
    let mut out = Vec::new();
    let mut skip_next = false;
    for token in no_comment.split_whitespace() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if token == "--target" {
            skip_next = true;
            continue;
        }
        out.push(if token == "-p" { "--package" } else { token });
    }
    out.join(" ")
}

/// One command line of AGENTS.md §2 with its 1-based source line, order
/// preserved (the `cd` context matters to the verifier).
struct DocCommand {
    line_no: usize,
    text: String,
}

/// Extracts the command lines of AGENTS.md §2 (the `## 2.` … next `## `
/// window, inside fenced code blocks) preserving order.
fn agents_command_lines(agents: &str) -> Vec<DocCommand> {
    let mut commands = Vec::new();
    let mut in_section = false;
    let mut in_fence = false;
    for (index, raw) in agents.lines().enumerate() {
        let trimmed = raw.trim_start();
        if trimmed.starts_with("## ") {
            in_section = trimmed.starts_with("## 2.");
            continue;
        }
        if !in_section {
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence && !trimmed.is_empty() && !trimmed.starts_with('#') {
            commands.push(DocCommand {
                line_no: index + 1,
                text: trimmed.to_string(),
            });
        }
    }
    commands
}

/// The recipe names defined in the root `justfile` (lines like `name: deps`;
/// a parameterized recipe such as `banner version *args:` contributes its
/// recipe name only).
fn justfile_recipes(root: &Path) -> Vec<String> {
    let Ok(justfile) = std::fs::read_to_string(root.join("justfile")) else {
        return Vec::new();
    };
    justfile
        .lines()
        .map(|line| {
            line.trim_start()
                .strip_prefix('@')
                .unwrap_or(line.trim_start())
        })
        .filter_map(|line| line.split(':').next())
        .filter_map(|head| head.split_whitespace().next())
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        .map(str::to_string)
        .collect()
}

/// Resolves `<cwd>/package.json`'s `name` and `scripts[script]` body so a
/// documented `pnpm <script>` can be matched against its `pnpm --filter <pkg>`
/// workflow form and against the commands the script body actually runs.
fn package_script(root: &Path, cwd: &str, script: &str) -> Option<(String, String)> {
    let manifest_path = if cwd.is_empty() {
        root.join("package.json")
    } else {
        root.join(cwd).join("package.json")
    };
    let manifest = std::fs::read_to_string(manifest_path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&manifest).ok()?;
    let name = value.get("name")?.as_str()?.to_string();
    let body = value.get("scripts")?.get(script)?.as_str()?.to_string();
    Some((name, body))
}

/// The normalized per-line text of every workflow file, the corpus a
/// documented command must appear in.
fn workflow_lines(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join(".github/workflows")) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for entry in entries.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            lines.extend(text.lines().map(normalize_command));
        }
    }
    lines
}

/// `true` when every `&&`-split command of `body` appears in the workflows.
fn body_commands_run_in_ci(body: &str, workflows: &[String]) -> bool {
    body.split(" && ")
        .map(normalize_command)
        .all(|part| !part.is_empty() && workflows.iter().any(|line| line.contains(&part)))
}

impl LintRule for CommandLintRule {
    fn id(&self) -> &'static str {
        "commands"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        let Some(agents) = ctx.read("AGENTS.md") else {
            findings.push(Finding {
                rule: self.id(),
                file: "AGENTS.md".to_string(),
                line: 1,
                reason:
                    "AGENTS.md is missing — M30 T1 documents the build/lint/test commands there"
                        .to_string(),
            });
            return findings;
        };
        let workflows = workflow_lines(ctx.root);
        let mut cwd = String::new();
        for command in agents_command_lines(&agents) {
            let normalized = normalize_command(&command.text);
            let reason = if normalized.is_empty() {
                None
            } else if let Some(rest) = normalized.strip_prefix("cd ") {
                if ctx.root.join(rest).is_dir() {
                    cwd = rest.to_string();
                    None
                } else {
                    Some(format!(
                        "`{normalized}` target directory does not exist (M30 T1 — documented commands must stay runnable)"
                    ))
                }
            } else if let Some(recipe) = normalized
                .strip_prefix("just ")
                .and_then(|rest| rest.split(' ').next())
            {
                if justfile_recipes(ctx.root)
                    .iter()
                    .any(|known| known == recipe)
                {
                    None
                } else {
                    Some(format!(
                        "`just {recipe}` has no recipe in the justfile (M30 T1 — documented commands must stay runnable)"
                    ))
                }
            } else if normalized.starts_with("pnpm --filter ") {
                let covered = workflows.iter().any(|line| line.contains(&normalized));
                let allowlisted = COMMAND_ALLOWLIST.iter().any(|(key, _)| *key == normalized);
                if covered || allowlisted {
                    None
                } else {
                    Some(format!(
                        "`{normalized}` is executed by no workflow in .github/workflows/ (M30 T1 — commands are verified by the CI job set; extend COMMAND_ALLOWLIST only with a reason)"
                    ))
                }
            } else if normalized.starts_with("pnpm ") {
                let script = normalized
                    .strip_prefix("pnpm run ")
                    .or_else(|| normalized.strip_prefix("pnpm "))
                    .and_then(|rest| rest.split(' ').next());
                match (script, package_script(ctx.root, &cwd, script.unwrap_or(""))) {
                    (Some(script), Some((name, body))) => {
                        let filter_key = format!("pnpm --filter {name} run {script}");
                        let covered = workflows.iter().any(|line| line.contains(&filter_key))
                            || body_commands_run_in_ci(&body, &workflows);
                        let allowlisted =
                            COMMAND_ALLOWLIST.iter().any(|(key, _)| *key == filter_key);
                        if covered || allowlisted {
                            None
                        } else {
                            Some(format!(
                                "`{normalized}` (→ `{filter_key}`) is executed by no workflow in .github/workflows/ (M30 T1 — commands are verified by the CI job set; extend COMMAND_ALLOWLIST only with a reason)"
                            ))
                        }
                    }
                    _ => Some(format!(
                        "`{normalized}` resolves to no script in `{cwd}/package.json` (M30 T1 — documented commands must stay runnable)"
                    )),
                }
            } else {
                let covered = workflows.iter().any(|line| line.contains(&normalized));
                let allowlisted = COMMAND_ALLOWLIST.iter().any(|(key, _)| *key == normalized);
                if covered || allowlisted {
                    None
                } else {
                    Some(format!(
                        "`{normalized}` is executed by no workflow in .github/workflows/ (M30 T1 — commands are verified by the CI job set; extend COMMAND_ALLOWLIST only with a reason)"
                    ))
                }
            };
            if let Some(reason) = reason {
                findings.push(Finding {
                    rule: self.id(),
                    file: "AGENTS.md".to_string(),
                    line: command.line_no,
                    reason,
                });
            }
        }
        findings
    }
}

#[cfg(test)]
mod section_command_tests {
    use super::{CommandLintRule, Finding, LintCtx, LintRule, SectionLintRule, normalize_command};
    use std::path::PathBuf;

    /// `normalize_command` is the documented reviewer-alias normalization:
    /// `-p` ≡ `--package`, `--target <triple>` dropped, comments and
    /// whitespace ignored.
    #[test]
    fn normalize_command_applies_the_documented_aliases() {
        assert_eq!(
            normalize_command("cargo build --release --target aarch64-apple-darwin -p braid-cli"),
            "cargo build --release --package braid-cli",
            "the release.yml spelling normalizes to the AGENTS.md §2 spelling"
        );
        assert_eq!(
            normalize_command("pnpm run i18n:check       # Must pass with 0 missing"),
            "pnpm run i18n:check",
            "inline comments are stripped"
        );
        assert_eq!(
            normalize_command("   cargo   test   --workspace  "),
            "cargo test --workspace"
        );
    }

    /// M30 T1 — "Rewrite AGENTS.md: … milestone workflow, PR template, ADR
    /// process (`docs/adr/`), glossary." A guide missing a required section
    /// is one finding per missing marker.
    #[test]
    fn section_rule_flags_missing_m30_sections() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "# AGENTS.md\n\n## 1. Repository Architecture\nsome\n",
        )
        .expect("write");
        let ctx = LintCtx { root: dir.path() };
        let findings = SectionLintRule.check(&ctx);
        let markers = [
            "Milestone workflow",
            "ADR process",
            "Glossary",
            ".github/pull_request_template.md",
        ];
        for marker in markers {
            assert!(
                findings.iter().any(|f: &Finding| f.reason.contains(marker)),
                "a guide without `{marker}` must be flagged: {findings:?}"
            );
        }
        // And the 16 invariant rows of the registry must be cited too.
        assert!(
            findings
                .iter()
                .filter(|f| f.reason.contains("INV-"))
                .count()
                >= 16,
            "{findings:?}"
        );
    }

    /// The rewritten guide satisfies the rule: every required section present
    /// and every INV row citing its enforcing test path.
    #[test]
    fn section_rule_passes_complete_agents_md() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut agents = String::from("# AGENTS.md\n## 1. Repository Architecture\n");
        agents.push_str(
            "## Milestone workflow\nFill the PR template at .github/pull_request_template.md.\n",
        );
        agents.push_str("## ADR process\nWrite docs/adr/NNNN-title.md.\n");
        agents.push_str("## Glossary\nAdapter, CAS, session.\n");
        agents.push_str(
            "| INV-01 | non-blocking | crates/braid-platform/tests/fake_platform_scriptable.rs |\n",
        );
        agents.push_str("| INV-02 | charts | crates/braid-git/tests/graphics.rs |\n");
        agents.push_str("| INV-03 | dom | crates/braid-daemon/tests/download_manager.rs |\n");
        agents.push_str(
            "| INV-04 | stable | crates/braid-daemon/tests/dashboard_subscription.rs |\n",
        );
        agents
            .push_str("| INV-05 | menu | crates/braid-platform/tests/golden_notifications.rs |\n");
        agents.push_str("| INV-06 | drop | crates/braid-daemon/tests/drop_inbox_properties.rs |\n");
        agents
            .push_str("| INV-07 | i18n | crates/braid-platform/tests/golden_notifications.rs |\n");
        agents.push_str("| INV-08 | egress | crates/braid-daemon/tests/logging_redaction.rs |\n");
        agents
            .push_str("| INV-09 | least | crates/braid-platform/tests/permission_discovery.rs |\n");
        agents.push_str("| INV-10 | ipc | crates/braid-daemon/tests/transport_security.rs |\n");
        agents.push_str("| INV-11 | data | crates/braid-store/tests/inspection.rs |\n");
        agents.push_str("| INV-12 | undo | crates/braid-git/tests/safe_ops.rs |\n");
        agents.push_str("| INV-13 | bounded | crates/braid-store/tests/store_behavior.rs |\n");
        agents.push_str("| INV-14 | once | crates/braid-daemon/tests/pr_notification.rs |\n");
        agents.push_str("| INV-15 | honest | crates/braid-model/tests/adapter_health.rs |\n");
        agents
            .push_str("| INV-16 | budgets | crates/braid-daemon/benches/state_churn_bench.rs |\n");
        std::fs::write(dir.path().join("AGENTS.md"), agents)?;
        let ctx = LintCtx { root: dir.path() };
        assert!(
            SectionLintRule.check(&ctx).is_empty(),
            "a complete guide passes the section rule"
        );
        Ok(())
    }

    /// M30 T1 — commands verified by the CI job set: a §2 command no workflow
    /// executes and no allowlist row covers is a finding.
    #[test]
    fn command_rule_flags_command_missing_from_ci() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join(".github/workflows"))?;
        std::fs::write(
            dir.path().join(".github/workflows/ci.yml"),
            "      - run: cargo test --workspace --all-features\n",
        )?;
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "## 2. Build, Lint & Test Commands\n\n```bash\ncargo frobnicate --workspace\n```\n",
        )?;
        let ctx = LintCtx { root: dir.path() };
        let findings = CommandLintRule.check(&ctx);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0].reason.contains("frobnicate"),
            "{}",
            findings[0].reason
        );
        Ok(())
    }

    /// The `--target <triple>` / `-p` normalization lets the documented
    /// release build match release.yml's per-target invocation.
    #[test]
    fn command_rule_matches_normalized_release_build() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join(".github/workflows"))?;
        std::fs::write(
            dir.path().join(".github/workflows/release.yml"),
            "      - run: cargo build --release --target aarch64-apple-darwin -p braid-cli\n",
        )?;
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "## 2. Build\n\n```bash\ncargo build --release --package braid-cli\n```\n",
        )?;
        let ctx = LintCtx { root: dir.path() };
        assert!(
            CommandLintRule.check(&ctx).is_empty(),
            "the normalized release build is CI-executed"
        );
        Ok(())
    }

    /// A section-scoped `pnpm <script>` resolves through the nearest
    /// `package.json` into its `pnpm --filter <pkg> run <script>` workflow
    /// form (or through the script body's own commands).
    #[test]
    fn command_rule_expands_pnpm_script_via_filter_alias() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir_all(dir.path().join(".github/workflows"))?;
        std::fs::create_dir_all(dir.path().join("packages/raycast"))?;
        std::fs::write(
            dir.path().join(".github/workflows/ci.yml"),
            "      - run: pnpm --filter context-braid-raycast run build\n",
        )?;
        std::fs::write(
            dir.path().join("packages/raycast/package.json"),
            r#"{"name":"context-braid-raycast","scripts":{"build":"node scripts/build-raycast.mjs"}}"#,
        )?;
        std::fs::write(
            dir.path().join("AGENTS.md"),
            "## 2. Build\n\n```bash\ncd packages/raycast\npnpm build\n```\n",
        )?;
        let ctx = LintCtx { root: dir.path() };
        assert!(
            CommandLintRule.check(&ctx).is_empty(),
            "`pnpm build` under packages/raycast matches the --filter workflow form"
        );
        // Without the workflow coverage the same command is a finding.
        std::fs::write(
            dir.path().join(".github/workflows/ci.yml"),
            "      - run: other\n",
        )?;
        let findings = CommandLintRule.check(&ctx);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(
            findings[0]
                .reason
                .contains("--filter context-braid-raycast run build"),
            "{}",
            findings[0].reason
        );
        Ok(())
    }

    /// The allowlist is reasoned, not a silent escape hatch: every entry
    /// carries a substantive reason.
    #[test]
    fn allowlist_entries_carry_reasons() {
        for (key, reason) in super::COMMAND_ALLOWLIST {
            assert!(
                key.starts_with("pnpm --filter ") || key.starts_with("npx "),
                "{key}"
            );
            assert!(
                reason.len() >= 80 && reason.contains("ci.yml"),
                "allowlist rows must cite the CI ground covering them: {reason}"
            );
        }
    }

    /// M30 T1/A2 against the real tree — the gate the CI `docs-lint` step
    /// enforces: the rewritten guide carries every required section, the
    /// INV registry citations, and CI-verifiable §2 commands.
    #[test]
    fn real_tree_agents_md_passes_both_m30_rules() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
        let ctx = LintCtx { root: &root };
        let section_findings = SectionLintRule.check(&ctx);
        assert!(
            section_findings.is_empty(),
            "AGENTS.md must carry the M30 sections + INV citations: {section_findings:?}"
        );
        let command_findings = CommandLintRule.check(&ctx);
        assert!(
            command_findings.is_empty(),
            "every AGENTS.md §2 command must be CI-executed or reasoned: {command_findings:?}"
        );
    }
}

/// A1 (M31): "Tagging produces complete release notes without manual
/// editing." The mechanism is a release-time seam — `.github/workflows/
/// release.yml` must generate the tag's notes with git-cliff and hand them
/// to the publish step, and the justfile must carry the optional
/// `just banner` recipe T3 promises. Neither is unit-testable in CI, so
/// [`ReleaseNotesRule`] pins the seam the same way [`DeploySnippetRule`]
/// pins the externalized deploy script: the wiring disappearing is a CI
/// failure, not a silent return of the manual `gh release edit` ritual.
pub struct ReleaseNotesRule;

impl LintRule for ReleaseNotesRule {
    fn id(&self) -> &'static str {
        "release-notes"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        let Some(release) = ctx.read(".github/workflows/release.yml") else {
            findings.push(Finding {
                rule: self.id(),
                file: ".github/workflows/release.yml".to_string(),
                line: 1,
                reason: "release.yml is missing — M31 A1 requires the tag-triggered release train"
                    .to_string(),
            });
            return findings;
        };
        if !release.contains("git-cliff") {
            findings.push(Finding {
                rule: self.id(),
                file: ".github/workflows/release.yml".to_string(),
                line: 1,
                reason: "release.yml generates no release notes with git-cliff (M31 T1/A1 — tagging must produce complete release notes without manual editing)".to_string(),
            });
        }
        if !release.contains("steps.release_notes.outputs.body") {
            findings.push(Finding {
                rule: self.id(),
                file: ".github/workflows/release.yml".to_string(),
                line: 1,
                reason: "the generated release notes are not wired into the publish step (M31 A1 — the notes body must feed the GitHub Release)".to_string(),
            });
        }
        if !release.contains("fetch-depth: 0") {
            findings.push(Finding {
                rule: self.id(),
                file: ".github/workflows/release.yml".to_string(),
                line: 1,
                reason: "release.yml checks out shallow — git-cliff needs the full history + tags to render the tag's notes (M31 T1/A1)".to_string(),
            });
        }
        if !justfile_recipes(ctx.root)
            .iter()
            .any(|recipe| recipe == "banner")
        {
            findings.push(Finding {
                rule: self.id(),
                file: "justfile".to_string(),
                line: 1,
                reason: "the `banner` recipe is missing — M31 T3 keeps the release banner an optional scripted step (`just banner vX.Y.Z`) that never blocks the train".to_string(),
            });
        }
        findings
    }
}

/// M31 A1/T3 against the real tree — release.yml generates the tag's
/// release notes with git-cliff, wires them into the publish step,
/// checks out the full history, and the justfile carries `banner`.
#[test]
fn real_tree_release_notes_seam_is_pinned() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let ctx = LintCtx { root: &root };
    let findings = ReleaseNotesRule.check(&ctx);
    assert!(
        findings.is_empty(),
        "the M31 release-notes seam must stay wired: {findings:?}"
    );
}

/// A workflow that lost the notes wiring (the documented pre-M31 state)
/// is one finding per missing seam piece.
#[test]
fn release_notes_rule_flags_the_manual_ritual() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join(".github/workflows"))?;
    std::fs::write(
        dir.path().join(".github/workflows/release.yml"),
        "      - uses: actions/checkout@abc\n      - run: echo no notes\n",
    )?;
    let ctx = LintCtx { root: dir.path() };
    let findings = ReleaseNotesRule.check(&ctx);
    assert_eq!(findings.len(), 4, "{findings:?}");
    assert!(
        findings.iter().any(|f| f.file == "justfile"),
        "the missing `banner` recipe is its own finding"
    );
    Ok(())
}

/// M89 T4/A1/A2/A3 against the real tree — ADR 0020 exists with the
/// trade-off table, rollback plan, app-target skeleton (targets +
/// entitlements), the supervised-helper process model and the Raycast
/// decision; the UX principles one-pager carries the five principles; the
/// docs index links both.
#[test]
fn real_tree_m89_app_adr_seam_is_pinned() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let ctx = LintCtx { root: &root };
    let findings = AppAdrRule.check(&ctx);
    assert!(
        findings.is_empty(),
        "the M89 app-ADR seam must stay pinned (ROADMAP.md §9 M89 — \"ADR: native app architecture and design principles\"): {findings:?}"
    );
}

/// A tree without the M89 seam (the state before this milestone) is one
/// finding per missing doc plus one per missing index link; a tree that
/// carries the full seam shape is clean.
#[test]
fn app_adr_rule_flags_the_missing_seam() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("docs"))?;
    std::fs::write(
        dir.path().join("docs/README.md"),
        "# ContextBraid docs index\n",
    )?;
    let ctx = LintCtx { root: dir.path() };
    let findings = AppAdrRule.check(&ctx);
    assert_eq!(findings.len(), 4, "{findings:?}");
    assert!(
        findings
            .iter()
            .any(|f| f.file == ADR_0020_PATH && f.reason.contains("M89 T4")),
        "the missing ADR is its own finding"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.file == UX_PRINCIPLES_PATH && f.reason.contains("M89 T4")),
        "the missing UX principles doc is its own finding"
    );
    assert_eq!(
        findings
            .iter()
            .filter(|f| f.file == "docs/README.md")
            .count(),
        2,
        "each unindexed doc is its own finding"
    );

    // The full seam shape (the docs this milestone writes) is clean — this
    // also guards the pin needles against rotting away from the real docs.
    let adr = "# ADR 0020 — Native app architecture\n\n\
               - **Status:** Accepted (M89, `docs/milestones/M89.md`)\n\n\
               ## Trade-offs\n\ntable\n\n\
               ## Rollback plan\n\nsteps\n\n\
               ### App targets\n\n\
               - Main app (`ContextBraid.app`) — entitlements\n\
               - Safari Web Extension\n\
               - Widgets (WidgetKit)\n\
               - Intents (App Intents)\n\n\
               The daemon remains a separate supervised helper; SwiftUI over \
               AppKit; Raycast stays a first-class client.\n";
    let principles = "## Calm\n\n## Fast\n\n## Keyboard-first\n\n\
                      ## Honest about state\n\n## Zero surprise network\n";
    let index = "docs: [ADR 0020](docs/adr/0020-native-app-architecture.md) \
                 [ux-principles](docs/ux-principles.md)\n";
    std::fs::create_dir_all(dir.path().join("docs/adr"))?;
    std::fs::write(dir.path().join(ADR_0020_PATH), adr)?;
    std::fs::write(dir.path().join(UX_PRINCIPLES_PATH), principles)?;

    std::fs::write(dir.path().join("docs/README.md"), index)?;
    let findings = AppAdrRule.check(&ctx);
    assert!(
        findings.is_empty(),
        "the complete M89 seam shape is clean: {findings:?}"
    );
    Ok(())
}

/// M89 T4/A1/A2/A3 — the native-app architecture decision (ADR 0020) and
/// the one-page UX principles doc, pinned the same way
/// [`ReleaseNotesRule`] pins the release train: the acceptance criteria
/// are doc-shaped, so the gate greps the exact seams a reviewer reads.
///
/// ADR 0020 must carry the explicit trade-off table and the rollback plan
/// (A1: "ADR approved with explicit trade-off table and rollback plan"),
/// the skeleton plan naming the four app targets with their entitlements
/// (A2: "A skeleton plan lists app targets (app, Safari extension,
/// widgets, intents) and their entitlements"), the supervised-helper
/// process model (T2) and the Raycast decision (A3: "Decision recorded on
/// keeping Raycast as a first-class client"). The UX principles one-pager
/// must exist with the five principles T4 names ("calm, fast,
/// keyboard-first, honest about state, zero surprise network") and both
/// docs must be indexed from `docs/README.md` (AGENTS.md §10). The seam
/// disappearing is a CI failure, not a silent regression of the decision
/// M90 (`apps/ContextBraid`, `packages/swift-client`) builds on.
pub struct AppAdrRule;

/// Repo-relative path of the ADR the rule pins.
const ADR_0020_PATH: &str = "docs/adr/0020-native-app-architecture.md";
/// Repo-relative path of the UX principles one-pager the rule pins.
const UX_PRINCIPLES_PATH: &str = "docs/ux-principles.md";

/// (needle, why) pairs required inside ADR 0020.
const ADR_0020_PINS: &[(&str, &str)] = &[
    (
        "# ADR 0020 — Native app architecture",
        "the ADR title follows the `NNNN-kebab-title.md` convention (AGENTS.md §10)",
    ),
    (
        "Accepted (M89",
        "the status header references the milestone that lands it (AGENTS.md §10, the 0012 shape)",
    ),
    (
        "## Trade-offs",
        "M89 A1 — \"ADR approved with explicit trade-off table and rollback plan\" (table half)",
    ),
    (
        "## Rollback plan",
        "M89 A1 — \"ADR approved with explicit trade-off table and rollback plan\" (rollback half)",
    ),
    (
        "### App targets",
        "M89 A2 — \"A skeleton plan lists app targets (app, Safari extension, widgets, intents) and their entitlements\"",
    ),
    ("ContextBraid.app", "M89 A2 — the main app target is named"),
    (
        "Safari Web Extension",
        "M89 A2 — the Safari extension target is named",
    ),
    ("WidgetKit", "M89 A2 — the widgets target is named"),
    ("App Intents", "M89 A2 — the intents target is named"),
    ("entitlements", "M89 A2 — \"and their entitlements\""),
    (
        "SwiftUI",
        "M89 T1/T3 — the thin-client options comparison names the recommended UI framework",
    ),
    ("AppKit", "M89 T1/T3 — the SwiftUI/AppKit boundary is drawn"),
    (
        "supervised helper",
        "M89 T2 — \"daemon remains a separate supervised helper\" is the decided process model",
    ),
    (
        "Raycast",
        "M89 A3 — \"Decision recorded on keeping Raycast as a first-class client\"",
    ),
    (
        "first-class",
        "M89 A3 — the Raycast decision is recorded in the ADR's own words",
    ),
];

/// (needle, why) pairs required inside the UX principles one-pager.
const UX_PRINCIPLES_PINS: &[(&str, &str)] = &[
    ("## Calm", "M89 T4 — \"calm\" is one of the five principles"),
    ("## Fast", "M89 T4 — \"fast\" is one of the five principles"),
    (
        "## Keyboard-first",
        "M89 T4 — \"keyboard-first\" is one of the five principles",
    ),
    (
        "## Honest about state",
        "M89 T4 — \"honest about state\" is one of the five principles (INV-15)",
    ),
    (
        "## Zero surprise network",
        "M89 T4 — \"zero surprise network\" is one of the five principles (INV-08)",
    ),
];

/// One finding per pin missing from `doc`. Extracted from
/// [`AppAdrRule::check`] so a fixture can exercise the pin table without
/// the real tree.
fn missing_pins(doc: &str, pins: &[(&str, &str)], file: &str, rule: &'static str) -> Vec<Finding> {
    pins.iter()
        .filter(|(needle, _)| !doc.contains(needle))
        .map(|(needle, why)| Finding {
            rule,
            file: file.to_string(),
            line: 1,
            reason: format!("`{needle}` missing — {why}"),
        })
        .collect()
}

impl LintRule for AppAdrRule {
    fn id(&self) -> &'static str {
        "app-adr"
    }

    fn check(&self, ctx: &LintCtx<'_>) -> Vec<Finding> {
        let mut findings = Vec::new();
        match ctx.read(ADR_0020_PATH) {
            Some(adr) => findings.extend(missing_pins(&adr, ADR_0020_PINS, ADR_0020_PATH, self.id())),
            None => findings.push(Finding {
                rule: self.id(),
                file: ADR_0020_PATH.to_string(),
                line: 1,
                reason: "ADR 0020 is missing — M89 T4 \"Write ADR 0020\" decides the native app architecture (D-05) that M90 builds on".to_string(),
            }),
        }
        match ctx.read(UX_PRINCIPLES_PATH) {
            Some(principles) => {
                findings.extend(missing_pins(
                    &principles,
                    UX_PRINCIPLES_PINS,
                    UX_PRINCIPLES_PATH,
                    self.id(),
                ));
            }
            None => findings.push(Finding {
                rule: self.id(),
                file: UX_PRINCIPLES_PATH.to_string(),
                line: 1,
                reason: "the UX principles one-pager is missing — M89 T4 \"a one-page UX principles doc (calm, fast, keyboard-first, honest about state, zero surprise network)\"".to_string(),
            }),
        }
        let index = ctx.read("docs/README.md").unwrap_or_default();
        // The docs index lives inside `docs/`, so its links are
        // directory-relative — pin the file name, not the `docs/`-prefixed
        // repo path.
        for (doc_path, needle) in [
            (ADR_0020_PATH, "0020-native-app-architecture.md"),
            (UX_PRINCIPLES_PATH, "ux-principles.md"),
        ] {
            if !index.contains(needle) {
                findings.push(Finding {
                    rule: self.id(),
                    file: "docs/README.md".to_string(),
                    line: 1,
                    reason: format!(
                        "`{doc_path}` is not linked from the docs index (AGENTS.md §10 — \"link it from the docs index\")"
                    ),
                });
            }
        }
        findings
    }
}
