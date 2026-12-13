//! Example plugin 1/5 — the echo action (`docs/milestones/M203.md`
//! T2): one declared action that returns its argument. The manifest
//! this example pairs with declares exactly:
//!
//! ```json
//! { "capabilities": { "actions": ["echo"] }, "provides": ["actions"] }
//! ```
//!
//! Try it against the real host gate:
//!
//! ```sh
//! cargo build -p braid-plugin-sdk --example echo_action
//! # manifest entry → target/debug/examples/echo_action
//! braid plugin test <plugin-dir>
//! ```

use braid_plugin_sdk::{PluginHandler, PluginInfo, serve_stdio};
use serde_json::{Value, json};
use std::sync::Arc;

struct EchoPlugin;

impl PluginHandler for EchoPlugin {
    fn handle_action(&self, action: &str, arg: &Value) -> Result<Value, String> {
        if action != "echo" {
            // Undeclared/unknown: a JSON-RPC error reply, never a panic.
            return Err(format!("this plugin only declares `echo`, got {action:?}"));
        }
        Ok(json!({ "echo": arg }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(
        &(Arc::new(EchoPlugin) as Arc<dyn PluginHandler>),
        &PluginInfo::new("echo-action", "0.1.0"),
    )
}
