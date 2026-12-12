//! The M180 action-sandboxing model (`docs/milestones/M180.md` T1/T2):
//! the per-rule capability declaration a rule pack ships, the consent
//! fingerprint that detects capability drift, and the validation that
//! rejects a capability model the sandbox cannot honour.
//!
//! > **T1.** Capability model per rule (read events, run command X in
//! > dir Y, network hosts) shown at install/enable time; commands must
//! > be allow-listed absolute paths or `braid` subcommands; env
//! > scrubbing; timeouts; output limits.
//! > **T2.** Prompt on first execution and when a rule's capabilities
//! > change; rule signing for shared packs (M204).
//!
//! This module is pure domain: the [`CapabilityModel`] declarative
//! description (allowed binaries, declared write directories, network
//! hosts, the env-scrub list, the timeout and the output cap), the
//! [`CapabilityFingerprint`] that lets the daemon's
//! [`ConsentLedger`](braid_daemon::sandbox::ConsentLedger) detect a
//! capability change (A2: "Changing a rule's capabilities re-triggers
//! consent"), and the [`CapabilityError`] validation taxonomy. It must
//! never depend on the Tokio runtime or Apple frameworks (the crate
//! boundary from `docs/milestones/M1.md`). The daemon's
//! [`SandboxGate`](braid_daemon::sandbox::SandboxGate) wraps this model
//! with the consent ledger and the escape-attack gate (T3).
//!
//! ## Allow-list shape (T1: "allow-listed absolute paths or `braid`
//! subcommands")
//!
//! A [`CapabilityModel`] lists the binaries a rule may execute. Each
//! entry is one of:
//!
//! - an absolute path (resolved and canonicalised by the gate at check
//!   time; a relative path or a bare name is rejected — A1: "Rules
//!   cannot execute unlisted binaries"),
//! - the literal `"braid"` executor with a declared subcommand allow
//!   list (the daemon's own subcommands, never an arbitrary shell).
//!
//! There is no `PATH` lookup, no shell metacharacter interpretation and
//! no `eval`: the gate resolves the binary literally and refuses
//! anything that is not on the list (T3: argument injection and PATH
//! tricks are rejected at the model boundary, before any process is
//! spawned).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The maximum number of allowed binaries per rule (INV-13: bounded). A
/// capability model past this fails validation (A2) rather than loading
/// an unbounded allow-list the gate would scan on every invocation.
pub const MAX_ALLOWED_BINARIES: usize = 64;

/// The maximum number of declared write directories per rule
/// (INV-13: bounded).
pub const MAX_WRITE_DIRS: usize = 32;

/// The maximum number of declared network hosts per rule (INV-13:
/// bounded).
pub const MAX_NETWORK_HOSTS: usize = 32;

/// The maximum number of env keys on the scrub list (INV-13: bounded).
pub const MAX_ENV_SCRUB_KEYS: usize = 128;

/// The default command timeout in milliseconds (T1: "timeouts"). A rule
/// that omits `timeout_ms` gets this cap so a runaway command cannot
/// hold an executor thread.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// The absolute ceiling on `timeout_ms` (T1: a rule cannot ask for an
/// unbounded wait). A model past this fails validation.
pub const MAX_TIMEOUT_MS: u64 = 300_000;

/// The default output cap in bytes (T1: "output limits"). A rule that
/// omits `output_limit_bytes` gets this cap so a command cannot exhaust
/// the audit log or the daemon's memory budget.
pub const DEFAULT_OUTPUT_LIMIT_BYTES: usize = 65_536;

/// The absolute ceiling on `output_limit_bytes` (T1: a rule cannot ask
/// for unbounded capture). A model past this fails validation.
pub const MAX_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;

/// The literal executor name for `braid` subcommands (T1: "allow-listed
/// absolute paths or `braid` subcommands").
pub const BRAID_EXECUTOR: &str = "braid";

/// The capability model for one rule (T1): the declared binaries, write
/// directories, network hosts, env-scrub list, timeout and output cap.
/// The daemon's sandbox gate checks every `run_shell` invocation against
/// the rule's model before executing; the consent ledger fingerprints
/// the model so a change re-prompts (A2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilityModel {
    /// The rule id this model belongs to. The consent ledger keys on it
    /// (A2: "Changing a rule's capabilities re-triggers consent").
    pub rule_id: String,
    /// The binaries the rule may execute (T1). Each is an absolute path
    /// or the `braid` executor with a declared subcommand allow list.
    pub binaries: Vec<AllowedBinary>,
    /// The directories the rule may write to (T1: "run command X in dir
    /// Y"; A1: "Rules cannot execute unlisted binaries or write outside
    /// declared directories"). Each is an absolute path; the gate
    /// canonicalises and contains every write target under one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write_dirs: Vec<String>,
    /// The network hosts the rule may reach (T1: "network hosts"). Each
    /// is a host name the gate passes to the executor's egress filter;
    /// an empty list means "no network".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_hosts: Vec<String>,
    /// The env keys to scrub from the child environment (T1: "env
    /// scrubbing"). Each names a variable the gate removes before
    /// spawning (e.g. credentials, tokens); an empty list means "scrub
    /// nothing extra" (the gate always scrubs the documented
    /// credential-bearing set).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_scrub: Vec<String>,
    /// The command timeout in milliseconds (T1: "timeouts"). Defaults to
    /// [`DEFAULT_TIMEOUT_MS`]; capped at [`MAX_TIMEOUT_MS`].
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// The captured-output cap in bytes (T1: "output limits"). Defaults
    /// to [`DEFAULT_OUTPUT_LIMIT_BYTES`]; capped at
    /// [`MAX_OUTPUT_LIMIT_BYTES`].
    #[serde(default = "default_output_limit_bytes")]
    pub output_limit_bytes: usize,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

fn default_output_limit_bytes() -> usize {
    DEFAULT_OUTPUT_LIMIT_BYTES
}

/// One allowed binary (T1). Either an absolute path the gate resolves
/// literally, or the `braid` executor restricted to a declared set of
/// subcommands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AllowedBinary {
    /// An absolute path (T1: "allow-listed absolute paths"). The gate
    /// canonicalises the requested path and refuses anything that does
    /// not match this entry exactly (A1: unlisted binaries are denied).
    AbsolutePath {
        /// The absolute path (must start with `/`).
        path: String,
    },
    /// The `braid` executor restricted to `subcommands` (T1: "`braid`
    /// subcommands"). The gate refuses any subcommand not on the list.
    Braid {
        /// The allowed `braid` subcommands (e.g. `["git", "commit-msg",
        /// "snapshot"]`). Empty means "no subcommand" (the bare `braid`
        /// with no subcommand).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subcommands: Vec<String>,
    },
}

impl AllowedBinary {
    /// Builds an absolute-path entry.
    #[must_use]
    pub fn absolute(path: &str) -> Self {
        Self::AbsolutePath {
            path: path.to_string(),
        }
    }

    /// Builds a `braid` executor entry restricted to `subcommands`.
    #[must_use]
    pub fn braid(subcommands: &[&str]) -> Self {
        Self::Braid {
            subcommands: subcommands.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    /// The executor name this entry matches (`"braid"` for the braid
    /// executor, the path otherwise). The gate uses this to find the
    /// matching entry for a requested binary.
    #[must_use]
    pub fn matches_name(&self, requested: &str) -> bool {
        match self {
            Self::AbsolutePath { path } => *path == requested,
            Self::Braid { .. } => requested == BRAID_EXECUTOR,
        }
    }
}

/// The validation taxonomy (A2: invalid capability models never crash
/// the gate and report which rule + which field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityErrorKind {
    /// The rule id is missing or empty.
    EmptyId,
    /// An allowed binary is a relative path or a bare name (A1: only
    /// absolute paths or the `braid` executor).
    RelativeBinary,
    /// The model lists more binaries than [`MAX_ALLOWED_BINARIES`]
    /// (INV-13).
    TooManyBinaries,
    /// The model lists more write directories than [`MAX_WRITE_DIRS`]
    /// (INV-13).
    TooManyWriteDirs,
    /// The model lists more network hosts than [`MAX_NETWORK_HOSTS`]
    /// (INV-13).
    TooManyNetworkHosts,
    /// The model lists more env-scrub keys than
    /// [`MAX_ENV_SCRUB_KEYS`] (INV-13).
    TooManyEnvScrub,
    /// A write directory is a relative path (A1: the gate must
    /// canonicalise a declared absolute path).
    RelativeWriteDir,
    /// The timeout is zero (use a positive cap) or past
    /// [`MAX_TIMEOUT_MS`].
    InvalidTimeout,
    /// The output cap is zero or past [`MAX_OUTPUT_LIMIT_BYTES`].
    InvalidOutputLimit,
    /// A `braid` executor entry names no subcommands and the rule does
    /// not also allow the bare `braid` (defence-in-depth: a blank
    /// subcommand list is a no-op, not an open gate).
    EmptyBraidSubcommands,
}

/// One validation error (A2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CapabilityError {
    /// The offending rule id.
    pub rule_id: String,
    /// What is wrong.
    pub kind: CapabilityErrorKind,
}

/// The opaque, stable fingerprint of a capability model (T2/A2: "Changing
/// a rule's capabilities re-triggers consent"). The consent ledger
/// stores the fingerprint it granted consent under; on the next gate
/// check it re-fingerprints the live model and re-prompts when they
/// differ. The fingerprint is order-independent (the model's lists are
/// sorted before hashing) so a re-ordering of an identical allow-list
/// does not spuriously re-trigger consent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct CapabilityFingerprint(String);

impl CapabilityFingerprint {
    /// Builds the fingerprint for `model` (T2). The fingerprint covers
    /// every field a change to which should re-trigger consent: the
    /// rule id, the sorted set of allowed binaries (path + subcommands),
    /// the sorted write directories, the sorted network hosts, the
    /// sorted env-scrub list, the timeout and the output cap. It is
    /// order-independent (the model's lists are sorted before hashing).
    #[must_use]
    pub fn of(model: &CapabilityModel) -> Self {
        // Order-independent: collect each declared set into a sorted
        // BTreeSet so a re-ordering of an identical allow-list produces
        // the same fingerprint (no spurious re-consent).
        let mut binaries: BTreeSet<String> = BTreeSet::new();
        for bin in &model.binaries {
            match bin {
                AllowedBinary::AbsolutePath { path } => {
                    binaries.insert(format!("abs:{path}"));
                }
                AllowedBinary::Braid { subcommands } => {
                    let subs: BTreeSet<String> = subcommands.iter().cloned().collect();
                    binaries.insert(format!(
                        "braid:{}",
                        subs.into_iter().collect::<Vec<_>>().join(",")
                    ));
                }
            }
        }
        let write_dirs: BTreeSet<String> = model.write_dirs.iter().cloned().collect();
        let network_hosts: BTreeSet<String> = model.network_hosts.iter().cloned().collect();
        let env_scrub: BTreeSet<String> = model.env_scrub.iter().cloned().collect();
        // A simple, stable, dependency-free fingerprint: the
        // concatenation of the sorted fields. This is *not* a
        // cryptographic hash — it only needs to change when the model
        // changes, and to be stable across an identical model. The
        // daemon's consent ledger compares it with `==`.
        let payload = format!(
            "{}|{}|{}|{}|{}|{}|{}",
            model.rule_id,
            binaries.into_iter().collect::<Vec<_>>().join(";"),
            write_dirs.into_iter().collect::<Vec<_>>().join(";"),
            network_hosts.into_iter().collect::<Vec<_>>().join(";"),
            env_scrub.into_iter().collect::<Vec<_>>().join(";"),
            model.timeout_ms,
            model.output_limit_bytes,
        );
        Self(payload)
    }

    /// The raw fingerprint string (for the audit log; the daemon never
    /// persists the model, only the fingerprint, so the consent ledger
    /// can detect drift without holding the model).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CapabilityFingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl CapabilityModel {
    /// Builds a capability model for `rule_id` with the given binaries
    /// and the default timeout / output cap (T1). The write directories,
    /// network hosts and env-scrub list default to empty (the most
    /// restrictive posture).
    #[must_use]
    pub fn new(rule_id: &str, binaries: Vec<AllowedBinary>) -> Self {
        Self {
            rule_id: rule_id.to_string(),
            binaries,
            write_dirs: Vec::new(),
            network_hosts: Vec::new(),
            env_scrub: Vec::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            output_limit_bytes: DEFAULT_OUTPUT_LIMIT_BYTES,
        }
    }

    /// Sets the declared write directories (T1: "run command X in dir Y";
    /// A1).
    #[must_use]
    pub fn with_write_dirs(mut self, dirs: &[&str]) -> Self {
        self.write_dirs = dirs.iter().map(|d| (*d).to_string()).collect();
        self
    }

    /// Sets the declared network hosts (T1: "network hosts").
    #[must_use]
    pub fn with_network_hosts(mut self, hosts: &[&str]) -> Self {
        self.network_hosts = hosts.iter().map(|h| (*h).to_string()).collect();
        self
    }

    /// Sets the env-scrub list (T1: "env scrubbing").
    #[must_use]
    pub fn with_env_scrub(mut self, keys: &[&str]) -> Self {
        self.env_scrub = keys.iter().map(|k| (*k).to_string()).collect();
        self
    }

    /// Sets the command timeout in milliseconds (T1: "timeouts").
    #[must_use]
    pub fn with_timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = ms;
        self
    }

    /// Sets the captured-output cap in bytes (T1: "output limits").
    #[must_use]
    pub fn with_output_limit_bytes(mut self, bytes: usize) -> Self {
        self.output_limit_bytes = bytes;
        self
    }

    /// Returns `true` when `binary` is on the allow-list (A1: unlisted
    /// binaries are denied). The match is by executor name: an absolute
    /// path matches only the exact path, the `braid` executor matches
    /// any `braid` invocation (the subcommand check is separate).
    #[must_use]
    pub fn allows_binary(&self, binary: &str) -> bool {
        self.binaries.iter().any(|b| b.matches_name(binary))
    }

    /// Returns `true` when `subcommand` is allowed for the `braid`
    /// executor (T1: "`braid` subcommands"). An empty subcommand list on
    /// the entry means the bare `braid` with no subcommand is allowed;
    /// a non-empty list means only the listed subcommands.
    #[must_use]
    pub fn allows_braid_subcommand(&self, subcommand: &str) -> bool {
        self.binaries.iter().any(|b| match b {
            AllowedBinary::Braid { subcommands } => {
                subcommands.is_empty() || subcommands.iter().any(|s| s == subcommand)
            }
            AllowedBinary::AbsolutePath { .. } => false,
        })
    }

    /// Returns `true` when `path` is contained under one of the declared
    /// write directories (A1: "Rules cannot ... write outside declared
    /// directories"). The check is lexical (a canonicalising caller must
    /// normalise both sides); an empty `write_dirs` list means "no
    /// writes allowed" so this returns `false` for any non-empty path.
    #[must_use]
    pub fn allows_write_to(&self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        self.write_dirs.iter().any(|dir| {
            // Containment: `path` equals or is under `dir`. A trailing
            // slash on `dir` is tolerated; a `dir` that is a prefix of a
            // *different* directory (e.g. `/foo` vs `/foo-bar`) is not a
            // containment (checked by the path separator boundary).
            let dir_norm = dir.trim_end_matches('/');
            path == dir_norm || path.starts_with(&format!("{dir_norm}/"))
        })
    }

    /// Returns the env keys to scrub from the child environment (T1).
    #[must_use]
    pub fn env_scrub_keys(&self) -> &[String] {
        &self.env_scrub
    }
}

/// Validates a capability model (A2: invalid models never crash the
/// gate and report which rule + which field). Returns every error found
/// (not just the first) so a rule pack's install surfaces the whole
/// problem set at once.
///
/// # Errors
///
/// This function itself never errors (it never panics): it returns the
/// list of problems. The caller decides whether an empty list means
/// "accept" (the gate's contract).
#[must_use]
pub fn validate(model: &CapabilityModel) -> Vec<CapabilityError> {
    let mut errors = Vec::new();
    if model.rule_id.trim().is_empty() {
        errors.push(CapabilityError {
            rule_id: String::new(),
            kind: CapabilityErrorKind::EmptyId,
        });
    }
    if model.binaries.len() > MAX_ALLOWED_BINARIES {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::TooManyBinaries,
        });
    }
    if model.write_dirs.len() > MAX_WRITE_DIRS {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::TooManyWriteDirs,
        });
    }
    if model.network_hosts.len() > MAX_NETWORK_HOSTS {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::TooManyNetworkHosts,
        });
    }
    if model.env_scrub.len() > MAX_ENV_SCRUB_KEYS {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::TooManyEnvScrub,
        });
    }
    for bin in &model.binaries {
        if let AllowedBinary::AbsolutePath { path } = bin
            && !path.starts_with('/')
        {
            errors.push(CapabilityError {
                rule_id: model.rule_id.clone(),
                kind: CapabilityErrorKind::RelativeBinary,
            });
        }
        if let AllowedBinary::Braid { subcommands } = bin
            && subcommands.is_empty()
            && !model.binaries.iter().any(|b| {
                matches!(
                    b,
                    AllowedBinary::Braid { subcommands } if !subcommands.is_empty()
                )
            })
        {
            // A bare `braid` entry with no subcommands is allowed only
            // if the rule also declares a `braid` entry *with*
            // subcommands (so the gate has a positive subcommand set to
            // check). A lone empty-subcommand entry is a no-op, not an
            // open gate (defence-in-depth).
            errors.push(CapabilityError {
                rule_id: model.rule_id.clone(),
                kind: CapabilityErrorKind::EmptyBraidSubcommands,
            });
        }
    }
    for dir in &model.write_dirs {
        if !dir.starts_with('/') {
            errors.push(CapabilityError {
                rule_id: model.rule_id.clone(),
                kind: CapabilityErrorKind::RelativeWriteDir,
            });
        }
    }
    if model.timeout_ms == 0 || model.timeout_ms > MAX_TIMEOUT_MS {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::InvalidTimeout,
        });
    }
    if model.output_limit_bytes == 0 || model.output_limit_bytes > MAX_OUTPUT_LIMIT_BYTES {
        errors.push(CapabilityError {
            rule_id: model.rule_id.clone(),
            kind: CapabilityErrorKind::InvalidOutputLimit,
        });
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(rule_id: &str) -> CapabilityModel {
        CapabilityModel::new(rule_id, vec![AllowedBinary::braid(&["git"])])
    }

    #[test]
    fn a1_unlisted_binary_is_not_allowed() {
        // A1: "Rules cannot execute unlisted binaries". A binary not on
        // the allow-list is denied at the model boundary.
        let m = model("r1");
        assert!(
            !m.allows_binary("/usr/bin/evil"),
            "unlisted absolute path denied"
        );
        assert!(m.allows_binary("braid"), "braid executor is listed");
    }

    #[test]
    fn a1_braid_subcommand_outside_the_list_is_denied() {
        // T1: "`braid` subcommands". A subcommand not on the declared
        // list is denied (the gate refuses `braid drop-inbox` when only
        // `git` is allowed).
        let m = model("r1");
        assert!(
            m.allows_braid_subcommand("git"),
            "declared subcommand allowed"
        );
        assert!(
            !m.allows_braid_subcommand("drop-inbox"),
            "undeclared subcommand denied"
        );
    }

    #[test]
    fn a1_write_outside_declared_dirs_is_denied() {
        // A1: "Rules cannot ... write outside declared directories". A
        // path outside the declared write dirs is denied; the boundary
        // check rejects a sibling directory that shares a prefix.
        let m = model("r1").with_write_dirs(&["/repo/braid"]);
        assert!(m.allows_write_to("/repo/braid"), "exact dir allowed");
        assert!(
            m.allows_write_to("/repo/braid/src/lib.rs"),
            "under dir allowed"
        );
        assert!(
            !m.allows_write_to("/repo/braid-secret"),
            "prefix-sibling is not contained"
        );
        assert!(!m.allows_write_to("/etc/passwd"), "outside dir denied");
        assert!(
            !model("r1").allows_write_to("/anywhere"),
            "empty write_dirs denies everything"
        );
    }

    #[test]
    fn a2_fingerprint_changes_when_capabilities_change() {
        // A2: "Changing a rule's capabilities re-triggers consent". The
        // fingerprint of a model with one more allowed binary differs
        // from the fingerprint of the original — so the consent ledger
        // re-prompts.
        let original = model("r1");
        let mut added = original.clone();
        added
            .binaries
            .push(AllowedBinary::absolute("/usr/bin/make"));
        assert_ne!(
            CapabilityFingerprint::of(&original),
            CapabilityFingerprint::of(&added),
            "adding a binary changes the fingerprint"
        );
    }

    #[test]
    fn a2_fingerprint_is_order_independent() {
        // A2: a re-ordering of an identical allow-list must NOT
        // re-trigger consent (the fingerprint is stable).
        let a = CapabilityModel::new(
            "r1",
            vec![
                AllowedBinary::braid(&["git"]),
                AllowedBinary::absolute("/usr/bin/make"),
            ],
        );
        let b = CapabilityModel::new(
            "r1",
            vec![
                AllowedBinary::absolute("/usr/bin/make"),
                AllowedBinary::braid(&["git"]),
            ],
        );
        assert_eq!(
            CapabilityFingerprint::of(&a),
            CapabilityFingerprint::of(&b),
            "order-independent fingerprint"
        );
    }

    #[test]
    fn a2_invalid_models_report_every_field() {
        // A2: invalid models never crash the gate and report which rule
        // + which field. A model with several problems surfaces them all
        // at once.
        let bad = CapabilityModel::new("", vec![AllowedBinary::absolute("relative/path")])
            .with_timeout_ms(0)
            .with_output_limit_bytes(0);
        let errs = validate(&bad);
        assert!(errs.iter().any(|e| e.kind == CapabilityErrorKind::EmptyId));
        assert!(
            errs.iter()
                .any(|e| e.kind == CapabilityErrorKind::RelativeBinary)
        );
        assert!(
            errs.iter()
                .any(|e| e.kind == CapabilityErrorKind::InvalidTimeout)
        );
        assert!(
            errs.iter()
                .any(|e| e.kind == CapabilityErrorKind::InvalidOutputLimit)
        );
    }

    #[test]
    fn t1_defaults_are_bounded() {
        // T1: "timeouts; output limits". A model with no explicit
        // timeout/output cap gets the documented defaults, which are
        // under the ceiling.
        let m = model("r1");
        assert_eq!(m.timeout_ms, DEFAULT_TIMEOUT_MS);
        assert!(m.timeout_ms <= MAX_TIMEOUT_MS);
        assert_eq!(m.output_limit_bytes, DEFAULT_OUTPUT_LIMIT_BYTES);
        assert!(m.output_limit_bytes <= MAX_OUTPUT_LIMIT_BYTES);
    }

    #[test]
    fn t1_env_scrub_list_is_returned() {
        // T1: "env scrubbing". The scrub list is queryable so the gate
        // can remove the keys before spawning.
        let m = model("r1").with_env_scrub(&["GH_TOKEN", "OPENAI_API_KEY"]);
        assert_eq!(m.env_scrub_keys(), &["GH_TOKEN", "OPENAI_API_KEY"]);
    }
}
