//! M180 demo (`docs/milestones/M180.md`): drives the sandbox gate —
//! registers a per-rule capability model, shows the first-run consent
//! prompt, grants consent, runs an allow-listed `braid git` command,
//! demonstrates the A1 gate denying an unlisted binary and an
//! out-of-dir write, the T3 gate denying argument injection and a PATH
//! trick, and the A2 gate re-prompting when the capabilities change.
//!
//! ```sh
//! cargo run -p braid-daemon --example sandbox_demo
//! ```

use braid_daemon::sandbox::{DenyReason, SandboxDecision, SandboxGate, SandboxRequest};
use braid_model::capabilities::{AllowedBinary, CapabilityModel};

fn main() {
    let gate = SandboxGate::new();

    println!("M180 action sandboxing — capability model + consent + escape gate\n");

    // 1. Register a per-rule capability model (T1): the rule may run
    //    `braid git`, write under `/repo/braid`, scrub `GH_TOKEN`.
    let model = CapabilityModel::new("deploy-notify", vec![AllowedBinary::braid(&["git"])])
        .with_write_dirs(&["/repo/braid"])
        .with_env_scrub(&["GH_TOKEN"]);
    let errors = gate.register(model.clone());
    println!(
        "register model for `{}`: {} validation error(s)",
        model.rule_id,
        errors.len()
    );

    // 2. T2: first-run prompt. The gate denies with `NeedsConsent`.
    let req = SandboxRequest::braid("deploy-notify", "git", &["status"]);
    println!(
        "run braid git (no consent yet) → {:?}",
        reason_of(&gate.check(&req))
    );

    // 3. Grant consent (T2) and re-run.
    gate.grant_consent(&model);
    println!(
        "run braid git (consented)      → {:?}",
        allow_or_deny(&gate.check(&req))
    );

    // 4. A1: an unlisted binary is denied.
    let evil = SandboxRequest::absolute("deploy-notify", "/usr/bin/evil", &["--flag"]);
    println!(
        "run /usr/bin/evil (unlisted)  → {:?}",
        reason_of(&gate.check(&evil))
    );

    // 5. A1: a write outside the declared dirs is denied.
    let write_out =
        SandboxRequest::braid("deploy-notify", "git", &["status"]).writing_to("/etc/passwd");
    println!(
        "write /etc/passwd (outside)   → {:?}",
        reason_of(&gate.check(&write_out))
    );

    // 6. T3: argument injection is denied.
    let inject = SandboxRequest::braid("deploy-notify", "git", &["status; rm -rf /"]);
    println!(
        "inject `; rm -rf /`          → {:?}",
        reason_of(&gate.check(&inject))
    );

    // 7. T3: a PATH trick (bare name) is denied.
    let path_trick = SandboxRequest::absolute("deploy-notify", "ls", &[]);
    println!(
        "run `ls` (PATH trick)        → {:?}",
        reason_of(&gate.check(&path_trick))
    );

    // 8. A2: changing the capabilities re-triggers consent.
    let mut expanded = model.clone();
    expanded
        .binaries
        .push(AllowedBinary::absolute("/usr/bin/make"));
    assert_eq!(gate.register(expanded.clone()).len(), 0);
    let make = SandboxRequest::absolute("deploy-notify", "/usr/bin/make", &[]);
    println!(
        "after adding /usr/bin/make   → {:?} (re-prompt)",
        reason_of(&gate.check(&make))
    );
    gate.grant_consent(&expanded);
    println!(
        "after re-granting consent    → {:?}",
        allow_or_deny(&gate.check(&make))
    );
}

fn reason_of(decision: &SandboxDecision) -> String {
    match decision {
        SandboxDecision::Deny { reason, .. } => format!("Deny({})", reason.as_str()),
        SandboxDecision::Allow { .. } => "Allow".to_string(),
    }
}

fn allow_or_deny(decision: &SandboxDecision) -> &'static str {
    match decision {
        SandboxDecision::Allow { .. } => "Allow",
        SandboxDecision::Deny {
            reason: DenyReason::NeedsConsent,
            ..
        } => "Deny(needs_consent)",
        SandboxDecision::Deny {
            reason: DenyReason::ConsentDrift,
            ..
        } => "Deny(consent_drift)",
        SandboxDecision::Deny { .. } => "Deny",
    }
}
