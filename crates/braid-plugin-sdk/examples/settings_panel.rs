//! Example plugin 5/5 — the declarative settings panel
//! (`docs/milestones/M203.md` T2): a plugin-provided settings panel is
//! **data**, never code the daemon executes (INV-11). The action
//! returns the declarative panel JSON the settings surface renders.
//!
//! ```json
//! { "capabilities": { "actions": ["panel"] },
//!   "provides": ["actions", "settings_panels"] }
//! ```

use braid_plugin_sdk::{PluginHandler, PluginInfo, serve_stdio};
use serde_json::{Value, json};
use std::sync::Arc;

struct SettingsPanel;

impl PluginHandler for SettingsPanel {
    fn handle_action(&self, action: &str, _arg: &Value) -> Result<Value, String> {
        if action != "panel" {
            return Err(format!("this plugin only declares `panel`, got {action:?}"));
        }
        // The declarative UI (T2: "settings panels (declarative UI)").
        Ok(json!({
            "panel": {
                "title": "Greeter settings",
                "fields": [
                    { "kind": "string", "key": "greeting", "default": "hello", "label": "Greeting" },
                    { "kind": "bool", "key": "loud", "default": false, "label": "SHOUT the greeting" }
                ],
                "apply": { "action": "panel.apply" }
            }
        }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(
        &(Arc::new(SettingsPanel) as Arc<dyn PluginHandler>),
        &PluginInfo::new("settings-panel", "0.1.0"),
    )
}
