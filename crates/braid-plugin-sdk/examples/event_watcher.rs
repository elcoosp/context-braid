//! Example plugin 4/5 — the event watcher (`docs/milestones/M203.md`
//! T2): receives the declared events and logs a one-line summary to
//! stderr (stdout is the protocol channel — never log to it).
//!
//! ```json
//! { "capabilities": { "events": ["session.working", "session.completed"] } }
//! ```

use braid_plugin_sdk::{PluginHandler, PluginInfo, serve_stdio};
use serde_json::{Value, json};
use std::sync::Arc;

struct EventWatcher;

impl PluginHandler for EventWatcher {
    fn handle_action(&self, _action: &str, _arg: &Value) -> Result<Value, String> {
        Err("this plugin does not declare actions".to_string())
    }

    fn handle_event(&self, event: &str, payload: &Value) -> Result<Value, String> {
        if event != "session.working" && event != "session.completed" {
            // The host already gates this; the handler answers the
            // protocol honestly if a bug ever slips one through.
            return Err(format!("event {event:?} is not declared"));
        }
        let session = payload.get("id").and_then(Value::as_str).unwrap_or("?");
        eprintln!("event-watcher: {event} for session {session}");
        Ok(json!({ "observed": event, "session": session }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(
        &(Arc::new(EventWatcher) as Arc<dyn PluginHandler>),
        &PluginInfo::new("event-watcher", "0.1.0"),
    )
}
