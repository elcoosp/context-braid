//! M202 — Plugin architecture (`docs/milestones/M202.md`): out-of-process,
//! capability-based plugins that extend sensors, actions, providers and UI
//! panels.
//!
//! The first failing tests encode the milestone's acceptance criteria,
//! quoted for plan-fidelity:
//!
//! > **A1.** A faulty plugin cannot crash or stall the daemon
//! > (fault-injection tests).
//! > **A2.** Plugins cannot exceed declared capabilities (negative
//! > tests).
//!
//! and the scope they pin:
//!
//! > **T1.** Plugin runtime: subprocess JSON-RPC ... with manifests
//! > declaring capabilities (events, actions, network hosts, filesystem
//! > scopes); lifecycle, crash isolation, resource limits.
//! > **T2.** Extension points: adapters (data), forge providers,
//! > terminal/editor drivers, actions, notification renderers, settings
//! > panels.
//! > **T3.** Permission prompts, signing/verification, kill switch,
//! > per-plugin logs and metrics.
//! > **T4.** Version negotiation with the local API.
//!
//! The deterministic exchange partner is the in-repo `ScriptedTransport`
//! (the M2 fake-platform convention); the fault-injection tests spawn
//! real `/bin/sh` children so A1 exercises the actual process boundary.

use braid_daemon::plugins::{
    PluginDecision, PluginDenyReason, PluginFailureReason, PluginHost, PluginTransport,
    ScriptedTransport,
};
use braid_model::actions::SafetyClass;
use braid_model::plugins::{
    PLUGIN_API_VERSION, PluginCapabilities, PluginError, PluginLimits, PluginManifest,
};
use std::sync::{Arc, Mutex};

/// A valid manifest for `id` with `capabilities` and a scripted transport
/// never spawned by these tests.
fn manifest(id: &str, capabilities: PluginCapabilities) -> PluginManifest {
    PluginManifest::new(id, "Test Plugin", "/bin/true", capabilities)
}

/// Capabilities declaring one action, one event, one host, one dir.
fn echo_capabilities() -> PluginCapabilities {
    PluginCapabilities::new()
        .with_actions(&["echo"])
        .with_events(&["session.working"])
        .with_network_hosts(&["api.example.com"])
        .with_write_dirs(&["/tmp/plugin-sandbox"])
}

/// A scripted transport answering the `initialize` handshake
/// automatically (at the host's protocol version) and the request with
/// `reply` (the happy path).
fn scripted_ok(reply: &str) -> Arc<dyn PluginTransport> {
    Arc::new(ScriptedTransport::new(&[reply]))
}

// ---------------------------------------------------------------------------
// A1 — a faulty plugin cannot crash or stall the daemon.
// ---------------------------------------------------------------------------

/// A child that exits before any reply: the exchange fails with
/// `Crashed`, the daemon's host stays usable, and a healthy plugin keeps
/// answering.
#[test]
fn a1_faulty_plugin_cannot_crash_or_stall_the_daemon() -> std::io::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let crasher = write_script(dir.path(), "crash.sh", "#!/bin/sh\nexit 3\n")?;
    let healthy = write_script(
        dir.path(),
        "healthy.sh",
        "#!/bin/sh\nread -r init\nread -r req\necho '{\"result\":{\"protocolVersion\":1}}'\necho '{\"result\":{\"echo\":\"done\"}}'\n",
    )?;

    let host = PluginHost::new();
    let bad = manifest("crasher", echo_capabilities()).with_entry(&crasher, &[]);
    let good = manifest("healthy", echo_capabilities()).with_entry(&healthy, &[]);
    assert!(host.register(bad).is_empty(), "crasher must register");
    assert!(host.register(good).is_empty(), "healthy must register");
    host.grant_consent(&host.manifest("crasher").expect("crasher manifest"));
    host.grant_consent(&host.manifest("healthy").expect("healthy manifest"));

    // The fault injection: the crashing plugin is contacted through the
    // real process boundary and fails without taking the host down.
    let decision = host.call_action("crasher", "echo", "{}");
    assert!(
        matches!(
            &decision,
            PluginDecision::Failed {
                reason: PluginFailureReason::Crashed { code: 3 },
                ..
            }
        ),
        "expected Crashed(3), got {decision:?}"
    );
    // A1: the daemon (the host) is still alive and the healthy plugin
    // still answers after the fault.
    let after = host.call_action("healthy", "echo", "{\"text\":\"hi\"}");
    assert!(
        matches!(&after, PluginDecision::Ran { reply, .. } if reply.contains("done")),
        "healthy plugin must answer after the fault, got {after:?}"
    );
    Ok(())
}

/// A silent child: the exchange must fail within the declared RPC budget
/// (the resource limit from T1), never wedging the caller.
#[test]
fn a1_hanging_plugin_times_out_within_the_declared_rpc_budget() -> std::io::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let hanger = write_script(
        dir.path(),
        "hang.sh",
        "#!/bin/sh\nread -r init\nread -r req\nsleep 30\n",
    )?;
    let host = PluginHost::new();
    let m = manifest("hanger", echo_capabilities())
        .with_entry("/bin/sh", &["-c", &hanger])
        .with_limits(PluginLimits::new().with_rpc_timeout_ms(300));
    assert!(host.register(m).is_empty());
    host.grant_consent(&host.manifest("hanger").expect("manifest"));

    let started = std::time::Instant::now();
    let decision = host.call_action("hanger", "echo", "{}");
    let elapsed = started.elapsed();
    assert!(
        matches!(
            &decision,
            PluginDecision::Failed {
                reason: PluginFailureReason::Timeout,
                ..
            }
        ),
        "expected Timeout, got {decision:?}"
    );
    // The declared budget bounds the wait: 300 ms cap plus scheduling
    // slack, far below the child's 30 s sleep.
    assert!(
        elapsed.as_millis() < 5_000,
        "timeout must bound the wait, took {elapsed:?}"
    );
    Ok(())
}

/// The restart budget (T1 lifecycle): after `restart_budget` consecutive
/// failures the plugin is quarantined — further calls are denied without
/// spawning the faulty child again — until an explicit reset.
#[test]
fn a1_restart_budget_quarantines_a_repeatedly_failing_plugin() -> std::io::Result<()> {
    let dir = tempfile::tempdir().expect("tempdir");
    let crasher = write_script(dir.path(), "crash2.sh", "#!/bin/sh\nexit 9\n")?;
    let host = PluginHost::new();
    let m = manifest("flaky", echo_capabilities())
        .with_entry(&crasher, &[])
        .with_limits(PluginLimits::new().with_restart_budget(2));
    assert!(host.register(m).is_empty());
    host.grant_consent(&host.manifest("flaky").expect("manifest"));

    for _ in 0..2 {
        assert!(matches!(
            host.call_action("flaky", "echo", "{}"),
            PluginDecision::Failed { .. }
        ));
    }
    // The budget is exhausted: the gate denies without another spawn.
    assert!(matches!(
        host.call_action("flaky", "echo", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::Quarantined,
            ..
        }
    ));
    // An explicit reset gives the plugin a fresh budget (the operator's
    // kill-switch/repair path, T3).
    assert!(host.reset_quarantine("flaky"));
    assert!(matches!(
        host.call_action("flaky", "echo", "{}"),
        PluginDecision::Failed { .. }
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// A2 — plugins cannot exceed declared capabilities.
// ---------------------------------------------------------------------------

#[test]
fn a2_undeclared_action_is_denied() {
    let host = PluginHost::new();
    let m = manifest("echoer", echo_capabilities());
    assert!(host.register(m).is_empty());
    host.grant_consent(&host.manifest("echoer").expect("manifest"));
    host.set_transport("echoer", scripted_ok("{\"result\":{\"echo\":\"done\"}}"));

    // "deploy" is not on the manifest's action allow-list: the gate
    // refuses before any process is spawned.
    let decision = host.call_action("echoer", "deploy", "{}");
    assert!(matches!(
        &decision,
        PluginDecision::Denied {
            reason: PluginDenyReason::ActionNotDeclared,
            ..
        }
    ));
    // The declared action goes through.
    let ok = host.call_action("echoer", "echo", "{}");
    assert!(matches!(&ok, PluginDecision::Ran { .. }), "got {ok:?}");
}

#[test]
fn a2_undeclared_network_host_and_write_dir_are_denied() {
    let host = PluginHost::new();
    let m = manifest("gated", echo_capabilities());
    assert!(host.register(m).is_empty());
    host.grant_consent(&host.manifest("gated").expect("manifest"));
    host.set_transport(
        "gated",
        Arc::new(ScriptedTransport::looping("{\"result\":{}}")),
    );

    let host_denied = host.request_network("gated", "evil.example.net", "{}");
    assert!(matches!(
        &host_denied,
        PluginDecision::Denied {
            reason: PluginDenyReason::HostNotDeclared,
            ..
        }
    ));
    let write_denied = host.write_file("gated", "/etc/passwd", "{}");
    assert!(matches!(
        &write_denied,
        PluginDecision::Denied {
            reason: PluginDenyReason::WriteOutsideDeclaredDirs,
            ..
        }
    ));
    // The declared host/dir pass the gate and reach the transport.
    assert!(matches!(
        host.request_network("gated", "api.example.com", "{}"),
        PluginDecision::Ran { .. }
    ));
    assert!(matches!(
        host.write_file("gated", "/tmp/plugin-sandbox/note.txt", "{}"),
        PluginDecision::Ran { .. }
    ));
}

/// The kill switch (T3): one switch denies every plugin call until the
/// operator re-enables plugins.
#[test]
fn a2_kill_switch_denies_every_plugin_call_until_re_enabled() {
    let host = PluginHost::new();
    let m = manifest("switched", echo_capabilities());
    assert!(host.register(m).is_empty());
    host.grant_consent(&host.manifest("switched").expect("manifest"));
    host.set_transport("switched", scripted_ok("{\"result\":{}}"));

    host.set_enabled(false);
    assert!(matches!(
        host.call_action("switched", "echo", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::KillSwitch,
            ..
        }
    ));
    assert!(matches!(
        host.request_network("switched", "api.example.com", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::KillSwitch,
            ..
        }
    ));
    // Per-plugin disable (T3) has the same effect for one plugin only.
    host.set_enabled(true);
    host.set_plugin_enabled("switched", false);
    assert!(matches!(
        host.call_action("switched", "echo", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::PluginDisabled,
            ..
        }
    ));
    host.set_plugin_enabled("switched", true);
    assert!(matches!(
        host.call_action("switched", "echo", "{}"),
        PluginDecision::Ran { .. }
    ));
}

// ---------------------------------------------------------------------------
// T2/T3/T4 — consent lifecycle, event gating, status/metrics, negotiation.
// ---------------------------------------------------------------------------

#[test]
fn t3_first_run_consent_and_capability_drift_re_prompt() {
    let host = PluginHost::new();
    let m = manifest("consented", echo_capabilities());
    assert!(host.register(m.clone()).is_empty());
    host.set_transport("consented", scripted_ok("{\"result\":{}}"));

    // First run: no recorded consent — denied (T3 permission prompts).
    assert!(matches!(
        host.call_action("consented", "echo", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::NeedsConsent,
            ..
        }
    ));
    host.grant_consent(&m);
    host.set_transport(
        "consented",
        Arc::new(ScriptedTransport::looping("{\"result\":{}}")),
    );
    assert!(matches!(
        host.call_action("consented", "echo", "{}"),
        PluginDecision::Ran { .. }
    ));
    // A capability change re-triggers consent (the M180 A2 semantics
    // applied to plugin manifests).
    let mut expanded = m.clone();
    expanded.capabilities.actions.insert("deploy".to_string());
    assert_eq!(host.register(expanded.clone()), Vec::<PluginError>::new());
    assert!(matches!(
        host.call_action("consented", "echo", "{}"),
        PluginDecision::Denied {
            reason: PluginDenyReason::ConsentDrift,
            ..
        }
    ));
    host.grant_consent(&expanded);
    assert!(matches!(
        host.call_action("consented", "echo", "{}"),
        PluginDecision::Ran { .. }
    ));
}

#[test]
fn t2_event_delivery_is_gated_by_the_declared_event_set() {
    let host = PluginHost::new();
    let m = manifest("watcher", echo_capabilities());
    assert!(host.register(m.clone()).is_empty());
    host.grant_consent(&m);
    let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let transport =
        Arc::new(ScriptedTransport::new(&["{\"result\":{}}"]).with_sent_log(sent.clone()));
    host.set_transport("watcher", transport);

    // Declared event: forwarded to the plugin over the transport.
    let ok = host.deliver_event("watcher", "session.working", "{\"id\":\"s1\"}");
    assert!(matches!(&ok, PluginDecision::Ran { .. }), "got {ok:?}");
    // Undeclared event: denied at the gate, never sent (A2).
    let denied = host.deliver_event("watcher", "session.secret", "{}");
    assert!(matches!(
        &denied,
        PluginDecision::Denied {
            reason: PluginDenyReason::EventNotDeclared,
            ..
        }
    ));
    assert_eq!(
        sent.lock()
            .expect("log")
            .iter()
            .filter(|line| line.contains("\"event\""))
            .count(),
        1,
        "only the declared event may reach the plugin"
    );
    assert!(
        sent.lock()
            .expect("log")
            .iter()
            .all(|line| !line.contains("session.secret")),
        "the undeclared event must never be sent"
    );
}

#[test]
fn t3_status_and_metrics_surface_per_plugin_health() {
    let host = PluginHost::new();
    let m = manifest("watched", echo_capabilities()).with_provides(&["actions"]);
    assert!(host.register(m.clone()).is_empty());
    host.grant_consent(&m);
    host.set_transport("watched", scripted_ok("{\"result\":{}}"));
    let _ = host.call_action("watched", "echo", "{}");
    let _ = host.call_action("watched", "nope", "{}");

    let status = host.status();
    assert_eq!(status.len(), 1, "one registered plugin");
    let st = &status[0];
    assert_eq!(st.id, "watched");
    assert!(st.enabled, "enabled by default (the kill switch is open)");
    assert!(st.healthy);
    assert_eq!(st.negotiated_api, PLUGIN_API_VERSION);
    assert!(
        st.provides.iter().any(|p| p == "actions"),
        "status must surface the declared extension points, got {:?}",
        st.provides
    );
    let counters = host.metrics_snapshot();
    let c = &counters["watched"];
    assert_eq!(c.calls, 1, "one transport call");
    assert_eq!(c.denied, 1, "one denied action");
    // T2: the extension points a plugin provides are queryable as
    // registration records (the seam the consuming subsystems read).
    let regs = host.registrations();
    assert!(
        regs.iter()
            .any(|r| r.plugin == "watched" && r.point == "actions"),
        "the actions registration record must be queryable, got {regs:?}"
    );
}

#[test]
fn t4_plugin_api_version_negotiation_is_enforced() {
    // Registration-time negotiation: a manifest declaring an unsupported
    // api_version is rejected, not loaded (T4).
    let host = PluginHost::new();
    let future = manifest("future", echo_capabilities()).with_api_version(PLUGIN_API_VERSION + 5);
    assert!(matches!(
        host.register(future).as_slice(),
        [PluginError::ApiUnsupported { .. }]
    ));
    let past = manifest("past", echo_capabilities()).with_api_version(0);
    assert!(matches!(
        host.register(past).as_slice(),
        [PluginError::ApiUnsupported { .. }]
    ));
    // The matching version registers and the handshake's advertised
    // protocol version is enforced on every exchange (a plugin that
    // answers with a different version fails closed, T4).
    let ok = manifest("current", echo_capabilities()).with_api_version(PLUGIN_API_VERSION);
    assert!(host.register(ok.clone()).is_empty());
    host.grant_consent(&ok);
    let wrong = Arc::new(
        ScriptedTransport::new(&["{\"result\":{}}"])
            .with_handshake("{\"result\":{\"protocolVersion\":99}}"),
    );
    host.set_transport("current", wrong);
    assert!(matches!(
        host.call_action("current", "echo", "{}"),
        PluginDecision::Failed {
            reason: PluginFailureReason::Protocol(_),
            ..
        }
    ));
}

/// The T2 actions extension point is live: a plugin action rides the
/// M179 action library behind the same `Action` seam as the built-ins
/// (the catalogue is "open to extension (plugins, M202)" — `actions.rs`).
#[test]
fn t2_plugin_actions_extension_point_is_live() {
    let host = PluginHost::new();
    let m = manifest("actioned", echo_capabilities()).with_provides(&["actions"]);
    assert!(host.register(m.clone()).is_empty());
    host.grant_consent(&m);
    host.set_transport("actioned", scripted_ok("{\"result\":{\"text\":\"ok\"}}"));

    let host = Arc::new(host);
    let mut library = braid_daemon::actions::ActionLibrary::builtin();
    braid_daemon::plugin_actions::install(&mut library, &host);
    // The plugin's declared action resolves through the library with a
    // restricted safety class (third-party code).
    let spec = library
        .spec_for("plugin.actioned.echo")
        .expect("plugin action must be registered on the library");
    assert_eq!(spec.safety, SafetyClass::Restricted);
    // The safety gate (A2) applies to plugin actions like every
    // restricted action: a rule that has not enabled it is denied.
    let denied = library.run(
        &braid_model::rules::ActionRef {
            name: "plugin.actioned.echo".to_string(),
            arg: "{}".to_string(),
        },
        "rule-1",
        &braid_daemon::actions::ActionContext::new(),
    );
    assert!(
        matches!(denied, braid_daemon::actions::ActionOutcome::Denied { .. }),
        "restricted plugin action must need per-rule enablement, got {denied:?}"
    );
    library.enable_for_rule("rule-1");
    let outcome = library.run(
        &braid_model::rules::ActionRef {
            name: "plugin.actioned.echo".to_string(),
            arg: "{}".to_string(),
        },
        "rule-1",
        &braid_daemon::actions::ActionContext::new(),
    );
    assert!(
        matches!(&outcome, braid_daemon::actions::ActionOutcome::Ran { .. }),
        "declared + consented plugin action must run, got {outcome:?}"
    );
}

/// Helper: write an executable `sh` script into `dir` and return its
/// absolute path (the manifest entry for the fault-injection children).
/// Returns `Result` because the clippy test exemptions scope to
/// `#[test]`-annotated functions, not bare helpers.
fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::io::Result<String> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    let mut file = std::fs::File::create(&path)?;
    file.write_all(body.as_bytes())?;
    file.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    Ok(path.to_string_lossy().into_owned())
}
