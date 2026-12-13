//! The M203 conformance + dev-mode engine (`docs/milestones/M203.md`
//! T1/A2): drives a real plugin child through the M202 host protocol
//! and gates `braid plugin test` / `braid plugin dev` on the result.
//!
//! > **T1.** ... hot-reload dev mode, local testing against fake
//! > platforms and fixtures.
//! > **A2.** `braid plugin test` runs conformance and security
//! > linting.
//!
//! The conformance checks reuse the daemon's own transport
//! ([`StdioPluginTransport`](braid_daemon::plugins::StdioPluginTransport)),
//! so what `plugin test` exercises is byte-for-byte what the daemon
//! speaks: the T4 handshake (the reply must advertise the negotiated
//! protocol version), one declared `action.invoke` round trip, and the
//! unknown-method error shape. Dev mode (T1) re-runs the same gate on
//! every source change — the hot-reload loop is a bounded mtime poll,
//! never an unbounded watcher thread.

use crate::plugin_cmd::{LintSeverity, lint_manifest};
use anyhow::{Result, anyhow};
use braid_daemon::plugins::{PluginTransport, StdioPluginTransport};
use braid_model::plugins::{PLUGIN_API_VERSION, PluginManifest};
use serde_json::json;
use std::path::{Path, PathBuf};

/// One conformance check outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceCheck {
    /// The stable check name (printed by `plugin test`).
    pub name: &'static str,
    /// Whether the check passed.
    pub passed: bool,
    /// The failure detail (empty on success).
    pub detail: String,
}

/// The bundled conformance reply the checks send as the action
/// argument.
const CONFORMANCE_ARG: &str = "{\"text\":\"conformance\"}";

/// Loads and validates the plugin manifest from `dir` (T1: the local
/// testing entry point).
///
/// # Errors
///
/// Missing/unreadable manifest or schema violations.
pub fn load_manifest(dir: &Path) -> Result<PluginManifest> {
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|err| {
        anyhow!(
            "reading {}: {err} (run `braid plugin new` first)",
            path.display()
        )
    })?;
    let manifest: PluginManifest = serde_json::from_str(&text)
        .map_err(|err| anyhow!("{} is not a valid manifest: {err}", path.display()))?;
    Ok(manifest)
}

/// Runs the full `plugin test` gate over `dir`: manifest schema, the
/// security lint (A2), then the conformance drive against the real
/// child. `skip_build` skips the missing-artefact guard (for
/// script-based plugins there is nothing to build).
///
/// # Errors
///
/// I/O failures.
pub fn test_plugin(
    dir: &Path,
    skip_build: bool,
) -> Result<(
    bool,
    Vec<ConformanceCheck>,
    Vec<crate::plugin_cmd::LintFinding>,
)> {
    let manifest = load_manifest(dir)?;
    let findings = lint_manifest(&manifest);
    let schema_failed = findings.iter().any(|f| f.severity == LintSeverity::Error);

    // The entry artefact must exist before the child can be driven
    // (the Rust template's build step produces it).
    if !skip_build && !Path::new(&manifest.entry.command).exists() {
        return Ok((
            false,
            vec![ConformanceCheck {
                name: "entry_artifact",
                passed: false,
                detail: format!(
                    "{} does not exist yet — build the plugin first (see its README)",
                    manifest.entry.command
                ),
            }],
            findings,
        ));
    }
    if schema_failed {
        return Ok((
            false,
            vec![ConformanceCheck {
                name: "manifest_schema",
                passed: false,
                detail: "the manifest failed the schema/security lint (see the lint lines)"
                    .to_string(),
            }],
            findings,
        ));
    }

    let checks = run_conformance(&manifest);
    let ok = checks.iter().all(|check| check.passed);
    Ok((ok, checks, findings))
}

/// Drives the three conformance checks against the real child (T2's
/// conformance suite, and the oracle `plugin dev` re-runs).
#[must_use]
pub fn run_conformance(manifest: &PluginManifest) -> Vec<ConformanceCheck> {
    let transport = StdioPluginTransport::new(manifest);

    // 1. T4 handshake: the child must advertise the negotiated protocol
    //    version in its `initialize` reply.
    let initialize = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": PLUGIN_API_VERSION, "clientInfo": { "name": "braid-plugin-test", "version": env!("CARGO_PKG_VERSION") } },
    })
    .to_string();
    let handshake = transport.transact(std::slice::from_ref(&initialize));
    let (handshake_ok, handshake_detail) = match handshake {
        Err(err) => (
            false,
            format!("the handshake exchange failed: {}", transport_error(&err)),
        ),
        Ok(replies) => match replies.first() {
            None => (false, "the child returned no handshake reply".to_string()),
            Some(line) => match serde_json::from_str::<serde_json::Value>(line) {
                Err(err) => (false, format!("the handshake reply is not JSON: {err}")),
                Ok(value) => {
                    let version = value
                        .get("result")
                        .and_then(|result| result.get("protocolVersion"))
                        .and_then(serde_json::Value::as_u64);
                    match version {
                        Some(v) if v == u64::from(PLUGIN_API_VERSION) => (true, String::new()),
                        other => (
                            false,
                            format!(
                                "the child advertised protocolVersion {other:?}, the host speaks {PLUGIN_API_VERSION}"
                            ),
                        ),
                    }
                }
            },
        },
    };

    // 2. One declared `action.invoke` round trip: the reply must carry
    //    a result (any handler value — the conformance suite pins the
    //    protocol, not the plugin's business logic).
    let action_line = json!({
        "jsonrpc": "2.0", "id": 2, "method": "action.invoke",
        "params": { "action": first_declared_action(manifest), "arg": CONFORMANCE_ARG }
    })
    .to_string();
    let action = transport.transact(&[initialize.clone(), action_line]);
    let (action_ok, action_detail) = match action {
        Err(err) => (
            false,
            format!("the action exchange failed: {}", transport_error(&err)),
        ),
        Ok(replies) => match replies.get(1) {
            None => (false, "the child returned no action reply".to_string()),
            Some(line) => match serde_json::from_str::<serde_json::Value>(line) {
                Err(err) => (false, format!("the action reply is not JSON: {err}")),
                Ok(value) => {
                    if value.get("result").is_some() {
                        (true, String::new())
                    } else {
                        (
                            false,
                            format!("the action reply carries an error, not a result: {line}"),
                        )
                    }
                }
            },
        },
    };

    // 3. The unknown-method error shape: an undeclared method must
    //    answer a JSON-RPC error (never a success, never a crash).
    let bogus = json!({
        "jsonrpc": "2.0", "id": 3, "method": "definitely_not_a_method", "params": {}
    })
    .to_string();
    let unknown = transport.transact(&[initialize.clone(), bogus]);
    let (unknown_ok, unknown_detail) = match unknown {
        Err(err) => (
            false,
            format!(
                "the unknown-method exchange failed: {}",
                transport_error(&err)
            ),
        ),
        Ok(replies) => match replies.get(1) {
            None => (false, "the child returned no error reply".to_string()),
            Some(line) => {
                if line.contains("\"error\"") {
                    (true, String::new())
                } else {
                    (
                        false,
                        format!("an unknown method must answer an error reply, got {line}"),
                    )
                }
            }
        },
    };

    vec![
        ConformanceCheck {
            name: "handshake_version",
            passed: handshake_ok,
            detail: handshake_detail,
        },
        ConformanceCheck {
            name: "action_invoke",
            passed: action_ok,
            detail: action_detail,
        },
        ConformanceCheck {
            name: "unknown_method",
            passed: unknown_ok,
            detail: unknown_detail,
        },
    ]
}

/// The first declared action (the conformance probe target); an empty
/// string when the manifest declares none (the check then fails at the
/// transport with the child's own error reply — also conformance).
fn first_declared_action(manifest: &PluginManifest) -> String {
    manifest
        .capabilities
        .actions
        .iter()
        .next()
        .cloned()
        .unwrap_or_default()
}

/// The stable transport error token (the check details speak the same
/// vocabulary as the daemon's decisions).
fn transport_error(err: &braid_daemon::plugins::PluginTransportError) -> String {
    use braid_daemon::plugins::PluginTransportError as E;
    match err {
        E::Timeout => "timeout".to_string(),
        E::ChildCrashed { code } => format!("crashed ({code})"),
        E::Protocol(detail) => format!("protocol: {detail}"),
        E::OutputLimit { limit } => format!("output limit ({limit} bytes)"),
        E::Transport(detail) => format!("transport: {detail}"),
    }
}

/// The dev loop (T1): one conformance run, or — with `watch` — a
/// bounded mtime-poll loop that re-runs the gate whenever a file under
/// `dir` changes. Returns whether the LAST run passed.
///
/// # Errors
///
/// I/O failures (the conformance outcome itself is the bool).
pub fn dev_run(dir: &Path, watch: bool, max_restarts: usize) -> Result<bool> {
    let (ok, checks, _findings) = test_plugin(dir, false)?;
    print_checks(&checks);
    if !watch {
        return Ok(ok);
    }
    // Hot-reload: bounded by `max_restarts` (INV-13) and a fixed poll
    // interval — no watcher thread, no unbounded loop.
    let mut last_stamp = dir_stamp(dir);
    let mut restarts = 0_usize;
    while restarts < max_restarts {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let stamp = dir_stamp(dir);
        if stamp != last_stamp {
            last_stamp = stamp;
            restarts += 1;
            println!("dev: change detected — re-running the conformance gate");
            let (ok_now, checks_now, _) = test_plugin(dir, false)?;
            print_checks(&checks_now);
            if !ok_now {
                return Ok(false);
            }
        }
    }
    Ok(ok)
}

/// Prints the checks in the `plugin test` format (shared by dev).
fn print_checks(checks: &[ConformanceCheck]) {
    for check in checks {
        println!(
            "[{}] {}{}",
            if check.passed { "pass" } else { "FAIL" },
            check.name,
            if check.detail.is_empty() {
                String::new()
            } else {
                format!(" — {}", check.detail)
            }
        );
    }
}

/// The directory's change stamp (the newest mtime + file count — good
/// enough for the dev loop; never a filesystem watcher).
fn dir_stamp(dir: &Path) -> (u64, usize) {
    let mut newest = 0_u64;
    let mut count = 0_usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name == "target" || name == ".git" {
                    continue;
                }
                stack.push(path);
            } else {
                count += 1;
                if let Ok(meta) = entry.metadata()
                    && let Ok(modified) = meta.modified()
                    && let Ok(elapsed) = modified.duration_since(std::time::UNIX_EPOCH)
                {
                    newest = newest.max(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
                }
            }
        }
    }
    (newest, count)
}

/// Convenience for the tests/guide: the plugin directory layout the
/// scaffold produced (used by `test` to find the manifest).
#[must_use]
pub fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("manifest.json")
}
