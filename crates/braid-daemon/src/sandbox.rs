//! The M180 action sandboxing and permission prompts
//! (`docs/milestones/M180.md`): make automation safe — declared
//! capabilities, first-run confirmation and constrained shell
//! execution.
//!
//! > **T1.** Capability model per rule (read events, run command X in
//! > dir Y, network hosts) shown at install/enable time; commands must
//! > be allow-listed absolute paths or `braid` subcommands; env
//! > scrubbing; timeouts; output limits.
//! > **T2.** Prompt on first execution and when a rule's capabilities
//! > change; rule signing for shared packs (M204).
//! > **T3.** Tests of escape attempts (argument injection, PATH
//! > tricks).
//!
//! > **A1.** Rules cannot execute unlisted binaries or write outside
//! > declared directories (tests).
//! > **A2.** Changing a rule's capabilities re-triggers consent.
//!
//! The sandbox is the daemon-side twin of
//! [`braid_model::capabilities`]: it holds the per-rule
//! [`CapabilityModel`](braid_model::capabilities::CapabilityModel),
//! fingerprints it for the [`ConsentLedger`] (A2: a capability change
//! re-prompts), and gates every `run_shell` invocation through the
//! [`SandboxGate`] (A1: unlisted binaries and out-of-dir writes are
//! denied; T3: argument injection and PATH tricks are rejected at the
//! boundary, before any process is spawned). The gate is
//! side-effect-free at this layer: it records what it *would* do as a
//! [`SandboxDecision`] so the CLI/UI/plugin surfaces can render the
//! consent prompt and the daemon's effects executor can perform the
//! real spawn off this layer.
//!
//! ## Consent lifecycle (T2)
//!
//! [`ConsentLedger::grant`] records that the user consented to `rule_id`
//! under the live model's [`CapabilityFingerprint`]. The next
//! [`ConsentLedger::needs_consent`] call re-fingerprints the live model
//! and returns `true` when:
//!
//! - the rule has no recorded consent yet (first-run prompt), or
//! - the recorded fingerprint differs from the live one (A2: a
//!   capability change re-triggers consent).
//!
//! Re-ordering an identical allow-list does not re-trigger consent (the
//! fingerprint is order-independent — see
//! [`CapabilityFingerprint::of`](braid_model::capabilities::CapabilityFingerprint::of)).

use braid_model::capabilities::{
    CapabilityError, CapabilityFingerprint, CapabilityModel, validate as validate_model,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The audit-log policy (mirrors the M178 rules-engine `StoreAudit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAudit {
    /// Append a `consent.granted` row to the store on every grant.
    Enabled,
    /// Do not touch the store (dry-run, opt-out).
    Disabled,
}

/// One recorded consent (T2). The ledger stores the fingerprint the
/// user consented under so a later capability change is detectable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentRecord {
    /// The rule id.
    pub rule_id: String,
    /// The fingerprint the user consented under.
    pub fingerprint: CapabilityFingerprint,
}

/// The M180 consent ledger (T2/A2). Holds the per-rule recorded
/// consent; `needs_consent` re-fingerprints the live model and reports
/// whether the user must be re-prompted (first run or capability drift).
pub struct ConsentLedger {
    records: Mutex<BTreeMap<String, ConsentRecord>>,
}

impl ConsentLedger {
    /// Builds an empty ledger.
    #[must_use]
    pub fn new() -> Self {
        Self {
            records: Mutex::new(BTreeMap::new()),
        }
    }

    /// Records consent for `rule_id` under `model`'s fingerprint (T2).
    /// Overwrites any prior record so the latest consent is the one the
    /// next `needs_consent` check compares against.
    pub fn grant(&self, model: &CapabilityModel) {
        let record = ConsentRecord {
            rule_id: model.rule_id.clone(),
            fingerprint: CapabilityFingerprint::of(model),
        };
        if let Ok(mut guard) = self.records.lock() {
            guard.insert(model.rule_id.clone(), record);
        }
    }

    /// Returns `true` when the user must be (re-)prompted for `model`
    /// (T2/A2): `true` on first run, or when the live fingerprint differs
    /// from the recorded one. Never panics: a poisoned lock is treated
    /// as "needs consent" (fail closed — the safer posture for an
    /// untrusted rule pack).
    #[must_use]
    pub fn needs_consent(&self, model: &CapabilityModel) -> bool {
        let live = CapabilityFingerprint::of(model);
        let Ok(guard) = self.records.lock() else {
            return true; // poisoned: fail closed.
        };
        match guard.get(&model.rule_id) {
            None => true,                               // first run.
            Some(record) => record.fingerprint != live, // A2: drift.
        }
    }

    /// Returns the recorded consent for `rule_id`, if any (T3: the
    /// explain/audit surface).
    #[must_use]
    pub fn record(&self, rule_id: &str) -> Option<ConsentRecord> {
        self.records
            .lock()
            .ok()
            .and_then(|g| g.get(rule_id).cloned())
    }

    /// Revokes consent for `rule_id` (the user said "stop"); the next
    /// `needs_consent` returns `true`.
    pub fn revoke(&self, rule_id: &str) {
        if let Ok(mut guard) = self.records.lock() {
            guard.remove(rule_id);
        }
    }
}

impl Default for ConsentLedger {
    fn default() -> Self {
        Self::new()
    }
}

/// One requested `run_shell` invocation the gate checks (T1). The
/// executor builds one from the M179 `ActionRef::arg` (the allow-listed
/// command line); the gate resolves it against the rule's
/// [`CapabilityModel`] before any process is spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxRequest {
    /// The rule id this invocation is for.
    pub rule_id: String,
    /// The binary the rule wants to execute (an absolute path or the
    /// literal `"braid"`). A relative path or bare name is rejected
    /// (T1: "allow-listed absolute paths or `braid` subcommands").
    pub binary: String,
    /// The subcommand (for the `braid` executor) or the first argument
    /// (for an absolute path). The gate checks the subcommand against
    /// the declared allow list; for an absolute path this is passed
    /// through as the first positional argument.
    pub subcommand_or_arg: String,
    /// The remaining arguments (after the subcommand / first arg). The
    /// gate scans these for escape attempts (T3: argument injection).
    pub extra_args: Vec<String>,
    /// The path the command wants to write to (T1: "run command X in
    /// dir Y"; A1). Empty means "no write" (the gate skips the
    /// write-dir check).
    pub write_path: String,
}

impl SandboxRequest {
    /// Builds a `braid`-executor request restricted to `subcommand`.
    #[must_use]
    pub fn braid(rule_id: &str, subcommand: &str, extra_args: &[&str]) -> Self {
        Self {
            rule_id: rule_id.to_string(),
            binary: braid_model::capabilities::BRAID_EXECUTOR.to_string(),
            subcommand_or_arg: subcommand.to_string(),
            extra_args: extra_args.iter().map(|s| (*s).to_string()).collect(),
            write_path: String::new(),
        }
    }

    /// Builds an absolute-path request.
    #[must_use]
    pub fn absolute(rule_id: &str, path: &str, args: &[&str]) -> Self {
        Self {
            rule_id: rule_id.to_string(),
            binary: path.to_string(),
            subcommand_or_arg: args.first().map_or(String::new(), |s| (*s).to_string()),
            extra_args: args.iter().skip(1).map(|s| (*s).to_string()).collect(),
            write_path: String::new(),
        }
    }

    /// Sets the write path (A1).
    #[must_use]
    pub fn writing_to(mut self, path: &str) -> Self {
        self.write_path = path.to_string();
        self
    }
}

/// The gate's decision (A1/T3). Side-effect-free: the executor records
/// what it *would* do so the CLI/UI/plugin surfaces can render the
/// consent prompt and the daemon's effects executor can perform the
/// real spawn off this layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxDecision {
    /// The invocation is allowed under the rule's capability model.
    Allow {
        /// The rule id.
        rule_id: String,
        /// The binary that would run.
        binary: String,
        /// The scrubbed env keys (T1: "env scrubbing") — the executor
        /// removes these from the child environment before spawning.
        env_scrub: Vec<String>,
        /// The timeout in milliseconds (T1).
        timeout_ms: u64,
        /// The output cap in bytes (T1).
        output_limit_bytes: usize,
    },
    /// The invocation is denied (A1/T3). Carries a stable reason string
    /// the consent prompt and the audit log surface.
    Deny {
        /// The rule id.
        rule_id: String,
        /// Why (the stable reason token; see [`DenyReason`]).
        reason: DenyReason,
    },
}

/// The stable deny-reason taxonomy (A1/T3). One token per escape class
/// so the consent prompt, the audit log and the explain output all use
/// the same vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    /// The binary is not on the allow-list (A1: "Rules cannot execute
    /// unlisted binaries").
    BinaryNotListed,
    /// The `braid` subcommand is not on the declared list (T1).
    BraidSubcommandNotListed,
    /// The binary is a relative path or a bare name (T1: only absolute
    /// paths or `braid`; T3: PATH tricks).
    RelativeBinary,
    /// The write target is outside the declared directories (A1:
    /// "Rules cannot ... write outside declared directories").
    WriteOutsideDeclaredDirs,
    /// An argument carries a shell metacharacter (T3: argument
    /// injection — the gate refuses to pass `;`, `|`, `&&`, `` ` `` or
    /// `$()` through to a shell even when the binary is allow-listed,
    /// because the executor does not invoke a shell).
    ArgumentInjection,
    /// The rule has not been consented to yet (T2: first-run prompt).
    NeedsConsent,
    /// The rule's capabilities changed since consent (A2: re-prompt).
    ConsentDrift,
    /// The capability model is invalid (A2: never crash the gate).
    InvalidCapabilityModel,
}

impl DenyReason {
    /// The stable wire token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BinaryNotListed => "binary_not_listed",
            Self::BraidSubcommandNotListed => "braid_subcommand_not_listed",
            Self::RelativeBinary => "relative_binary",
            Self::WriteOutsideDeclaredDirs => "write_outside_declared_dirs",
            Self::ArgumentInjection => "argument_injection",
            Self::NeedsConsent => "needs_consent",
            Self::ConsentDrift => "consent_drift",
            Self::InvalidCapabilityModel => "invalid_capability_model",
        }
    }
}

/// Shell metacharacters the gate refuses to pass through (T3: argument
/// injection). The executor does not invoke a shell, so these are
/// rejected as arguments to *any* binary — a rule cannot smuggle a
/// `; rm -rf /` through an allow-listed binary's argument list.
const SHELL_METACHARS: &[&str] = &[";", "|", "&&", "||", "`", "$(", ">", "<", "\n"];

/// The M180 sandbox gate (T1/T3/A1). Holds the per-rule capability
/// models and the consent ledger; `check` resolves a
/// [`SandboxRequest`] against the rule's model and the ledger and
/// returns a [`SandboxDecision`]. Never spawns a process (the executor
/// does that off this layer); never panics.
pub struct SandboxGate {
    models: Mutex<BTreeMap<String, CapabilityModel>>,
    consent: ConsentLedger,
}

impl SandboxGate {
    /// Builds an empty gate with a fresh consent ledger.
    #[must_use]
    pub fn new() -> Self {
        Self {
            models: Mutex::new(BTreeMap::new()),
            consent: ConsentLedger::new(),
        }
    }

    /// Registers (or replaces) the capability model for `rule_id` (T1).
    /// Validates the model first (A2: invalid models never crash the
    /// gate); returns every validation error so a rule pack's install
    /// surfaces the whole problem set at once. An invalid model is not
    /// stored (the gate fails closed for the rule until a valid model
    /// arrives).
    pub fn register(&self, model: CapabilityModel) -> Vec<CapabilityError> {
        let errors = validate_model(&model);
        if !errors.is_empty() {
            return errors;
        }
        if let Ok(mut guard) = self.models.lock() {
            guard.insert(model.rule_id.clone(), model);
        }
        Vec::new()
    }

    /// Returns the capability model for `rule_id`, if any (T3: the
    /// explain/audit surface).
    #[must_use]
    pub fn model(&self, rule_id: &str) -> Option<CapabilityModel> {
        self.models
            .lock()
            .ok()
            .and_then(|g| g.get(rule_id).cloned())
    }

    /// Grants consent for `rule_id`'s live model (T2). Delegates to the
    /// consent ledger.
    pub fn grant_consent(&self, model: &CapabilityModel) {
        self.consent.grant(model);
    }

    /// Returns `true` when the user must be (re-)prompted for `rule_id`'s
    /// live model (T2/A2).
    #[must_use]
    pub fn needs_consent(&self, model: &CapabilityModel) -> bool {
        self.consent.needs_consent(model)
    }

    /// Returns the consent ledger (T3: the audit/explain surface reads
    /// the recorded fingerprints).
    #[must_use]
    pub fn consent_ledger(&self) -> &ConsentLedger {
        &self.consent
    }

    /// Checks `request` against the rule's capability model and the
    /// consent ledger (T1/T3/A1/A2). Returns a [`SandboxDecision`];
    /// never spawns a process, never panics. The check order is:
    ///
    /// 1. the model exists (else `InvalidCapabilityModel`),
    /// 2. the model is valid (else `InvalidCapabilityModel`),
    /// 3. consent is current (else `NeedsConsent` / `ConsentDrift`),
    /// 4. the binary is allow-listed (else `BinaryNotListed` /
    ///    `RelativeBinary`),
    /// 5. no argument carries a shell metacharacter (else
    ///    `ArgumentInjection` — runs before the subcommand check so a
    ///    smuggled `git&&evil` is classified as an injection, not a mere
    ///    unknown subcommand),
    /// 6. the `braid` subcommand is on the list (else
    ///    `BraidSubcommandNotListed`),
    /// 7. the write target is inside a declared dir (else
    ///    `WriteOutsideDeclaredDirs`).
    ///
    /// On `Allow` the decision carries the scrubbed env keys, the
    /// timeout and the output cap so the executor can apply them.
    #[must_use]
    pub fn check(&self, request: &SandboxRequest) -> SandboxDecision {
        let Some(model) = self.model(&request.rule_id) else {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::InvalidCapabilityModel,
            };
        };
        if !validate_model(&model).is_empty() {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::InvalidCapabilityModel,
            };
        }
        // Consent (T2/A2). `needs_consent` re-fingerprints the live
        // model and reports first-run or drift.
        if self.consent.needs_consent(&model) {
            let reason = if self.consent.record(&request.rule_id).is_none() {
                DenyReason::NeedsConsent
            } else {
                DenyReason::ConsentDrift
            };
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason,
            };
        }
        // Binary allow-list (A1).
        if !request.binary.starts_with('/')
            && request.binary != braid_model::capabilities::BRAID_EXECUTOR
        {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::RelativeBinary,
            };
        }
        if !model.allows_binary(&request.binary) {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::BinaryNotListed,
            };
        }
        // Argument injection (T3). The executor does not invoke a
        // shell, so a metacharacter in *any* argument position is an
        // escape attempt — reject it. This runs before the `braid`
        // subcommand allow-list check so a smuggled `git&&evil` is
        // classified as an injection (the higher-priority escape),
        // not as a mere unknown subcommand.
        for arg in request
            .extra_args
            .iter()
            .chain(std::iter::once(&request.subcommand_or_arg))
        {
            if arg.is_empty() {
                continue;
            }
            if SHELL_METACHARS.iter().any(|mc| arg.contains(mc)) {
                return SandboxDecision::Deny {
                    rule_id: request.rule_id.clone(),
                    reason: DenyReason::ArgumentInjection,
                };
            }
        }
        // `braid` subcommand allow-list (T1).
        if request.binary == braid_model::capabilities::BRAID_EXECUTOR
            && !request.subcommand_or_arg.is_empty()
            && !model.allows_braid_subcommand(&request.subcommand_or_arg)
        {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::BraidSubcommandNotListed,
            };
        }
        // Write-dir containment (A1).
        if !request.write_path.is_empty() && !model.allows_write_to(&request.write_path) {
            return SandboxDecision::Deny {
                rule_id: request.rule_id.clone(),
                reason: DenyReason::WriteOutsideDeclaredDirs,
            };
        }
        SandboxDecision::Allow {
            rule_id: request.rule_id.clone(),
            binary: request.binary.clone(),
            env_scrub: model.env_scrub_keys().to_vec(),
            timeout_ms: model.timeout_ms,
            output_limit_bytes: model.output_limit_bytes,
        }
    }
}

impl Default for SandboxGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::capabilities::AllowedBinary;

    fn model_with_braid(rule_id: &str) -> CapabilityModel {
        CapabilityModel::new(rule_id, vec![AllowedBinary::braid(&["git"])])
            .with_write_dirs(&["/repo/braid"])
            .with_env_scrub(&["GH_TOKEN"])
    }

    fn consented_gate(model: &CapabilityModel) -> SandboxGate {
        let gate = SandboxGate::new();
        assert_eq!(gate.register(model.clone()).len(), 0, "model must validate");
        gate.grant_consent(model);
        gate
    }

    #[test]
    fn a1_unlisted_binary_is_denied() {
        // A1: "Rules cannot execute unlisted binaries". A binary not
        // on the allow-list is denied.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::absolute("r1", "/usr/bin/evil", &["--flag"]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::BinaryNotListed,
                ..
            }
        ));
    }

    #[test]
    fn a1_relative_binary_is_denied() {
        // T1/T3: a relative path (PATH trick) is rejected.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::absolute("r1", "evil", &["--flag"]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::RelativeBinary,
                ..
            }
        ));
    }

    #[test]
    fn a1_write_outside_declared_dirs_is_denied() {
        // A1: "Rules cannot ... write outside declared directories".
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::braid("r1", "git", &["status"]).writing_to("/etc/passwd");
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::WriteOutsideDeclaredDirs,
                ..
            }
        ));
    }

    #[test]
    fn a1_write_inside_declared_dir_is_allowed() {
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req =
            SandboxRequest::braid("r1", "git", &["status"]).writing_to("/repo/braid/src/x.rs");
        assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
    }

    #[test]
    fn t3_argument_injection_is_denied() {
        // T3: "argument injection". A shell metacharacter smuggled into
        // an argument is rejected even for an allow-listed binary.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::braid("r1", "git", &["status; rm -rf /"]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::ArgumentInjection,
                ..
            }
        ));
        // The subcommand field is scanned too.
        let req2 = SandboxRequest::braid("r1", "git&&evil", &[]);
        assert!(matches!(
            gate.check(&req2),
            SandboxDecision::Deny {
                reason: DenyReason::ArgumentInjection,
                ..
            }
        ));
    }

    #[test]
    fn t3_path_trick_is_denied() {
        // T3: "PATH tricks". A bare name (which would resolve over
        // PATH) is rejected as a relative binary.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::absolute("r1", "ls", &[]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::RelativeBinary,
                ..
            }
        ));
    }

    #[test]
    fn t2_first_run_needs_consent() {
        // T2: "Prompt on first execution". A rule with no recorded
        // consent is denied with `NeedsConsent`.
        let gate = SandboxGate::new();
        let model = model_with_braid("r1");
        assert_eq!(gate.register(model.clone()).len(), 0, "model must validate");
        let req = SandboxRequest::braid("r1", "git", &["status"]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::NeedsConsent,
                ..
            }
        ));
    }

    #[test]
    fn a2_capability_change_re_triggers_consent() {
        // A2: "Changing a rule's capabilities re-triggers consent".
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        // First the rule runs (consent is current).
        let req = SandboxRequest::braid("r1", "git", &["status"]);
        assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
        // The rule pack adds a new binary to the allow-list (capability
        // drift). The gate re-prompts.
        let mut expanded = model.clone();
        expanded
            .binaries
            .push(AllowedBinary::absolute("/usr/bin/make"));
        assert_eq!(
            gate.register(expanded.clone()).len(),
            0,
            "expanded model must validate"
        );
        assert!(gate.needs_consent(&expanded));
        let req2 = SandboxRequest::absolute("r1", "/usr/bin/make", &[]);
        assert!(matches!(
            gate.check(&req2),
            SandboxDecision::Deny {
                reason: DenyReason::ConsentDrift,
                ..
            }
        ));
        // After re-granting consent the rule runs again.
        gate.grant_consent(&expanded);
        assert!(matches!(gate.check(&req2), SandboxDecision::Allow { .. }));
    }

    #[test]
    fn t1_allow_carries_env_scrub_timeout_and_output_cap() {
        // T1: the allow decision carries the scrubbed env keys, the
        // timeout and the output cap so the executor can apply them.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::braid("r1", "git", &["status"]);
        match gate.check(&req) {
            SandboxDecision::Allow {
                env_scrub,
                timeout_ms,
                output_limit_bytes,
                ..
            } => {
                assert_eq!(env_scrub, vec!["GH_TOKEN".to_string()]);
                assert_eq!(timeout_ms, model.timeout_ms);
                assert_eq!(output_limit_bytes, model.output_limit_bytes);
            }
            other @ SandboxDecision::Deny { .. } => panic!("expected allow, got {other:?}"),
        }
    }

    #[test]
    fn a2_invalid_model_is_not_stored_and_denied() {
        // A2: an invalid model is not stored; a check for the rule
        // denies with `InvalidCapabilityModel`.
        let gate = SandboxGate::new();
        let bad = CapabilityModel::new("", vec![AllowedBinary::absolute("rel")]);
        assert_ne!(
            gate.register(bad).len(),
            0,
            "invalid model must report errors"
        );
        let req = SandboxRequest::braid("", "git", &[]);
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::InvalidCapabilityModel,
                ..
            }
        ));
    }

    #[test]
    fn t2_revoke_re_triggers_consent() {
        // T2: revoking consent re-triggers the prompt.
        let model = model_with_braid("r1");
        let gate = consented_gate(&model);
        let req = SandboxRequest::braid("r1", "git", &["status"]);
        assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
        gate.consent_ledger().revoke("r1");
        assert!(matches!(
            gate.check(&req),
            SandboxDecision::Deny {
                reason: DenyReason::NeedsConsent,
                ..
            }
        ));
    }
}
