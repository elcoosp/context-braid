//! `xtask` — codegen for the schema-first protocol pipeline (M6 T1/T3).
//!
//! `cargo run -p xtask -- codegen` regenerates:
//! - `schema/protocol.v2.json` (schemars projection of `braid-proto::v2` + the
//!   domain payloads it carries), and
//! - `packages/client/src/generated/schema-version.ts` (the schema content
//!   hash the TS drift test compares against),
//!
//! `cargo run -p xtask -- codegen --check` regenerates in memory and fails
//! with exit code 1 when either file is stale — the M6 A1 CI gate: changing a
//! Rust protocol type without regenerating fails CI.

use anyhow::{Context, Result, bail};
use braid_proto::v2::{
    ConfigSetParams, ConfigSetResult, DashboardPayload, DashboardSubscribeParams,
    DashboardSubscribeResult, Envelope, FocusCommand, ProtocolError, RepoMuteParams,
    RepoMuteResult, RepoOpenParams, RepoSetRootParams, SessionCapabilities, SessionOpenParams,
    SessionPingResult, TabFocusEvent, TabFocusParams, TabSyncParams, TabSyncResult,
};
use schemars::schema_for;
use std::path::{Path, PathBuf};

/// Every type in the emitted schema, in stable order.
const TYPES: &[(&str, &str)] = &[
    ("Envelope", "Envelope"),
    ("EnvelopeKind", "EnvelopeKind"),
    ("ProtocolError", "ProtocolError"),
    ("ClientRole", "ClientRole"),
    ("SessionOpenParams", "SessionOpenParams"),
    ("SessionCapabilities", "SessionCapabilities"),
    ("SessionPingResult", "SessionPingResult"),
    ("TabSyncParams", "TabSyncParams"),
    ("TabSyncResult", "TabSyncResult"),
    ("TabFocusParams", "TabFocusParams"),
    ("TabFocusEvent", "TabFocusEvent"),
    ("FocusCommand", "FocusCommand"),
    ("DashboardPayload", "DashboardPayload"),
    ("DashboardSubscribeParams", "DashboardSubscribeParams"),
    ("DashboardSubscribeResult", "DashboardSubscribeResult"),
    ("RepoOpenParams", "RepoOpenParams"),
    ("RepoMuteParams", "RepoMuteParams"),
    ("RepoMuteResult", "RepoMuteResult"),
    ("RepoSetRootParams", "RepoSetRootParams"),
    ("ConfigSetParams", "ConfigSetParams"),
    ("ConfigSetResult", "ConfigSetResult"),
];

fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in data {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn schema_body() -> Result<String> {
    let mut types = serde_json::Map::new();
    types.insert(
        "Envelope".into(),
        serde_json::to_value(schema_for!(Envelope))?,
    );
    types.insert(
        "EnvelopeKind".into(),
        serde_json::to_value(schema_for!(braid_proto::v2::EnvelopeKind))?,
    );
    types.insert(
        "ProtocolError".into(),
        serde_json::to_value(schema_for!(ProtocolError))?,
    );
    types.insert(
        "ClientRole".into(),
        serde_json::to_value(schema_for!(braid_proto::v2::ClientRole))?,
    );
    types.insert(
        "SessionOpenParams".into(),
        serde_json::to_value(schema_for!(SessionOpenParams))?,
    );
    types.insert(
        "SessionCapabilities".into(),
        serde_json::to_value(schema_for!(SessionCapabilities))?,
    );
    types.insert(
        "SessionPingResult".into(),
        serde_json::to_value(schema_for!(SessionPingResult))?,
    );
    types.insert(
        "TabSyncParams".into(),
        serde_json::to_value(schema_for!(TabSyncParams))?,
    );
    types.insert(
        "TabSyncResult".into(),
        serde_json::to_value(schema_for!(TabSyncResult))?,
    );
    types.insert(
        "TabFocusParams".into(),
        serde_json::to_value(schema_for!(TabFocusParams))?,
    );
    types.insert(
        "TabFocusEvent".into(),
        serde_json::to_value(schema_for!(TabFocusEvent))?,
    );
    types.insert(
        "FocusCommand".into(),
        serde_json::to_value(schema_for!(FocusCommand))?,
    );
    types.insert(
        "DashboardPayload".into(),
        serde_json::to_value(schema_for!(DashboardPayload))?,
    );
    types.insert(
        "DashboardSubscribeParams".into(),
        serde_json::to_value(schema_for!(DashboardSubscribeParams))?,
    );
    types.insert(
        "DashboardSubscribeResult".into(),
        serde_json::to_value(schema_for!(DashboardSubscribeResult))?,
    );
    types.insert(
        "RepoOpenParams".into(),
        serde_json::to_value(schema_for!(RepoOpenParams))?,
    );
    types.insert(
        "RepoMuteParams".into(),
        serde_json::to_value(schema_for!(RepoMuteParams))?,
    );
    types.insert(
        "RepoMuteResult".into(),
        serde_json::to_value(schema_for!(RepoMuteResult))?,
    );
    types.insert(
        "RepoSetRootParams".into(),
        serde_json::to_value(schema_for!(RepoSetRootParams))?,
    );
    types.insert(
        "ConfigSetParams".into(),
        serde_json::to_value(schema_for!(ConfigSetParams))?,
    );
    types.insert(
        "ConfigSetResult".into(),
        serde_json::to_value(schema_for!(ConfigSetResult))?,
    );

    let meta = serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ContextBraid IPC protocol v2",
        "source": "crates/braid-proto/src/v2.rs (schemars projection, M6 T1)",
        "spec": "docs/protocol/v2.md",
        "version": env!("CARGO_PKG_VERSION"),
        "domain_types": ["ProjectWorkspace", "TabContextPayload", "MergedPr", "WindowBounds", "AgentStatus"],
        "types": types,
    });
    let _ = TYPES;
    serde_json::to_string_pretty(&meta)
        .map(|s| format!("{s}\n"))
        .context("schema serialization")
}

fn version_ts(schema_json: &str) -> String {
    let hash = format!("{:016x}", fnv1a64(schema_json.as_bytes()));
    format!(
        "// Generated by `cargo run -p xtask -- codegen` — do not edit.\n\
         // M6 A1 drift check: tests/client/drift.test.ts compares this hash\n\
         // against the on-disk schema/protocol.v2.json content.\n\
         export const PROTOCOL_SCHEMA_HASH = \"{hash}\";\n\
         export const PROTOCOL_SCHEMA_VERSION = \"{version}\";\n",
        hash = hash,
        version = env!("CARGO_PKG_VERSION")
    )
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn main() -> Result<()> {
    let check = std::env::args().any(|a| a == "--check");
    let root = repo_root();
    let schema_path = root.join("schema/protocol.v2.json");
    let version_path = root.join("packages/client/src/generated/schema-version.ts");

    let body = schema_body()?;
    let version_ts = version_ts(&body);

    if check {
        let mut drifted = Vec::new();
        for (path, expected) in [
            (&schema_path, body.as_str()),
            (&version_path, version_ts.as_str()),
        ] {
            match std::fs::read_to_string(path) {
                Ok(actual) if actual == expected => {}
                Ok(_) => drifted.push(path.display().to_string()),
                Err(err) => {
                    bail!("missing generated file {}: {err}", path.display());
                }
            }
        }
        if !drifted.is_empty() {
            eprintln!(
                "codegen drift detected (M6 A1) — regenerate with `cargo run -p xtask -- codegen`:"
            );
            for path in &drifted {
                eprintln!("  stale: {path}");
            }
            std::process::exit(1);
        }
        println!("codegen check ok: schema and client version marker are current");
        return Ok(());
    }

    if let Some(parent) = schema_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&schema_path, &body)
        .with_context(|| format!("writing {}", schema_path.display()))?;
    if let Some(parent) = version_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&version_path, &version_ts)
        .with_context(|| format!("writing {}", version_path.display()))?;
    println!(
        "generated {} and {}",
        schema_path.display(),
        version_path.display()
    );
    Ok(())
}
