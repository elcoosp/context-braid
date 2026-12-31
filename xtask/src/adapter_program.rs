//! M205 (`docs/milestones/M205.md`) — the community adapter program:
//! the automated contribution pipeline behind `cargo xtask
//! adapter-conformance` (the PR-bot gate) and `cargo xtask
//! adapter-health` (the nightly public dashboard refresh).
//!
//! > **T1.** Contribution pipeline: fixture requirements, conformance
//! > suite, health canaries, performance budget checks, PR bots with
//! > pass/fail reports; CODEOWNERS per adapter; maintainer rotation.
//! > **T2.** Recognition and ownership metadata; deprecation policy for
//! > abandoned adapters.
//! > **T3.** Public dashboard of adapter health.
//!
//! The gate reads the shipped `*.adapter.json` manifests plus the M26
//! fixture corpus manifest and the repo's `.github/CODEOWNERS`, and
//! fails with named findings when a community adapter lands without:
//! its fixture states (T1 fixture requirements, the M26 A1 pin of ">= 5
//! state fixtures"), its M37 health canaries, its ownership metadata
//! (T2), or within the content-script budgets (T1 performance budget
//! checks — INV-16 "budgets are code"). Ownership is review routing,
//! not identity: every adapter path must be covered by at least one
//! CODEOWNERS rule. The deprecation policy (T2) is data: a deprecated
//! adapter carries `since`, a non-empty `reason` and an optional
//! `successor` that must name a different, existing adapter id. The
//! dashboard (T3) renders one deterministic row per adapter — the
//! nightly workflow regenerates it and the `--check` drift gate fails
//! when the committed dashboard is stale (A2).

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The fixture requirement (T1): the M26 A1 pin — each supported
/// platform ships at least five state fixtures, so the conformance gate
/// refuses an adapter whose capture corpus is thinner than that.
pub const MIN_FIXTURE_STATES: usize = 5;

/// The manifest byte budget (T1 performance budget checks): a bundled
/// manifest is parsed on every content-script evaluation, so its size is
/// part of the INV-16 budget story.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

/// The selector budget (T1 performance budget checks): the sum of
/// `selector` values across signals and health canaries — the DOM query
/// surface the runtime walks per evaluation.
pub const MAX_SELECTORS: usize = 96;

/// One finding of the conformance gate (the PR-bot pass/fail payload).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterFinding {
    /// The adapter the finding names.
    pub adapter: String,
    /// Error findings fail the gate; warnings do not.
    pub severity: Severity,
    /// The named reason (what the contributor fixes).
    pub message: String,
}

/// How severe a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The gate fails.
    Error,
    /// Advisory only (reported, not gating).
    Warning,
}

/// The parsed one-adapter slice the validator and the dashboard share.
struct AdapterManifest {
    id: String,
    path: PathBuf,
    value: Value,
    bytes: usize,
}

/// Reads one adapter manifest file (bounded parse + id check).
fn read_manifest(path: &Path) -> Result<AdapterManifest> {
    let bytes_len = std::fs::metadata(path)
        .with_context(|| format!("sizing {}", path.display()))?
        .len();
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("{} has no string id", path.display()))?
        .to_string();
    Ok(AdapterManifest {
        id,
        path: path.to_path_buf(),
        value,
        bytes: usize::try_from(bytes_len).unwrap_or(usize::MAX),
    })
}

/// Counts `selector` values anywhere in the manifest (the DOM query
/// surface the runtime walks per evaluation).
fn count_selectors(value: &Value) -> usize {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(key, inner)| {
                usize::from(key == "selector" && inner.is_string()) + count_selectors(inner)
            })
            .sum(),
        Value::Array(items) => items.iter().map(count_selectors).sum(),
        _ => 0,
    }
}

/// The fixture states the M26 corpus pins for one platform id.
fn fixture_states(fixtures: &Value, id: &str) -> usize {
    fixtures
        .get("platforms")
        .and_then(|platforms| platforms.get(id))
        .and_then(|platform| platform.get("states"))
        .and_then(Value::as_object)
        .map_or(0, serde_json::Map::len)
}

/// CODEOWNERS rule coverage: `true` when at least one rule matches the
/// repo-relative adapter path. Patterns support the CODEOWNERS basics
/// the repo uses: the catch-all `*`, a trailing-slash directory prefix
/// (`/packages/`) and `*` wildcards inside a pattern.
fn codeowners_covers(text: &str, path: &str) -> bool {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(pattern) = line.split_whitespace().next() else {
            continue;
        };
        let pattern = pattern.trim_start_matches('/');
        let candidate = path.trim_start_matches('/');
        let matched = if pattern == "*" {
            true
        } else if let Some(prefix) = pattern.strip_suffix('/') {
            candidate.starts_with(prefix)
        } else if pattern.contains('*') {
            wildcard_match(pattern, candidate)
        } else {
            candidate == pattern
        };
        if matched {
            return true;
        }
    }
    false
}

/// Glob-lite matching: `*` spans any run of characters, everything else
/// is literal.
fn wildcard_match(pattern: &str, candidate: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return false;
    };
    let Some(rest) = candidate.strip_prefix(first) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(last) else {
        return false;
    };
    // The middle segments must each appear, in order.
    let mut cursor = rest;
    for segment in parts.iter().skip(1).take(parts.len().saturating_sub(2)) {
        match cursor.find(segment) {
            Some(at) => cursor = &cursor[at + segment.len()..],
            None => return false,
        }
    }
    true
}

/// Validates the shipped adapter set (T1/T2). Every error finding is
/// named so a community PR can be fixed without maintainer manual
/// testing (A1).
///
/// # Errors
///
/// Only for unreadable gate inputs (the adapters directory, the M26
/// fixtures manifest or the CODEOWNERS file) — per-adapter problems are
/// findings, not errors.
pub fn validate_adapter_set(
    adapters_dir: &Path,
    fixtures_manifest: &Path,
    codeowners: &Path,
) -> Result<Vec<AdapterFinding>> {
    let fixtures_text = std::fs::read_to_string(fixtures_manifest)
        .with_context(|| format!("reading {}", fixtures_manifest.display()))?;
    let fixtures: Value = serde_json::from_str(&fixtures_text)
        .with_context(|| format!("{} is not valid JSON", fixtures_manifest.display()))?;
    let owners_text = std::fs::read_to_string(codeowners)
        .with_context(|| format!("reading {}", codeowners.display()))?;

    let mut files: Vec<PathBuf> = std::fs::read_dir(adapters_dir)
        .with_context(|| format!("reading {}", adapters_dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path.to_string_lossy().ends_with(".adapter.json")
        })
        .collect();
    files.sort();

    let mut manifests = Vec::new();
    for path in &files {
        manifests.push(read_manifest(path)?);
    }
    let ids: Vec<&str> = manifests.iter().map(|m| m.id.as_str()).collect();

    let mut findings = Vec::new();
    for manifest in &manifests {
        let id = &manifest.id;
        // The file name is the identity: `claude.adapter.json` must
        // carry `"id": "claude"` or the registry and fixtures misroute.
        let file_stem = manifest
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".adapter.json"))
            .unwrap_or_default();
        if file_stem != id {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: format!("file name {file_stem:?} must match the manifest id"),
            });
        }

        // T1 performance budget checks (INV-16).
        if manifest.bytes > MAX_MANIFEST_BYTES {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: format!(
                    "manifest budget exceeded: {} bytes > {MAX_MANIFEST_BYTES}",
                    manifest.bytes
                ),
            });
        }
        let selectors = count_selectors(&manifest.value);
        if selectors > MAX_SELECTORS {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: format!("selector budget exceeded: {selectors} > {MAX_SELECTORS}"),
            });
        } else if selectors * 4 > MAX_SELECTORS * 3 {
            // Advisory (not gating): the corpus is close to the budget,
            // so the next contributor additions should trim first.
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Warning,
                message: format!("selector budget headroom low: {selectors} of {MAX_SELECTORS}"),
            });
        }

        // T1 health canaries (the M37 seam): an adapter without canaries
        // cannot report honest health (INV-15).
        let canaries = manifest
            .value
            .get("health")
            .and_then(|health| health.get("checks"))
            .and_then(Value::as_array)
            .map_or(0, |checks| {
                checks
                    .iter()
                    .filter(|check| {
                        check
                            .get("selector")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                    })
                    .count()
            });
        if canaries == 0 {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: "health canary missing: health.checks needs >= 1 selector check"
                    .to_string(),
            });
        }

        // T1 fixture requirements (the M26 corpus pin).
        let states = fixture_states(&fixtures, id);
        if states < MIN_FIXTURE_STATES {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: format!(
                    "fixture corpus missing: {id} pins {states} states, need >= {MIN_FIXTURE_STATES}"
                ),
            });
        }

        // T2 ownership metadata.
        let ownership = manifest.value.get("ownership");
        let maintainer = ownership
            .and_then(|o| o.get("maintainer"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if maintainer.is_empty() {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message:
                    "ownership metadata missing: ownership.maintainer must name the maintainer"
                        .to_string(),
            });
        }
        if ownership
            .and_then(|o| o.get("since"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .is_empty()
        {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: "ownership metadata missing: ownership.since must record the version the adapter landed"
                    .to_string(),
            });
        }

        // T2 deprecation policy.
        if let Some(deprecated) = manifest.value.get("deprecated") {
            if deprecated
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty()
            {
                findings.push(AdapterFinding {
                    adapter: id.clone(),
                    severity: Severity::Error,
                    message:
                        "deprecation policy: deprecated.reason must say why the adapter is retired"
                            .to_string(),
                });
            }
            if deprecated
                .get("since")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .is_empty()
            {
                findings.push(AdapterFinding {
                    adapter: id.clone(),
                    severity: Severity::Error,
                    message: "deprecation policy: deprecated.since must record when the adapter was retired"
                        .to_string(),
                });
            }
            if let Some(successor) = deprecated.get("successor").and_then(Value::as_str) {
                if successor == id {
                    findings.push(AdapterFinding {
                        adapter: id.clone(),
                        severity: Severity::Error,
                        message: "deprecation policy: the successor cannot be the adapter itself"
                            .to_string(),
                    });
                } else if !ids.contains(&successor) {
                    findings.push(AdapterFinding {
                        adapter: id.clone(),
                        severity: Severity::Error,
                        message: format!("deprecation policy: unknown successor {successor:?}"),
                    });
                }
            }
        }

        // T1 CODEOWNERS per adapter: the PR must be review-routable.
        let repo_relative = format!("packages/adapters/src/adapters/{file_stem}.adapter.json");
        if !codeowners_covers(&owners_text, &repo_relative) {
            findings.push(AdapterFinding {
                adapter: id.clone(),
                severity: Severity::Error,
                message: "CODEOWNERS coverage missing: no ownership rule matches the adapter path"
                    .to_string(),
            });
        }
    }
    Ok(findings)
}

/// Renders the PR-bot pass/fail report (T1): one line per finding, the
/// adapter count and the verdict.
#[must_use]
pub fn render_report(findings: &[AdapterFinding], adapter_count: usize) -> String {
    let mut report = String::from("# Adapter conformance report\n\n");
    report.push_str(&format!(
        "Checked {adapter_count} adapter(s) against the M205 pipeline: fixture corpus, health canaries, ownership metadata, budgets and CODEOWNERS coverage.\n\n"
    ));
    if findings.is_empty() {
        report.push_str("No findings.\n\n");
    } else {
        for finding in findings {
            let severity = match finding.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            report.push_str(&format!(
                "- [{severity}] {}: {}\n",
                finding.adapter, finding.message
            ));
        }
        report.push('\n');
    }
    let failed = findings
        .iter()
        .any(|finding| finding.severity == Severity::Error);
    if failed {
        report.push_str("Verdict: FAIL\n");
    } else {
        report.push_str("Verdict: PASS\n");
    }
    report
}

/// Renders the public dashboard (T3): one deterministic row per adapter
/// (no timestamps — the `--check` drift gate compares bytes).
#[must_use]
pub fn render_dashboard(
    adapters_dir: &Path,
    fixtures_manifest: &Path,
    _codeowners: &Path,
) -> String {
    let fixtures_text = std::fs::read_to_string(fixtures_manifest).unwrap_or_default();
    let fixtures: Value = serde_json::from_str(&fixtures_text).unwrap_or(Value::Null);

    let mut files: Vec<PathBuf> = match std::fs::read_dir(adapters_dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().is_some_and(|ext| ext == "json")
                    && path.to_string_lossy().ends_with(".adapter.json")
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();

    let mut manifests = Vec::new();
    for path in &files {
        if let Ok(manifest) = read_manifest(path) {
            manifests.push(manifest);
        }
    }
    manifests.sort_by(|a, b| a.id.cmp(&b.id));

    let mut dashboard = String::from("# Adapter health dashboard\n\n");
    dashboard.push_str(
        "Generated by `cargo run -p xtask -- adapter-health` (M205 T3) — refreshed nightly by the canary workflow (A2). Status comes from the shipped manifests: `ok`, or `deprecated` with the recorded reason.\n\n",
    );
    dashboard.push_str(
        "| adapter | maintainer | status | canaries | fixture states | manifest bytes |\n",
    );
    dashboard.push_str("|---|---|---|---|---|---|\n");
    for manifest in &manifests {
        let maintainer = manifest
            .value
            .get("ownership")
            .and_then(|o| o.get("maintainer"))
            .and_then(Value::as_str)
            .unwrap_or("(unowned)");
        let deprecated = manifest.value.get("deprecated");
        let status = match deprecated {
            Some(info) => {
                let reason = info.get("reason").and_then(Value::as_str).unwrap_or("");
                let successor = info.get("successor").and_then(Value::as_str);
                match successor {
                    Some(successor) => format!("deprecated -> {successor} ({reason})"),
                    None => format!("deprecated ({reason})"),
                }
            }
            None => "ok".to_string(),
        };
        let canaries = manifest
            .value
            .get("health")
            .and_then(|health| health.get("checks"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let fixture_count = fixture_states(&fixtures, &manifest.id);
        dashboard.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            manifest.id, maintainer, status, canaries, fixture_count, manifest.bytes
        ));
    }
    dashboard
}

/// The `--check` drift gate (A2): `true` when the committed dashboard
/// differs from the freshly rendered one (or the file is missing).
#[must_use]
pub fn dashboard_is_stale(out_path: &Path, rendered: &str) -> bool {
    std::fs::read_to_string(out_path).map_or(true, |committed| committed != rendered)
}

/// The CLI entry: `adapter-conformance [--adapters-dir D]
/// [--fixtures-manifest F] [--codeowners C] [--report FILE]`.
///
/// # Errors
///
/// Unreadable gate inputs, or any error-severity finding (the non-zero
/// exit is what fails the CI job).
pub fn run_adapter_conformance_cli(args: &[String]) -> Result<()> {
    let mut adapters_dir = repo_root().join("packages/adapters/src/adapters");
    let mut fixtures_manifest = repo_root().join("packages/extension/tests/fixtures/manifest.json");
    let mut codeowners = repo_root().join(".github/CODEOWNERS");
    let mut report: Option<PathBuf> = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--adapters-dir" => {
                adapters_dir = PathBuf::from(rest.next().context("--adapters-dir needs a value")?);
            }
            "--fixtures-manifest" => {
                fixtures_manifest =
                    PathBuf::from(rest.next().context("--fixtures-manifest needs a value")?);
            }
            "--codeowners" => {
                codeowners = PathBuf::from(rest.next().context("--codeowners needs a value")?);
            }
            "--report" => {
                report = Some(PathBuf::from(
                    rest.next().context("--report needs a value")?,
                ));
            }
            other => bail!("unknown flag {other:?}"),
        }
    }

    let findings = validate_adapter_set(&adapters_dir, &fixtures_manifest, &codeowners)?;
    let count = match std::fs::read_dir(&adapters_dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.path().extension().is_some_and(|ext| ext == "json")
                    && entry.path().to_string_lossy().ends_with(".adapter.json")
            })
            .count(),
        Err(_) => 0,
    };
    let rendered = render_report(&findings, count);
    if let Some(report_path) = &report {
        std::fs::write(report_path, &rendered)
            .with_context(|| format!("writing {}", report_path.display()))?;
        println!("report written to {}", report_path.display());
    }
    print!("{rendered}");
    if findings.iter().any(|f| f.severity == Severity::Error) {
        bail!("adapter conformance failed");
    }
    Ok(())
}

/// The CLI entry: `adapter-health [--adapters-dir D] [--fixtures-manifest
/// F] [--codeowners C] [--out FILE] [--check]` — renders (and with
/// `--check`, drift-gates) the public dashboard.
///
/// # Errors
///
/// Unreadable gate inputs or a stale dashboard under `--check`.
pub fn run_adapter_health_cli(args: &[String]) -> Result<()> {
    let mut adapters_dir = repo_root().join("packages/adapters/src/adapters");
    let mut fixtures_manifest = repo_root().join("packages/extension/tests/fixtures/manifest.json");
    let mut codeowners = repo_root().join(".github/CODEOWNERS");
    let mut out = repo_root().join("docs/adapters/health.md");
    let mut check = false;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--adapters-dir" => {
                adapters_dir = PathBuf::from(rest.next().context("--adapters-dir needs a value")?);
            }
            "--fixtures-manifest" => {
                fixtures_manifest =
                    PathBuf::from(rest.next().context("--fixtures-manifest needs a value")?);
            }
            "--codeowners" => {
                codeowners = PathBuf::from(rest.next().context("--codeowners needs a value")?);
            }
            "--out" => {
                out = PathBuf::from(rest.next().context("--out needs a value")?);
            }
            "--check" => check = true,
            other => bail!("unknown flag {other:?}"),
        }
    }

    let rendered = render_dashboard(&adapters_dir, &fixtures_manifest, &codeowners);
    if check {
        if dashboard_is_stale(&out, &rendered) {
            bail!(
                "the committed dashboard {} is stale — run `cargo run -p xtask -- adapter-health` to refresh it",
                out.display()
            );
        }
        println!("dashboard {} is fresh", out.display());
        return Ok(());
    }
    std::fs::write(&out, &rendered).with_context(|| format!("writing {}", out.display()))?;
    println!("dashboard written to {}", out.display());
    Ok(())
}

/// The workspace root (the `docs_lint` convention).
fn repo_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map_or_else(|| manifest.clone(), Path::to_path_buf)
}
