//! Criterion bench for the M197 MCP client bridge
//! (`docs/milestones/M197.md`): the `mcp.call` executor hot paths —
//! the allow-listed call through a scripted transport, the allow-list
//! deny and the unconfigured-bridge deny — so a rule firing
//! `mcp.call` stays inside the M27 budget as the server list grows.
//! Runs with `cargo bench -p braid-daemon --bench mcp_bridge_criterion`.

use braid_daemon::actions::{Action as _, ActionContext, ActionLibrary, ActionOutcome};
use braid_daemon::mcp_bridge::{McpCallError, McpCallExecutor, McpClient, install};
use braid_model::config_v2::{McpServerV2, McpTransportV2, McpV2};
use braid_model::rules::ActionRef;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;

/// A zero-latency transport: the output the executor carries as data.
struct InstantClient;

impl McpClient for InstantClient {
    fn call_tool(
        &self,
        _server: &McpServerV2,
        _tool: &str,
        _arguments: &serde_json::Value,
    ) -> Result<String, McpCallError> {
        Ok("mcp tool output".to_string())
    }
}

/// Ten configured servers (each allow-listing `forecast`), the scale a
/// multi-server operator reaches.
fn bridge_config() -> McpV2 {
    McpV2 {
        servers: (0..10)
            .map(|index| McpServerV2 {
                name: format!("server-{index}"),
                transport: McpTransportV2::Http {
                    url: "http://127.0.0.1:9/mcp".to_string(),
                },
                allowed_tools: vec!["forecast".to_string()],
                timeout_ms: 10_000,
                max_output_bytes: 256 * 1024,
            })
            .collect(),
    }
}

/// The `mcp.call` argument JSON for `server`.
fn call_arg(server: &str) -> String {
    format!(r#"{{"server":"{server}","tool":"forecast","arguments":{{"city":"Oslo"}}}}"#)
}

/// One library with the bridge installed and the rule enabled.
fn installed_library() -> ActionLibrary {
    let mut library = ActionLibrary::builtin();
    install(&mut library, &bridge_config(), Arc::new(InstantClient));
    library.enable_for_rule("r1");
    library
}

fn bench_allow_path(c: &mut Criterion) {
    let library = installed_library();
    let ctx = ActionContext::new().with("mcp");
    let action = ActionRef::new("mcp.call", &call_arg("server-9"));
    c.bench_function("mcp_bridge/allow_path", |b| {
        b.iter(|| {
            let outcome = library.run(black_box(&action), "r1", &ctx);
            black_box(matches!(outcome, ActionOutcome::Ran { .. }));
        });
    });
}

fn bench_allowlist_deny(c: &mut Criterion) {
    let library = installed_library();
    let ctx = ActionContext::new().with("mcp");
    let action = ActionRef::new(
        "mcp.call",
        r#"{"server":"server-9","tool":"files","arguments":{}}"#,
    );
    c.bench_function("mcp_bridge/allowlist_deny", |b| {
        b.iter(|| {
            let outcome = library.run(black_box(&action), "r1", &ctx);
            black_box(matches!(outcome, ActionOutcome::Denied { .. }));
        });
    });
}

fn bench_unconfigured_deny(c: &mut Criterion) {
    // The builtin library's disabled executor: the deny-everything path
    // an unconfigured daemon takes (T2).
    let library = ActionLibrary::builtin();
    let ctx = ActionContext::new().with("mcp");
    let action = ActionRef::new("mcp.call", &call_arg("server-0"));
    c.bench_function("mcp_bridge/unconfigured_deny", |b| {
        b.iter(|| {
            let outcome = library.run(black_box(&action), "r1", &ctx);
            black_box(matches!(outcome, ActionOutcome::Denied { .. }));
        });
    });
}

fn bench_arg_parse_only(c: &mut Criterion) {
    // The executor's parse+gate half without the transport (the cost a
    // rule evaluation pays before any I/O).
    let executor = McpCallExecutor::new(bridge_config(), Arc::new(InstantClient));
    let ctx = ActionContext::new().with("mcp");
    let arg = call_arg("server-9");
    c.bench_function("mcp_bridge/parse_and_gate", |b| {
        b.iter(|| {
            let outcome = executor.execute(black_box(&arg), &ctx);
            black_box(matches!(outcome, ActionOutcome::Ran { .. }));
        });
    });
}

criterion_group!(
    benches,
    bench_allow_path,
    bench_allowlist_deny,
    bench_unconfigured_deny,
    bench_arg_parse_only,
);
criterion_main!(benches);
