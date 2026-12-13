//! M202 demo (`docs/milestones/M202.md`): drives the plugin host —
//! registers a manifest, shows the T3 first-run consent prompt, runs a
//! declared action and a declared event over the deterministic
//! scripted transport, demonstrates the A2 gate denying an undeclared
//! action, an undeclared host and an out-of-dir write, flips the T3
//! kill switch, and shows the T1 quarantine after repeated failures.
//!
//! ```sh
//! cargo run -p braid-daemon --example plugins_demo
//! ```

use braid_daemon::plugins::{PluginDecision, PluginFailureReason, PluginHost, ScriptedTransport};
use braid_model::plugins::{PluginCapabilities, PluginLimits, PluginManifest};
use std::sync::Arc;

fn main() {
    println!("M202 plugin architecture — manifest + gates + transport + lifecycle\n");

    let host = PluginHost::new();

    // 1. Register a validated manifest (T1): the plugin may run one
    //    action, receive one event, contact one host and write under
    //    one directory — nothing else (A2).
    let manifest = PluginManifest::new(
        "demo",
        "Demo Plugin",
        "/bin/true",
        PluginCapabilities::new()
            .with_actions(&["echo"])
            .with_events(&["session.working"])
            .with_network_hosts(&["api.example.com"])
            .with_write_dirs(&["/tmp/plugin-sandbox"]),
    )
    .with_limits(PluginLimits::new().with_restart_budget(1));
    println!(
        "register `{}`: {} validation error(s)",
        manifest.id,
        braid_model::plugins::validate(&manifest).len()
    );
    assert!(host.register(manifest.clone()).is_empty());
    host.set_transport(
        "demo",
        Arc::new(ScriptedTransport::looping(
            "{\"result\":{\"echo\":\"done\"}}",
        )),
    );

    // 2. T3: first-run prompt. The gate denies with `needs_consent`.
    println!(
        "call echo (no consent yet) → {}",
        describe(&host.call_action("demo", "echo", "{}"))
    );

    // 3. Grant consent (T3) and run the declared action + event.
    host.grant_consent(&manifest);
    println!(
        "call echo (consented)      → {}",
        describe(&host.call_action("demo", "echo", "{}"))
    );
    println!(
        "deliver session.working    → {}",
        describe(&host.deliver_event("demo", "session.working", "{\"id\":\"s1\"}"))
    );

    // 4. A2: an undeclared action, host and write path are denied at
    //    the gate — the plugin process is never contacted.
    println!(
        "call deploy (undeclared)   → {}",
        describe(&host.call_action("demo", "deploy", "{}"))
    );
    println!(
        "fetch evil.example.net     → {}",
        describe(&host.request_network("demo", "evil.example.net", "{}"))
    );
    println!(
        "write /etc/passwd          → {}",
        describe(&host.write_file("demo", "/etc/passwd", "{}"))
    );

    // 5. T3: the kill switch denies everything until re-enabled.
    host.set_enabled(false);
    println!(
        "kill switch closed         → {}",
        describe(&host.call_action("demo", "echo", "{}"))
    );
    host.set_enabled(true);

    // 6. T1 lifecycle: an exhausted script (the faulty-plugin stand-in)
    //    fails the exchange; with restart_budget 1 the slot is
    //    quarantined and the next call is denied without a spawn.
    let flaky = PluginManifest::new(
        "flaky",
        "Flaky Plugin",
        "/bin/true",
        PluginCapabilities::new().with_actions(&["echo"]),
    )
    .with_limits(PluginLimits::new().with_restart_budget(1));
    assert!(host.register(flaky.clone()).is_empty());
    host.grant_consent(&flaky);
    // No canned replies: every exchange fails (the fault injection).
    host.set_transport("flaky", Arc::new(ScriptedTransport::new(&[])));
    println!(
        "flaky call (fault)         → {}",
        describe(&host.call_action("flaky", "echo", "{}"))
    );
    println!(
        "flaky call (quarantined)   → {}",
        describe(&host.call_action("flaky", "echo", "{}"))
    );
    host.reset_quarantine("flaky");
    println!("flaky quarantine reset (operator repair path)");

    // 7. T3: the status + per-plugin metrics snapshot.
    for status in host.status() {
        let counters = host.metrics_snapshot()[&status.id];
        println!(
            "status {}: enabled={} healthy={} negotiated_api={} calls={} denied={} failures={}",
            status.id,
            status.enabled,
            status.healthy,
            status.negotiated_api,
            counters.calls,
            counters.denied,
            counters.failures
        );
    }
}

fn describe(decision: &PluginDecision) -> String {
    match decision {
        PluginDecision::Ran { reply, .. } => format!("Ran({reply})"),
        PluginDecision::Denied { reason, .. } => format!("Denied({})", reason.as_str()),
        PluginDecision::Failed { reason, .. } => format!("Failed({})", failure_token(reason)),
    }
}

/// The stable failure token (the demo prints the same vocabulary the
/// audit/CLI surfaces use).
fn failure_token(reason: &PluginFailureReason) -> String {
    match reason {
        PluginFailureReason::Timeout => "timeout".to_string(),
        PluginFailureReason::Crashed { code } => format!("crashed {code}"),
        PluginFailureReason::Protocol(_) => "protocol".to_string(),
        PluginFailureReason::OutputLimit { .. } => "output_limit".to_string(),
        PluginFailureReason::Transport(_) => "transport".to_string(),
    }
}
