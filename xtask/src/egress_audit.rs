//! The M163 egress audit (`docs/milestones/M163.md` T2): the static
//! half of the INV-08 proof. The dynamic half is the network-namespace
//! egress test (`crates/braid-daemon/tests/egress.rs`); this gate keeps
//! the static surface honest between runs — every network-capable module
//! must sit on the allow-list with a rationale that maps to a PRIVACY.md
//! destination, and the data inventory's code citations must resolve.
//!
//! Plan contract pinned here (quoted for plan-fidelity):
//! > **T2.** "Egress test: run the full e2e suite under a network sandbox
//! > and assert only user-configured forge/drop hosts are contacted; add
//! > this as a CI test."

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The network-capable seam allow-list: file prefixes under `crates/`
/// allowed to touch the network APIs, each with the PRIVACY.md destination
/// it serves (INV-08: user-configured forges/drop endpoints, the opt-in
/// registry fetch, the updater feed, the paired-host sync, the self-hosted
/// relay).
const ALLOWED_SEAMS: &[(&str, &str)] = &[
    (
        "crates/braid-daemon/src/drop_transport/",
        "user-configured drop transport",
    ),
    (
        "crates/braid-daemon/src/drop_inbox.rs",
        "user-configured drop transport",
    ),
    (
        "crates/braid-daemon/src/drop_upload.rs",
        "user-configured drop transport",
    ),
    (
        "crates/braid-daemon/src/drop_relay.rs",
        "user-configured drop transport",
    ),
    (
        "crates/braid-daemon/src/zip_fetch.rs",
        "consent-gated registry-host artifact fetch",
    ),
    (
        "crates/braid-daemon/src/download.rs",
        "the consent-gated download manager",
    ),
    (
        "crates/braid-daemon/src/macsync/",
        "the user-paired multi-Mac sync (M207)",
    ),
    (
        "crates/braid-cli/src/installer/",
        "the signed updater feed (M22)",
    ),
    (
        "crates/braid-cli/src/cli_drop.rs",
        "user-configured drop transport",
    ),
    (
        "crates/braid-cli/src/registry_cmd.rs",
        "opt-in adapter-registry fetch (M204)",
    ),
    (
        "crates/braid-git/src/forge",
        "forge hosts from the user's remotes (M73-M88)",
    ),
    (
        "crates/braid-git/src/issue_connectors.rs",
        "user-configured issue connectors (M80)",
    ),
    (
        "crates/braid-git/src/vault.rs",
        "credential vault transport (M74)",
    ),
    (
        "crates/braid-drop-relay/src/",
        "the self-hosted relay binary (M138)",
    ),
    (
        "crates/braid-relay/src/",
        "the relay's shared protocol types",
    ),
    (
        "crates/braid-daemon/src/mcp_bridge.rs",
        "the user-configured MCP client bridge (M197)",
    ),
    (
        "crates/braid-git/src/device_flow.rs",
        "the forge OAuth device flow (M74, user-initiated)",
    ),
    (
        "crates/braid-plugin-sdk/",
        "the plugin SDK's stdio contract (no TCP; the net APIs are the host's allow-list surface)",
    ),
];

/// The network API markers a source file must never touch off-list.
const NETWORK_MARKERS: &[&str] = &[
    "reqwest",
    "TcpStream",
    "TcpListener",
    "UdpSocket",
    "tungstenite",
];

/// Runs the audit. `--inventory` checks the data inventory's code
/// citations; the default mode scans the workspace for network-capable
/// modules off the allow-list.
///
/// # Errors
///
/// [`anyhow::Error`] for IO failures; violations exit non-zero through
/// the CLI wrapper.
pub fn run_egress_audit(args: &[String]) -> Result<()> {
    let root = crate::repo_root();
    let inventory_only = args.iter().any(|arg| arg == "--inventory");
    let mut violations: Vec<String> = Vec::new();
    if inventory_only {
        audit_inventory(&root, &mut violations)?;
    } else {
        audit_seams(&root, &mut violations)?;
    }
    if violations.is_empty() {
        if inventory_only {
            println!("egress-audit: the data inventory's citations all resolve");
        } else {
            println!("egress-audit: every network seam is on the INV-08 allow-list");
        }
        return Ok(());
    }
    eprintln!("egress-audit violations:");
    for violation in &violations {
        eprintln!("  {violation}");
    }
    std::process::exit(1);
}

/// Every network-touching source file must sit on the allow-list.
fn audit_seams(root: &Path, violations: &mut Vec<String>) -> Result<()> {
    for crate_dir in crate_source_dirs(root)? {
        for entry in walk_rs(&crate_dir.join("src"))? {
            let source = std::fs::read_to_string(&entry).unwrap_or_default();
            if !NETWORK_MARKERS.iter().any(|marker| source.contains(marker)) {
                continue;
            }
            let rel = entry
                .strip_prefix(root)
                .context("relative seam path")?
                .to_string_lossy()
                .into_owned();
            let allowed = ALLOWED_SEAMS
                .iter()
                .any(|(prefix, _)| rel.starts_with(prefix));
            if !allowed {
                violations.push(format!(
                    "{rel} touches the network APIs but is not on the INV-08 allow-list —                      add it with a destination rationale or move the seam"
                ));
            }
        }
    }
    Ok(())
}

/// The inventory gate: every `crates/...` citation must exist, PRIVACY.md
/// must link the inventory, and the egress test file must exist.
fn audit_inventory(root: &Path, violations: &mut Vec<String>) -> Result<()> {
    let inventory = root.join("docs/privacy/data-inventory.md");
    let body = std::fs::read_to_string(&inventory)
        .with_context(|| "reading the data inventory".to_string())?;
    for line in body.lines() {
        for (needle, _) in line.match_indices("crates/") {
            let rest = &line[needle..];
            let end = char_indices_end(rest);
            let path = &rest[..end];
            if !root.join(path).exists() {
                violations.push(format!("the inventory cites {path}, which does not exist"));
            }
        }
    }
    let privacy = std::fs::read_to_string(root.join("PRIVACY.md"))
        .with_context(|| "reading PRIVACY.md".to_string())?;
    if !privacy.contains("docs/privacy/data-inventory.md") {
        violations.push("PRIVACY.md must link the data inventory".to_string());
    }
    if !root.join("crates/braid-daemon/tests/egress.rs").exists() {
        violations.push("the egress proof file is missing".to_string());
    }
    Ok(())
}

fn char_indices_end(rest: &str) -> usize {
    rest.find([')', '|', '`', ' ', ',']).unwrap_or(rest.len())
}

fn crate_source_dirs(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).context("listing crates")? {
        let entry = entry.context("crate entry")?;
        let src = entry.path().join("src");
        if src.is_dir() {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

fn walk_rs(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in std::fs::read_dir(&current).context("walking sources")? {
            let entry = entry.context("source entry")?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    Ok(files)
}
