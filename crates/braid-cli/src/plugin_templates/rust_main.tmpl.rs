// {{PLUGIN_ID}} — a ContextBraid plugin (the `braid plugin new` Rust
// scaffold). One declared action, `echo`, served through the Rust SDK
// (`braid-plugin-sdk`): the SDK owns the M202 host protocol; you own
// the handler. See README.md for the build + test steps.
use braid_plugin_sdk::{serve_stdio, PluginHandler, PluginInfo};
use serde_json::{json, Value};
use std::sync::Arc;

struct Plugin;

impl PluginHandler for Plugin {
    fn handle_action(&self, action: &str, arg: &Value) -> Result<Value, String> {
        if action != "echo" {
            // The host gate already refuses undeclared actions (A2);
            // this reply keeps the protocol honest if one slips in.
            return Err(format!("this plugin declares `echo`, got {action:?}"));
        }
        Ok(json!({ "echo": arg }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(&(Arc::new(Plugin) as Arc<dyn PluginHandler>), &PluginInfo::new("{{PLUGIN_ID}}", "0.1.0"))
}
