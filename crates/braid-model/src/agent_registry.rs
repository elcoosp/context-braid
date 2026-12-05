//! Agent signature database (M53 T2, `docs/milestones/M53.md`): the YAML
//! "registry" mapping process traces — executable names, argv patterns,
//! node/python wrapper detection — to the CLI agents the roadmap tracks,
//! plus the `process.agent.started/stopped` domain events (T3) those traces
//! feed.
//!
//! The database is *data* (mirrors the adapter stance, ADR 0010): patterns
//! ship with the binary via `include_str!`, matching happens at poll time,
//! and observed process arguments are never stored anywhere (M53 A2
//! privacy). Parsing uses the maintained `serde-yaml-ng` fork so the M4
//! unmaintained-advisory review signal stays quiet.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::OnceLock;
use tracing::error;

/// The embedded signature database (T2: "YAML in the registry").
pub const BUILTIN_SIGNATURES_YAML: &str = include_str!("../data/agent-signatures.yaml");

/// The schema marker every signature database must carry.
pub const SIGNATURE_SCHEMA: &str = "context-braid/agent-signatures";

/// On-disk shape of a signature database file (camelCase YAML keys).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSignatureFile {
    schema: String,
    schema_version: u32,
    signatures: Vec<AgentSignature>,
}

/// One agent signature: how to recognize one CLI agent from its process.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentSignature {
    /// Stable agent id (`claude-code`, `aider`, …) used in events and rules.
    pub id: String,
    /// Human-readable product name.
    pub display: String,
    /// Executable basenames that identify the agent directly.
    pub exe_names: Vec<String>,
    /// Runtime executables the agent may run under (wrapper detection).
    #[serde(default)]
    pub wrapped_by: Vec<String>,
    /// argv substrings that identify the agent under a wrapper runtime.
    #[serde(default)]
    pub argv_contains: Vec<String>,
}

/// The parsed signature registry: schema marker, version and signatures.
#[derive(Debug, Clone)]
pub struct AgentSignatureRegistry {
    /// Schema marker (always [`SIGNATURE_SCHEMA`]).
    pub schema: String,
    /// Database format version (currently `1`).
    pub schema_version: u32,
    /// The signatures, in declaration order.
    pub signatures: Vec<AgentSignature>,
}

impl AgentSignatureRegistry {
    /// The database compiled into the binary. Parsing errors cannot happen
    /// for the committed file (a unit test pins it); if they ever did, the
    /// registry degrades to empty and logs instead of panicking (workspace
    /// lints deny `unwrap`/`expect`).
    #[must_use]
    pub fn builtin() -> &'static Self {
        static BUILTIN: OnceLock<AgentSignatureRegistry> = OnceLock::new();
        BUILTIN.get_or_init(|| {
            Self::from_yaml_str(BUILTIN_SIGNATURES_YAML).unwrap_or_else(|err| {
                error!(error = %err, "builtin agent signature database failed to parse");
                Self {
                    schema: String::from(SIGNATURE_SCHEMA),
                    schema_version: 1,
                    signatures: Vec::new(),
                }
            })
        })
    }

    /// Parses and validates a signature database (custom registries, tests).
    ///
    /// # Errors
    ///
    /// Returns an error when the YAML is malformed, the schema marker or
    /// version is unknown, the signature list is empty, or ids are not
    /// unique kebab-case strings.
    pub fn from_yaml_str(yaml: &str) -> Result<Self> {
        let file: AgentSignatureFile = serde_yaml_ng::from_str(yaml)
            .map_err(|err| anyhow::anyhow!("agent signature YAML is malformed: {err}"))?;
        if file.schema != SIGNATURE_SCHEMA {
            bail!(
                "unknown schema marker {:?}; expected {:?}",
                file.schema,
                SIGNATURE_SCHEMA
            );
        }
        if file.schema_version != 1 {
            bail!(
                "unsupported schemaVersion {}; expected 1",
                file.schema_version
            );
        }
        if file.signatures.is_empty() {
            bail!("signature database must carry at least one signature");
        }
        let mut seen = std::collections::HashSet::new();
        for signature in &file.signatures {
            let kebab = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
            if signature.id.is_empty()
                || !signature.id.chars().all(kebab)
                || !seen.insert(signature.id.clone())
            {
                bail!(
                    "signature ids must be unique kebab-case strings, got {:?}",
                    signature.id
                );
            }
        }
        Ok(Self {
            schema: file.schema,
            schema_version: file.schema_version,
            signatures: file.signatures,
        })
    }

    /// Matches a process (executable basename + argv) against the database.
    ///
    /// A process matches when its executable basename is one of the
    /// signature's `exeNames`, or when it runs under one of the signature's
    /// wrapper runtimes (`wrappedBy`) and its argv carries one of the
    /// signature's `argvContains` patterns. `args` is consumed transiently —
    /// callers must not persist it (M53 A2).
    #[must_use]
    pub fn match_process(&self, exe_name: &str, args: &[String]) -> Option<&AgentSignature> {
        let lowered = exe_name.to_lowercase();
        self.signatures.iter().find(|signature| {
            if signature.exe_names.iter().any(|name| name == &lowered) {
                return true;
            }
            signature
                .wrapped_by
                .iter()
                .any(|wrapper| wrapper == &lowered)
                && signature
                    .argv_contains
                    .iter()
                    .any(|pattern| args.iter().any(|arg| arg.contains(pattern.as_str())))
        })
    }
}

/// A detected CLI-agent lifecycle event (M53 T3):
/// `process.agent.started` / `process.agent.stopped` carry
/// `(pid, tty, cwd, repo, agent_id)`; only the current user's processes are
/// detected. Wire-facing shape is kept serde-ready for the protocol work
/// (M54 ASP, M72 session identity) without coupling to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentProcessEvent {
    /// A known agent process appeared in a directory.
    Started {
        /// Process id of the agent.
        pid: u32,
        /// Signature id that matched (`claude-code`, `aider`, …).
        agent_id: String,
        /// Git repository root containing the agent's cwd, when resolvable.
        repo: Option<PathBuf>,
        /// The agent's working directory.
        cwd: Option<PathBuf>,
        /// Controlling terminal, when one exists.
        tty: Option<String>,
        /// Detection timestamp (epoch millis, daemon clock).
        at_ms: u64,
    },
    /// A previously detected agent process disappeared.
    Stopped {
        /// Process id that disappeared.
        pid: u32,
        /// Signature id recorded at start time.
        agent_id: String,
        /// Detection timestamp (epoch millis, daemon clock).
        at_ms: u64,
    },
}
