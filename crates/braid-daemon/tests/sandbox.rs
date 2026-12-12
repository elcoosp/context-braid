//! M180 — Action sandboxing and permission prompts
//! (`docs/milestones/M180.md`): make automation safe — declared
//! capabilities, first-run confirmation and constrained shell
//! execution.
//!
//! These tests pin the plan's acceptance criteria verbatim:
//!
//! > **A1.** Rules cannot execute unlisted binaries or write outside
//! > declared directories (tests).
//! > **A2.** Changing a rule's capabilities re-triggers consent.
//!
//! and the T3 escape-attack scope:
//!
//! > **T3.** Tests of escape attempts (argument injection, PATH
//! > tricks).
//!
//! The per-rule unit tests live in `braid-model/src/capabilities.rs`
//! (the capability model + fingerprint) and
//! `braid-daemon/src/sandbox.rs` (the consent ledger + the gate); this
//! file is the integration layer that pins A1/A2/T3 against the
//! assembled gate over the M179 action library's `run_shell` path.

use braid_daemon::sandbox::{
    ConsentLedger, DenyReason, SandboxDecision, SandboxGate, SandboxRequest,
};
use braid_model::capabilities::{AllowedBinary, CapabilityFingerprint, CapabilityModel};

/// A representative consented gate: a rule that may run `braid git` and
/// write under `/repo/braid`, scrubbing `GH_TOKEN`.
fn consented_gate() -> (CapabilityModel, SandboxGate) {
    let model = CapabilityModel::new("r1", vec![AllowedBinary::braid(&["git"])])
        .with_write_dirs(&["/repo/braid"])
        .with_env_scrub(&["GH_TOKEN"]);
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0);
    gate.grant_consent(&model);
    (model, gate)
}

// ---------------------------------------------------------------------------
// A1 — Rules cannot execute unlisted binaries or write outside declared
// directories
// ---------------------------------------------------------------------------

#[test]
fn a1_unlisted_absolute_binary_is_denied() {
    // A1: "Rules cannot execute unlisted binaries". A binary not on the
    // rule's allow-list is denied before any process is spawned.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::absolute("r1", "/usr/bin/make", &["install"]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::BinaryNotListed,
            ..
        } => {}
        other => panic!("A1 unlisted binary denied, got {other:?}"),
    }
}

#[test]
fn a1_listed_absolute_binary_runs_after_consent() {
    // A1 positive arm: a listed absolute binary runs.
    let model = CapabilityModel::new(
        "r1",
        vec![
            AllowedBinary::braid(&["git"]),
            AllowedBinary::absolute("/usr/bin/make"),
        ],
    );
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0);
    gate.grant_consent(&model);
    let req = SandboxRequest::absolute("r1", "/usr/bin/make", &["install"]);
    assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
}

#[test]
fn a1_write_outside_declared_dirs_is_denied() {
    // A1: "Rules cannot ... write outside declared directories". A
    // write to `/etc/passwd` is denied even for an allow-listed binary.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status"]).writing_to("/etc/passwd");
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::WriteOutsideDeclaredDirs,
            ..
        } => {}
        other => panic!("A1 write outside dirs denied, got {other:?}"),
    }
}

#[test]
fn a1_write_inside_declared_dir_is_allowed() {
    // A1 positive arm: a write under a declared dir is allowed.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status"]).writing_to("/repo/braid/src/x.rs");
    assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
}

#[test]
fn a1_prefix_sibling_dir_is_not_contained() {
    // A1: the containment check rejects a sibling directory that shares
    // a prefix (e.g. `/repo/braid` vs `/repo/braid-evil`).
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status"]).writing_to("/repo/braid-evil/x");
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::WriteOutsideDeclaredDirs,
            ..
        } => {}
        other => panic!("A1 prefix-sibling denied, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// A2 — Changing a rule's capabilities re-triggers consent
// ---------------------------------------------------------------------------

#[test]
fn a2_first_run_needs_consent() {
    // A2 (T2: "Prompt on first execution"): a freshly registered rule
    // with no recorded consent is denied with `NeedsConsent`.
    let gate = SandboxGate::new();
    let model = CapabilityModel::new("r1", vec![AllowedBinary::braid(&["git"])]);
    assert_eq!(gate.register(model.clone()).len(), 0);
    let req = SandboxRequest::braid("r1", "git", &["status"]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::NeedsConsent,
            ..
        } => {}
        other => panic!("A2 first run needs consent, got {other:?}"),
    }
}

#[test]
fn a2_capability_change_re_triggers_consent() {
    // A2: "Changing a rule's capabilities re-triggers consent". The
    // rule runs under its original model; after the allow-list gains a
    // binary the next check is denied with `ConsentDrift`; after
    // re-granting consent it runs again.
    let (model, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status"]);
    assert!(matches!(gate.check(&req), SandboxDecision::Allow { .. }));
    let mut expanded = model.clone();
    expanded
        .binaries
        .push(AllowedBinary::absolute("/usr/bin/make"));
    assert_eq!(gate.register(expanded.clone()).len(), 0);
    assert!(gate.needs_consent(&expanded));
    let req2 = SandboxRequest::absolute("r1", "/usr/bin/make", &[]);
    match gate.check(&req2) {
        SandboxDecision::Deny {
            reason: DenyReason::ConsentDrift,
            ..
        } => {}
        other => panic!("A2 capability drift re-prompts, got {other:?}"),
    }
    gate.grant_consent(&expanded);
    assert!(matches!(gate.check(&req2), SandboxDecision::Allow { .. }));
}

#[test]
fn a2_reordering_the_allow_list_does_not_re_trigger_consent() {
    // A2: a re-ordering of an identical allow-list does NOT re-trigger
    // consent (the fingerprint is order-independent). Spurious
    // re-prompts would train users to click through.
    let model = CapabilityModel::new(
        "r1",
        vec![
            AllowedBinary::braid(&["git"]),
            AllowedBinary::absolute("/usr/bin/make"),
        ],
    );
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0);
    gate.grant_consent(&model);
    let reordered = CapabilityModel::new(
        "r1",
        vec![
            AllowedBinary::absolute("/usr/bin/make"),
            AllowedBinary::braid(&["git"]),
        ],
    );
    assert_eq!(gate.register(reordered.clone()).len(), 0);
    assert!(
        !gate.needs_consent(&reordered),
        "order-independent fingerprint does not re-prompt"
    );
}

#[test]
fn a2_consent_ledger_drift_detected_via_fingerprint() {
    // A2: the consent ledger detects drift by fingerprint comparison.
    let ledger = ConsentLedger::new();
    let model = CapabilityModel::new("r1", vec![AllowedBinary::braid(&["git"])]);
    assert!(ledger.needs_consent(&model), "first run needs consent");
    ledger.grant(&model);
    assert!(
        !ledger.needs_consent(&model),
        "after grant, no consent needed"
    );
    let mut drifted = model.clone();
    drifted = drifted.with_network_hosts(&["github.com"]);
    assert!(
        ledger.needs_consent(&drifted),
        "capability change (network host added) re-triggers consent"
    );
    assert_ne!(
        CapabilityFingerprint::of(&model),
        CapabilityFingerprint::of(&drifted)
    );
}

// ---------------------------------------------------------------------------
// T3 — Tests of escape attempts (argument injection, PATH tricks)
// ---------------------------------------------------------------------------

#[test]
fn t3_argument_injection_in_extra_arg_is_denied() {
    // T3: "argument injection". A `; rm -rf /` smuggled into an
    // argument is denied even for an allow-listed binary.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git", &["status; rm -rf /"]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::ArgumentInjection,
            ..
        } => {}
        other => panic!("T3 argument injection denied, got {other:?}"),
    }
}

#[test]
fn t3_argument_injection_in_subcommand_is_denied() {
    // T3: a metacharacter smuggled into the subcommand field is denied
    // (the subcommand is scanned like any other argument).
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "git&&evil", &[]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::ArgumentInjection,
            ..
        } => {}
        other => panic!("T3 subcommand injection denied, got {other:?}"),
    }
}

#[test]
fn t3_path_trick_relative_binary_is_denied() {
    // T3: "PATH tricks". A bare name (which would resolve over PATH)
    // is rejected as a relative binary — the gate never does a PATH
    // lookup.
    let (_, gate) = consented_gate();
    let req = SandboxRequest::absolute("r1", "ls", &[]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::RelativeBinary,
            ..
        } => {}
        other => panic!("T3 PATH trick denied, got {other:?}"),
    }
}

#[test]
fn t3_shell_metacharacters_are_all_rejected() {
    // T3: every shell metacharacter class is rejected.
    let (_, gate) = consented_gate();
    let cases = [";", "|", "&&", "||", "`", "$(", ">", "<", "\n"];
    for mc in cases {
        let arg = format!("status{mc}");
        let req = SandboxRequest::braid("r1", "git", &[arg.as_str()]);
        match gate.check(&req) {
            SandboxDecision::Deny {
                reason: DenyReason::ArgumentInjection,
                ..
            } => {}
            other => panic!("T3 metachar {mc:?} rejected, got {other:?}"),
        }
    }
}

#[test]
fn t1_braid_subcommand_outside_the_list_is_denied() {
    // T1: "`braid` subcommands". A `braid` subcommand not on the
    // declared list is denied (the gate refuses `braid drop-inbox`
    // when only `git` is allowed).
    let (_, gate) = consented_gate();
    let req = SandboxRequest::braid("r1", "drop-inbox", &[]);
    match gate.check(&req) {
        SandboxDecision::Deny {
            reason: DenyReason::BraidSubcommandNotListed,
            ..
        } => {}
        other => panic!("T1 undeclared braid subcommand denied, got {other:?}"),
    }
}

#[test]
fn t1_env_scrub_timeout_and_output_cap_flow_through_on_allow() {
    // T1: the allow decision carries the env-scrub list, the timeout
    // and the output cap so the executor applies them at spawn time.
    let model = CapabilityModel::new("r1", vec![AllowedBinary::braid(&["git"])])
        .with_env_scrub(&["GH_TOKEN", "OPENAI_API_KEY"])
        .with_timeout_ms(5_000)
        .with_output_limit_bytes(4_096);
    let gate = SandboxGate::new();
    assert_eq!(gate.register(model.clone()).len(), 0);
    gate.grant_consent(&model);
    let req = SandboxRequest::braid("r1", "git", &["status"]);
    match gate.check(&req) {
        SandboxDecision::Allow {
            env_scrub,
            timeout_ms,
            output_limit_bytes,
            ..
        } => {
            assert_eq!(
                env_scrub,
                vec!["GH_TOKEN".to_string(), "OPENAI_API_KEY".to_string()]
            );
            assert_eq!(timeout_ms, 5_000);
            assert_eq!(output_limit_bytes, 4_096);
        }
        other @ SandboxDecision::Deny { .. } => panic!("T1 allow carries limits, got {other:?}"),
    }
}
