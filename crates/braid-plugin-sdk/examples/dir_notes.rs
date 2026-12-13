//! Example plugin 3/5 — the directory notes writer (`docs/milestones/M203.md`
//! T2): a `fs.write` handler that persists small note files inside the
//! one declared directory. The daemon gate already refuses paths
//! outside the declared dir; the handler re-checks the component
//! boundary so a bug in the gate can never turn into an escape (A2:
//! defence in depth).
//!
//! ```json
//! { "capabilities": { "write_dirs": ["/tmp/braid-notes"] } }
//! ```

use braid_plugin_sdk::{PluginHandler, PluginInfo, serve_stdio};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const DECLARED_DIR: &str = "/tmp/braid-notes";

struct DirNotes;

impl PluginHandler for DirNotes {
    fn handle_action(&self, _action: &str, _arg: &Value) -> Result<Value, String> {
        Err("this plugin does not declare actions".to_string())
    }

    fn handle_write(&self, path: &str, content: &Value) -> Result<Value, String> {
        let inside = path == DECLARED_DIR
            || (path.starts_with(DECLARED_DIR)
                && path.as_bytes().get(DECLARED_DIR.len()) == Some(&b'/'));
        if !inside {
            return Err(format!("path {path:?} is outside {DECLARED_DIR:?}"));
        }
        let text = content
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "content.text (string) is required".to_string())?;
        std::fs::write(Path::new(path), text).map_err(|err| format!("writing {path:?}: {err}"))?;
        Ok(json!({ "written": path, "bytes": text.len() }))
    }
}

fn main() -> std::io::Result<()> {
    serve_stdio(
        &(Arc::new(DirNotes) as Arc<dyn PluginHandler>),
        &PluginInfo::new("dir-notes", "0.1.0"),
    )
}
