//! Example plugin 2/5 — the host greeter (`docs/milestones/M203.md`
//! T2): a `fetch` handler for one exactly-declared host. The daemon's
//! A2 gate refuses every other host before this process is contacted.
//!
//! ```json
//! { "capabilities": { "network_hosts": ["api.example.com"] } }
//! ```
//!
//! The handler here answers deterministically (no real network call)
//! so the example stays a fixture; a real plugin would perform its
//! fetch inside `handle_fetch`, knowing the host already passed the
//! manifest gate.

use braid_plugin_sdk::{PluginHandler, PluginInfo, serve_stdio};
use serde_json::{Value, json};
use std::sync::Arc;

const DECLARED_HOST: &str = "api.example.com";

struct HostGreeter;

impl PluginHandler for HostGreeter {
    fn handle_action(&self, _action: &str, _arg: &Value) -> Result<Value, String> {
        Err("this plugin does not declare actions".to_string())
    }

    fn handle_fetch(&self, host: &str, _params: &Value) -> Result<Value, String> {
        if host != DECLARED_HOST {
            return Err(format!("only {DECLARED_HOST} is declared, got {host:?}"));
        }
        Ok(json!({
            "status": 200,
            "greeting": "hello from the declared host",
        }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(
        &(Arc::new(HostGreeter) as Arc<dyn PluginHandler>),
        &PluginInfo::new("host-greeter", "0.1.0"),
    )
}
