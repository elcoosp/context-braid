//! The audit-package gate and builder (M161, `docs/milestones/M161.md`).
//!
//! - **T2** — "Assemble audit package: architecture docs, build
//!   instructions, SBOMs, previous findings (M0 table) with closure
//!   evidence, fuzz corpora, test accounts." `build_package` assembles the
//!   package from the real tree and fails closed when any input is
//!   missing; `findings-closure.csv` is the join of the M0 catalogue with
//!   the M32 re-audit verdicts, and a finding without a verdict is a
//!   build failure, never a dropped row.
//! - **T3** — "dependency review, and entitlement review": the entitlement
//!   review parses every committed `.entitlements` plist (XML comments
//!   stripped) and fails closed on a key `docs/security/entitlements.md`
//!   does not justify. The dependency review is the CI `supply-chain` job
//!   (cargo-deny/cargo-audit/pnpm audit/gitleaks, M4); the analyzer
//!   matrix records every leg's status with its command.
//! - **A2** — "Audit package builds from a clean checkout following its
//!   README": `check_audit_package` is the CI gate — it rebuilds the
//!   package, re-verifies it and pins the threat model's seam inventory.
//!
//! The seam is a plain library module in the `xtask` lib target (the
//! `docs_lint` convention): the verb in `main.rs`, the CI step and the
//! acceptance tests (`audit_package_tests.rs`) share one implementation.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// The threat model (M161 T1) — assembled by the same delivery that ships
/// this builder, pinned by [`verify_threat_model`].
pub const THREAT_MODEL: &str = "docs/security/threat-model.md";
/// The pre-audit pass report (M161 T3).
pub const AUDIT_PREP: &str = "docs/security/audit-prep.md";
/// The entitlement justification doc the review joins against (M21 A3).
pub const ENTITLEMENTS_DOC: &str = "docs/security/entitlements.md";
/// The M0 hardening catalogue (71 findings) the closure matrix joins.
pub const M0_CATALOGUE: &str = "docs/milestones/M0.md";
/// The M32 re-audit: the closure evidence the join requires per finding.
pub const M32_REAUDIT: &str = "docs/gate/m32-re-audit.md";

/// The committed entitlement plists the review parses (T3). The release
/// CLI/host set is the byte-pinned empty plist
/// (`crates/braid-cli/tests/release_signing.rs`), so the committed files
/// are the app and the Safari container pair.
pub const ENTITLEMENT_PLISTS: &[&str] = &[
    "apps/ContextBraid/ContextBraid/ContextBraid.entitlements",
    "safari-app/ContextBraid/ContextBraid.entitlements",
    "safari-app/ContextBraidExtension/ContextBraidExtension.entitlements",
];

/// The trust-boundary seam inventory (M161 T1): every component of the
/// data-flow diagram and the repo-relative code seams the threat model
/// cites for it. `verify_threat_model` fails closed when a path no longer
/// exists or the model stops citing it, so the document cannot rot away
/// from the code it describes.
pub const COMPONENT_SEAMS: &[(&str, &[&str])] = &[
    (
        "browser-extension",
        &[
            "packages/extension/entrypoints/background/index.ts",
            "packages/extension/src/core/extractor.ts",
        ],
    ),
    ("native-messaging-host", &["crates/braid-host/src/lib.rs"]),
    (
        "daemon-ipc",
        &[
            "crates/braid-daemon/src/server/connection.rs",
            "crates/braid-daemon/src/scopes.rs",
        ],
    ),
    (
        "store-cas-inspection",
        &[
            "crates/braid-store/src/cas.rs",
            "crates/braid-store/src/inspection.rs",
            "crates/braid-store/src/artifacts.rs",
        ],
    ),
    (
        "git-engine",
        &[
            "crates/braid-git/src/safe_ops.rs",
            "crates/braid-git/src/worktrees.rs",
            "crates/braid-git/src/sandbox.rs",
        ],
    ),
    (
        "forge-clients",
        &[
            "crates/braid-git/src/forge_http.rs",
            "crates/braid-git/src/vault.rs",
        ],
    ),
    (
        "drop-transports",
        &[
            "crates/braid-daemon/src/drop_auth.rs",
            "crates/braid-daemon/src/drop_ingestor.rs",
        ],
    ),
    (
        "relay",
        &[
            "crates/braid-relay/src/server.rs",
            "crates/braid-drop-relay/src/token.rs",
        ],
    ),
    (
        "cli-local-api-mcp",
        &[
            "crates/braid-cli/src/local_api.rs",
            "crates/braid-cli/src/mcp_server.rs",
            "crates/braid-cli/src/cli_events.rs",
        ],
    ),
    (
        "native-app",
        &[
            "apps/ContextBraid/ContextBraid/NotificationDeliveryService.swift",
            "apps/ContextBraid/ContextBraid/ContextBraidApp.swift",
            "crates/braid-daemon/src/app_group.rs",
        ],
    ),
    ("raycast", &["packages/raycast/src/lib/live.ts"]),
    (
        "plugins",
        &[
            "crates/braid-plugin-sdk/src/lib.rs",
            "crates/braid-daemon/src/plugins.rs",
        ],
    ),
    ("platform-ffi", &["crates/braid-platform/src/macos_impl.rs"]),
];

/// The immutable package inputs the builder copies under `inputs/` so an
/// auditor reads exactly the docs the tree shipped.
const INPUT_COPIES: &[(&str, &str)] = &[
    ("PRIVACY.md", "PRIVACY.md"),
    (ENTITLEMENTS_DOC, "entitlements.md"),
    ("docs/security/dependency-policy.md", "dependency-policy.md"),
    (
        "docs/security/artifact-pipeline-review.md",
        "artifact-pipeline-review.md",
    ),
    (M32_REAUDIT, "m32-re-audit.md"),
    (M0_CATALOGUE, "M0.md"),
    ("docs/usability/findings.toml", "usability-findings.toml"),
    ("docs/protocol/v2.md", "protocol-v2.md"),
    ("AGENTS.md", "AGENTS.md"),
];

/// One M0 catalogue row: the finding id and its severity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M0Finding {
    /// The `H-nnn` id (`docs/milestones/M0.md`).
    pub id: String,
    /// The severity cell (`S1`…`S4`, the M0 vocabulary).
    pub severity: String,
}

/// One M32 re-audit row: the finding id, the recorded disposition and the
/// verdict at that gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReauditRow {
    /// The `H-nnn` id (`docs/gate/m32-re-audit.md`).
    pub id: String,
    /// The disposition cell (which milestones own the full fix).
    pub disposition: String,
    /// The verdict cell (`closed — owner …` / `owned — …` / `owned-open: …`).
    pub verdict: String,
}

/// The closure verdict kind, classified from the re-audit text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictKind {
    /// Fully closed by the named owners.
    Closed,
    /// The M0 interim fix is verified; a full fix is owned by a later row.
    OwnedInterim,
    /// Open with an owning later milestone (the M32 gate tracks these).
    OwnedOpen,
}

/// One joined closure row (`findings-closure.csv`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosureRow {
    /// The `H-nnn` id.
    pub id: String,
    /// Severity from the M0 catalogue.
    pub severity: String,
    /// Disposition from the re-audit.
    pub disposition: String,
    /// Verdict kind classified from the re-audit text.
    pub kind: VerdictKind,
    /// The owning milestone ids extracted from the verdict.
    pub owners: Vec<String>,
    /// The verbatim re-audit verdict text.
    pub verdict: String,
}

/// One entitlement-review row: a key from a committed plist and whether
/// the entitlements doc justifies it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntitlementRow {
    /// Repo-relative plist path.
    pub file: String,
    /// The entitlement key (XML comments stripped first).
    pub key: String,
    /// The first `<string>` value the key carries (App Group ids).
    pub values: Vec<String>,
    /// `true` when `docs/security/entitlements.md` names the key.
    pub documented: bool,
}

/// One pre-audit analyzer leg: what runs, where it runs, and the command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalyzerLeg {
    /// The analyzer or review pass.
    pub name: String,
    /// The exact command an auditor (or CI) runs.
    pub command: String,
    /// `ran` (this build executed it) or `ci-owned` (the named job owns it).
    pub status: String,
    /// Where it runs (the CI job) or what this build produced.
    pub detail: String,
}

/// The machine-readable package summary (`report.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPackageReport {
    /// M0 findings carried by the closure matrix (the plan's 71).
    pub findings_total: usize,
    /// Findings fully closed.
    pub findings_closed: usize,
    /// Findings with a verified interim fix and a later owner.
    pub findings_owned_interim: usize,
    /// Findings open with an owning later milestone.
    pub findings_owned_open: usize,
    /// Owned-open findings at S1/S2 — the M32 gate bar (must be 0).
    pub s1s2_owned_open: usize,
    /// The libFuzzer target names the fuzz manifest lists.
    pub fuzz_targets: Vec<String>,
    /// The entitlement-review rows.
    pub entitlements: Vec<EntitlementRow>,
    /// The analyzer matrix (T3).
    pub analyzer_matrix: Vec<AnalyzerLeg>,
    /// Fully-cited seam-inventory components (the threat-model pin).
    pub seams_cited: usize,
    /// SHA-256 of `Cargo.lock` at build time (the SBOM manifest's input pin).
    pub cargo_lock_sha256: String,
}

///
/// # Errors
///
/// Fails when a row does not match the `|ID|Sev|Fix|` shape or the table is absent.
/// Parses the M0 findings catalogue (`| H-nnn | S# | fix |` rows).
pub fn parse_m0_findings(markdown: &str) -> Result<Vec<M0Finding>> {
    let mut findings = Vec::new();
    for line in markdown.lines() {
        let Some(first) = line.trim_start().strip_prefix("| H-") else {
            continue;
        };
        let cells: Vec<&str> = line.split('|').collect();
        // `| H-001 | S1 | fix |` splits into ["", " H-001 ", " S1 ", ...].
        if cells.len() < 4 {
            bail!("M0 catalogue row {first:?} does not have the |ID|Sev|Fix| shape");
        }
        let id = cells[1].trim().to_string();
        let severity = cells[2].trim().to_string();
        if !id.starts_with("H-") || !severity.starts_with('S') {
            bail!("M0 catalogue row {first:?} carries a non-finding shape");
        }
        findings.push(M0Finding { id, severity });
    }
    if findings.is_empty() {
        bail!("no M0 catalogue rows found — the table format drifted");
    }
    Ok(findings)
}

///
/// # Errors
///
/// Fails when a row does not match the five-column shape or the table is absent.
/// Parses the M32 re-audit table (`| H-nnn | Sev | Conf | disposition | verdict |`).
pub fn parse_reaudit_verdicts(markdown: &str) -> Result<Vec<ReauditRow>> {
    let mut rows = Vec::new();
    for line in markdown.lines() {
        if !line.trim_start().starts_with("| H-") {
            continue;
        }
        let cells: Vec<&str> = line.split('|').collect();
        if cells.len() < 6 {
            bail!("re-audit row {line:?} does not have the 5-column shape");
        }
        rows.push(ReauditRow {
            id: cells[1].trim().to_string(),
            disposition: cells[4].trim().to_string(),
            verdict: cells[5].trim().to_string(),
        });
    }
    if rows.is_empty() {
        bail!("no re-audit verdict rows found — the table format drifted");
    }
    Ok(rows)
}

/// Extracts the owning milestone ids from a verdict: the `M<n>` tokens
/// after the last `owner` word, or the first `M<n>` token when the verdict
/// names no explicit owner (`owned-open: M97(not-started)`).
fn owner_tokens(verdict: &str) -> Vec<String> {
    let segment = match verdict.rfind("owner") {
        Some(idx) => &verdict[idx..],
        None => verdict,
    };
    let tokens = milestone_tokens(segment);
    if tokens.is_empty() {
        milestone_tokens(verdict)
    } else {
        tokens
    }
}

/// Scans a string for `M` followed by digits (`M0`, `M130`, …).
fn milestone_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut idx = 0;
    while idx < chars.len() {
        if chars[idx] == 'M' && idx + 1 < chars.len() && chars[idx + 1].is_ascii_digit() {
            let start = idx;
            idx += 1;
            while idx < chars.len() && chars[idx].is_ascii_digit() {
                idx += 1;
            }
            tokens.push(chars[start..idx].iter().collect());
        } else {
            idx += 1;
        }
    }
    tokens
}

/// Classifies a re-audit verdict into the closure kind.
fn classify_verdict(verdict: &str) -> Result<VerdictKind> {
    if verdict.contains("owned-open") {
        Ok(VerdictKind::OwnedOpen)
    } else if verdict.contains("closed") {
        Ok(VerdictKind::Closed)
    } else if verdict.starts_with("owned") {
        Ok(VerdictKind::OwnedInterim)
    } else {
        bail!("unclassifiable re-audit verdict: {verdict:?}")
    }
}

///
/// # Errors
///
/// verdict text cannot be classified.
/// Fails naming the finding when a catalogue row has no re-audit verdict, or when a
/// Joins the M0 catalogue with the re-audit verdicts. Every catalogue row
/// must carry a verdict — a missing verdict is a failure naming the row
/// (closure evidence cannot silently drop findings).
pub fn join_closure(m0: &[M0Finding], reaudit: &[ReauditRow]) -> Result<Vec<ClosureRow>> {
    let mut rows = Vec::new();
    for finding in m0 {
        let Some(row) = reaudit.iter().find(|row| row.id == finding.id) else {
            bail!(
                "M0 finding {} has no M32 re-audit verdict — the closure evidence is incomplete",
                finding.id
            );
        };
        rows.push(ClosureRow {
            id: finding.id.clone(),
            severity: finding.severity.clone(),
            disposition: row.disposition.clone(),
            kind: classify_verdict(&row.verdict)?,
            owners: owner_tokens(&row.verdict),
            verdict: row.verdict.clone(),
        });
    }
    Ok(rows)
}

/// Strips XML comments (`<!-- … -->`) so prose inside a plist comment is
/// never mistaken for an entitlement key.
fn strip_xml_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Extracts `(key, values)` pairs from a comment-stripped plist: between
/// one `<key>` and the next, the `<string>` values (for arrays) are the
/// key's values.
fn plist_keys(stripped: &str) -> Vec<(String, Vec<String>)> {
    let mut keys = Vec::new();
    let mut rest = stripped;
    while let Some(start) = rest.find("<key>") {
        let after = &rest[start + 5..];
        let Some(end) = after.find("</key>") else {
            break;
        };
        let key = after[..end].trim().to_string();
        let tail = &after[end + 6..];
        let next_key = tail.find("<key>");
        let scope = next_key.map_or(tail, |idx| &tail[..idx]);
        let mut values = Vec::new();
        let mut scan = scope;
        while let Some(vs) = scan.find("<string>") {
            let after_v = &scan[vs + 8..];
            let Some(ve) = after_v.find("</string>") else {
                break;
            };
            values.push(after_v[..ve].trim().to_string());
            scan = &after_v[ve + 9..];
        }
        keys.push((key, values));
        rest = tail;
    }
    keys
}

///
/// # Errors
///
/// Fails when the entitlements doc or a committed plist cannot be read.
/// Reads `docs/security/entitlements.md` (or builds it from a fixture
/// layout) and reviews every committed plist key against it.
pub fn review_entitlements(root: &Path) -> Result<Vec<EntitlementRow>> {
    let doc = fs::read_to_string(root.join(ENTITLEMENTS_DOC))
        .with_context(|| format!("reading {ENTITLEMENTS_DOC}"))?;
    let mut rows = Vec::new();
    for rel in ENTITLEMENT_PLISTS {
        let raw = fs::read_to_string(root.join(rel))
            .with_context(|| format!("reading entitlement plist {rel}"))?;
        for (key, values) in plist_keys(&strip_xml_comments(&raw)) {
            rows.push(EntitlementRow {
                file: (*rel).to_string(),
                documented: doc.contains(&key),
                key,
                values,
            });
        }
    }
    Ok(rows)
}

///
/// # Errors
///
/// stops citing a seam.
/// Fails when a pinned section is missing, a seam path does not exist, or the model
/// Pins the threat model (M161 T1 + the machine-checkable half of A1):
/// the required sections exist and every [`COMPONENT_SEAMS`] path exists
/// in the tree and is cited by the document. Returns the number of
/// fully-cited components.
pub fn verify_threat_model(root: &Path) -> Result<usize> {
    let model = fs::read_to_string(root.join(THREAT_MODEL))
        .with_context(|| format!("reading {THREAT_MODEL}"))?;
    for marker in [
        "STRIDE",
        "LINDDUN",
        "## Asset inventory",
        "## Trust boundaries",
        "## High-risk",
    ] {
        if !model.contains(marker) {
            bail!("{THREAT_MODEL} is missing the {marker:?} section the gate pins");
        }
    }
    let mut cited = 0;
    for (component, seams) in COMPONENT_SEAMS {
        for seam in *seams {
            if !root.join(seam).exists() {
                bail!("threat-model seam {seam:?} (component {component:?}) does not exist");
            }
            if !model.contains(seam) {
                bail!("{THREAT_MODEL} stops citing {seam:?} (component {component:?})");
            }
        }
        cited += 1;
    }
    Ok(cited)
}

/// Enumerates the libFuzzer targets the fuzz manifest lists.
fn fuzz_targets(root: &Path) -> Result<Vec<String>> {
    let dir = root.join("fuzz/fuzz_targets");
    let mut targets = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(stem) = name.strip_suffix(".rs") {
            targets.push(stem.to_string());
        }
    }
    targets.sort();
    Ok(targets)
}

/// SHA-256 of `Cargo.lock`, hex-encoded (the SBOM manifest's input pin).
fn cargo_lock_digest(root: &Path) -> Result<String> {
    let bytes = fs::read(root.join("Cargo.lock")).context("reading Cargo.lock")?;
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(hex)
}

/// The analyzer matrix (T3): what this build ran and what CI owns. The
/// dependency-review legs are the M4 `supply-chain` job; the analyzers the
/// sandbox cannot run are wired into the nightly audit job this delivery
/// adds (`.github/workflows/nightly-audit.yml`).
fn analyzer_matrix() -> Vec<AnalyzerLeg> {
    vec![
        AnalyzerLeg {
            name: "entitlement review".to_string(),
            command: "cargo run -p xtask -- audit-package --check".to_string(),
            status: "ran".to_string(),
            detail: "this build: every committed plist key is justified by docs/security/entitlements.md".to_string(),
        },
        AnalyzerLeg {
            name: "findings closure join".to_string(),
            command: "cargo run -p xtask -- audit-package --check".to_string(),
            status: "ran".to_string(),
            detail: "this build: all 71 M0 findings joined to their M32 re-audit verdicts".to_string(),
        },
        AnalyzerLeg {
            name: "dependency review (cargo-deny + cargo-audit)".to_string(),
            command: "cargo deny check advisories bans licenses sources && cargo audit".to_string(),
            status: "ci-owned".to_string(),
            detail: "CI `supply-chain` job (M4 T1) + the pnpm audit gate with the expiry-dated allow-list".to_string(),
        },
        AnalyzerLeg {
            name: "cargo geiger (unsafe density)".to_string(),
            command: "cargo install --locked cargo-geiger && cargo geiger --workspace --all-targets".to_string(),
            status: "ci-owned".to_string(),
            detail: "nightly `audit-prep` job added by this delivery".to_string(),
        },
        AnalyzerLeg {
            name: "Semgrep".to_string(),
            command: "semgrep scan --config p/default --metrics=off".to_string(),
            status: "ci-owned".to_string(),
            detail: "nightly `audit-prep` job added by this delivery".to_string(),
        },
        AnalyzerLeg {
            name: "CodeQL".to_string(),
            command: "github/codeql-action analyze (javascript-typescript)".to_string(),
            status: "ci-owned".to_string(),
            detail: "nightly `audit-prep` job added by this delivery".to_string(),
        },
        AnalyzerLeg {
            name: "SBOM (CycloneDX)".to_string(),
            command: "cargo cyclonedx --all --format json; pnpm --filter ... sbom (see release.yml)".to_string(),
            status: "ci-owned".to_string(),
            detail: "the release workflow publishes both SBOMs next to the artifacts (M4 T3)".to_string(),
        },
    ]
}

/// CSV-quotes one field (the re-audit dispositions carry commas).
fn csv_field(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// The files every built package must carry (the A2 contract
/// `verify_package` enforces and the README lists).
fn expected_files() -> Vec<String> {
    let mut files = vec![
        "README.md".to_string(),
        "threat-model.md".to_string(),
        "audit-prep.md".to_string(),
        "findings-closure.csv".to_string(),
        "entitlement-review.csv".to_string(),
        "sbom-manifest.md".to_string(),
        "fuzzing-manifest.md".to_string(),
        "test-accounts.md".to_string(),
        "report.json".to_string(),
    ];
    files.extend(
        INPUT_COPIES
            .iter()
            .map(|(_, name)| format!("inputs/{name}")),
    );
    files.extend(
        ENTITLEMENT_PLISTS
            .iter()
            .map(|rel| format!("inputs/plists/{rel}")),
    );
    files
}

///
/// # Errors
///
/// or an unwritable output aborts the build with the offending item named.
/// Fails closed: a missing input, an undocumented entitlement key, an unjoined finding
/// Assembles the audit package into `out` from the tree at `root`
/// (M161 T2). Fails closed: a missing input, an undocumented entitlement
/// or an unjoined finding aborts the build with the offending item named.
pub fn build_package(root: &Path, out: &Path) -> Result<AuditPackageReport> {
    fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let pkg = |rel: &str| out.join(rel);

    // Every input must exist before anything is written (fail closed).
    let mut inputs = Vec::from(INPUT_COPIES);
    inputs.push((THREAT_MODEL, "threat-model.md"));
    inputs.push((AUDIT_PREP, "audit-prep.md"));
    inputs.push(("Cargo.lock", "inputs/Cargo.lock"));
    for (src, _) in &inputs {
        if !root.join(src).exists() {
            bail!("audit-package input {src} is missing from the tree");
        }
    }

    // T3 reviews — run before writing so a finding aborts the build.
    let entitlements = review_entitlements(root)?;
    for row in &entitlements {
        if !row.documented {
            bail!(
                "entitlement review: {} carries key {} which {} does not justify",
                row.file,
                row.key,
                ENTITLEMENTS_DOC
            );
        }
    }
    let m0 = parse_m0_findings(
        &fs::read_to_string(root.join(M0_CATALOGUE))
            .with_context(|| format!("reading {M0_CATALOGUE}"))?,
    )?;
    let reaudit = parse_reaudit_verdicts(
        &fs::read_to_string(root.join(M32_REAUDIT))
            .with_context(|| format!("reading {M32_REAUDIT}"))?,
    )?;
    let closure = join_closure(&m0, &reaudit)?;
    let seams_cited = verify_threat_model(root)?;

    // T1/T2 copies.
    for (src, dest) in &inputs {
        let data = fs::read_to_string(root.join(src)).with_context(|| format!("reading {src}"))?;
        let dest_path = if *dest == "inputs/Cargo.lock" {
            pkg("inputs/Cargo.lock")
        } else if dest.starts_with("threat-model") || dest.starts_with("audit-prep") {
            pkg(dest)
        } else {
            pkg(&format!("inputs/{dest}"))
        };
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&dest_path, data).with_context(|| format!("writing {}", dest_path.display()))?;
    }
    for rel in ENTITLEMENT_PLISTS {
        let data = fs::read_to_string(root.join(rel)).with_context(|| format!("reading {rel}"))?;
        let dest = pkg(&format!("inputs/plists/{rel}"));
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&dest, data).with_context(|| format!("writing {}", dest.display()))?;
    }

    // Generated evidence.
    let mut csv = String::from("id,severity,verdict_kind,owners,disposition,verdict\n");
    for row in &closure {
        let kind = format!("{:?}", row.kind);
        csv.push_str(&format!(
            "{},{},{},{},{},{}\n",
            row.id,
            row.severity,
            kind,
            csv_field(&row.owners.join(" ")),
            csv_field(&row.disposition),
            csv_field(&row.verdict),
        ));
    }
    fs::write(pkg("findings-closure.csv"), &csv).context("writing findings-closure.csv")?;

    let mut ent_csv = String::from("file,key,values,documented\n");
    for row in &entitlements {
        ent_csv.push_str(&format!(
            "{},{},{},{}\n",
            row.file,
            row.key,
            csv_field(&row.values.join(" ")),
            row.documented,
        ));
    }
    fs::write(pkg("entitlement-review.csv"), &ent_csv).context("writing entitlement-review.csv")?;

    let targets = fuzz_targets(root)?;
    let mut fuzz_manifest = String::from(
        "# Fuzz corpora (M161 T2)\n\nThe libFuzzer targets the `nightly-fuzz` workflow drives (M25 T3, \
         corpus cached per target under `fuzz/corpus/<target>`, seeds under `fuzz/seeds/`):\n\n",
    );
    for target in &targets {
        fuzz_manifest.push_str(&format!("- `{target}`\n"));
    }
    fuzz_manifest.push_str(
        "\nEvery PR merges with the proptest suites over the same entry points green; \
         the nightly job drives the long-run legs and uploads crash artifacts for triage.\n",
    );
    fs::write(pkg("fuzzing-manifest.md"), &fuzz_manifest).context("writing fuzzing-manifest.md")?;

    let lock_sha = cargo_lock_digest(root)?;
    let sbom = format!(
        "# SBOM manifest (M161 T2)\n\nThe two CycloneDX SBOMs are produced by the release workflow \
         (`.github/workflows/release.yml`, M4 T3): `cargo cyclonedx --all --format json` for the \
         Rust workspace and pnpm's native CycloneDX emitter for the npm workspace. Regenerate \
         locally with:\n\n```sh\ncargo install --locked cargo-cyclonedx\ncargo cyclonedx --all --format json\n```\n\n\
         `Cargo.lock` at package build time: SHA-256 `{lock_sha}` (copied under `inputs/Cargo.lock`).\n"
    );
    fs::write(pkg("sbom-manifest.md"), &sbom).context("writing sbom-manifest.md")?;

    let accounts = "# Test accounts (M161 T2)\n\nContextBraid is local-first with no cloud accounts \
        (PRIVACY.md), so the audit needs no account provisioning: every privileged surface is driven \
        through committed fakes and fixtures — the deterministic fake platform \
        (`crates/braid-platform/tests/fake_platform_scriptable.rs`), the fake daemon the extension \
        testkit serves (`packages/testkit`), the fixture stores the upgrade regressions rebuild \
        (`fixtures/v0_9_store_schema.sql` and the v0.5/v0.2 golden schemas), and the ASP reporters \
        the CLI-agent scenarios ride (`examples/asp/`). Forge and Drop endpoints are user-configured; \
        the audit uses the sandbox fixture transports only.\n";
    fs::write(pkg("test-accounts.md"), accounts).context("writing test-accounts.md")?;

    let report = AuditPackageReport {
        findings_total: closure.len(),
        findings_closed: closure
            .iter()
            .filter(|r| r.kind == VerdictKind::Closed)
            .count(),
        findings_owned_interim: closure
            .iter()
            .filter(|r| r.kind == VerdictKind::OwnedInterim)
            .count(),
        findings_owned_open: closure
            .iter()
            .filter(|r| r.kind == VerdictKind::OwnedOpen)
            .count(),
        s1s2_owned_open: closure
            .iter()
            .filter(|r| {
                r.kind == VerdictKind::OwnedOpen && (r.severity == "S1" || r.severity == "S2")
            })
            .count(),
        fuzz_targets: targets,
        entitlements,
        analyzer_matrix: analyzer_matrix(),
        seams_cited,
        cargo_lock_sha256: lock_sha,
    };
    let json = serde_json::to_string_pretty(&report).context("serializing report.json")?;
    fs::write(pkg("report.json"), json).context("writing report.json")?;

    let readme = package_readme(&report);
    fs::write(pkg("README.md"), readme).context("writing README.md")?;
    Ok(report)
}

/// The package README — the A2 contract ("builds from a clean checkout
/// following its README"): what the package carries and the exact
/// verification commands, in order.
fn package_readme(report: &AuditPackageReport) -> String {
    let mut readme = String::from(
        "# ContextBraid audit package (M161)\n\nAssembled by `cargo run -p xtask -- audit-package` \
         from the delivery tree. Every file below is either copied verbatim from the tree or \
         generated from it; nothing here is hand-maintained.\n\n## Contents\n\n",
    );
    for file in expected_files() {
        readme.push_str(&format!("- `{file}`\n"));
    }
    readme.push_str(
        "\n## Verify from a clean checkout\n\n```sh\ncargo fmt --all -- --check\n\
         cargo clippy --workspace --all-targets --all-features -- -D warnings -W pedantic\n\
         cargo test -p xtask --lib            # the audit-package acceptance tests\n\
         cargo run -p xtask -- audit-package --check   # rebuild + verify this package\n\
         cargo run -p xtask -- docs-lint\n```\n\nThe supply-chain legs (M4) and the analyzer \
         matrix run in CI (`supply-chain`, `audit-prep`); their commands are recorded in \
         `report.json` → `analyzer_matrix`.\n\n",
    );
    readme.push_str(&format!(
        "Closure summary: {} findings — {} closed, {} interim-owned, {} owned-open (S1/S2 open: {}). \
         Seam inventory: {} components cited. `Cargo.lock` SHA-256: `{}`.\n",
        report.findings_total,
        report.findings_closed,
        report.findings_owned_interim,
        report.findings_owned_open,
        report.s1s2_owned_open,
        report.seams_cited,
        report.cargo_lock_sha256,
    ));
    readme
}

///
/// # Errors
///
/// disagrees with the build report.
/// Fails naming the first missing file, or when `report.json` is missing, unparsable or
/// Verifies a built package against its own contract (A2): every expected
/// file exists and the embedded `report.json` matches the build's report.
pub fn verify_package(pkg: &Path, report: &AuditPackageReport) -> Result<()> {
    for file in expected_files() {
        if !pkg.join(&file).exists() {
            bail!("audit package is missing {file}");
        }
    }
    let stored: AuditPackageReport = serde_json::from_str(
        &fs::read_to_string(pkg.join("report.json")).context("reading report.json")?,
    )
    .context("parsing report.json")?;
    if stored != *report {
        bail!("report.json does not match the build report — the package is stale");
    }
    Ok(())
}

///
/// # Errors
///
/// components than the inventory carries.
/// Fails when the package does not build or verify, or when the threat model cites fewer
/// The `--check` gate (A2): rebuild the package into a scratch directory,
/// verify it, and pin the threat model. Returns the report so the CLI can
/// print the summary.
pub fn check_audit_package(root: &Path) -> Result<AuditPackageReport> {
    let scratch = tempfile::tempdir().context("creating the scratch package directory")?;
    let report = build_package(root, scratch.path())?;
    verify_package(scratch.path(), &report)?;
    let cited = verify_threat_model(root)?;
    if cited < COMPONENT_SEAMS.len() {
        bail!(
            "threat model cites {cited} of {} inventory components",
            COMPONENT_SEAMS.len()
        );
    }
    Ok(report)
}

///
/// # Errors
///
/// `build_package` reports.
/// Fails with the underlying gate error; `--out` fails closed on the same conditions
/// The `audit-package` verb: `--check` (the CI gate) or `--out <dir>`
/// (assemble a reviewable package).
pub fn run_audit_package_cli(args: &[String]) -> Result<()> {
    let Some(root) = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
    else {
        bail!("the xtask manifest has no parent directory");
    };
    if args.iter().any(|arg| arg == "--check") {
        let report = check_audit_package(&root)?;
        println!(
            "audit-package check ok: {} findings joined ({} closed, {} owned-open, S1/S2 open: {}), \
             {} entitlement keys reviewed, {} fuzz targets, {} seam components cited",
            report.findings_total,
            report.findings_closed,
            report.findings_owned_open,
            report.s1s2_owned_open,
            report.entitlements.len(),
            report.fuzz_targets.len(),
            report.seams_cited,
        );
        return Ok(());
    }
    let out = args
        .iter()
        .position(|arg| arg == "--out")
        .and_then(|idx| args.get(idx + 1))
        .map_or_else(|| root.join("audit-package"), PathBuf::from);
    let report = build_package(&root, &out)?;
    println!(
        "audit-package assembled at {}: {} files, {} findings joined, lock SHA-256 {}",
        out.display(),
        expected_files().len(),
        report.findings_total,
        report.cargo_lock_sha256,
    );
    Ok(())
}
