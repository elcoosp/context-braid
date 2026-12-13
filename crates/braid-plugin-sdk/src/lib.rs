//! The M203 Rust plugin SDK (`docs/milestones/M203.md` T1): the
//! plugin-side half of the M202 host protocol, so a new contributor
//! writes a handler, not a JSON-RPC loop.
//!
//! > **T1.** SDKs (TypeScript, Python, Rust), `braid plugin
//! > new/dev/test/pack`, hot-reload dev mode, local testing against
//! > fake platforms and fixtures.
//! > **T2.** Documentation, 5 example plugins, conformance suite.
//!
//! ## The protocol (the M202 host's wire shape)
//!
//! The daemon (`braid_daemon::plugins`) drives every plugin child over
//! line-delimited JSON-RPC on stdio (the D-03 convention): one
//! `initialize` handshake — the SDK answers with the protocol version
//! it speaks ([`braid_model::plugins::PLUGIN_API_VERSION`]) — then one
//! request per exchange (`action.invoke`, `event`, `fetch`,
//! `fs.write`). [`serve`] implements the plugin side of that contract:
//! it reads requests from any [`BufRead`], dispatches them to a
//! [`PluginHandler`] and writes exactly one reply line per request.
//! Every failure answers as a JSON-RPC error reply — the SDK never
//! panics and never writes protocol-invalid output (INV-11: host
//! messages are data, handler errors are replies, not crashes).
//!
//! ## Writing a plugin
//!
//! Implement [`PluginHandler`] (only the extension points your
//! manifest declares), then call [`serve_stdio`] from `main`. The
//! manifest (see `docs/plugins/sdk.md` and `braid plugin new`) must
//! declare exactly the extension points the handler provides — the
//! host's A2 gate denies anything undeclared before your process is
//! ever contacted.

use braid_model::plugins::PLUGIN_API_VERSION;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::Arc;

/// The JSON-RPC error code for a handler-level failure (the plugin's
/// own `Err`); distinct from the protocol-level codes so the host's
/// conformance suite can tell them apart.
pub const HANDLER_ERROR: i64 = -32000;

/// The JSON-RPC error code for a method the plugin does not implement.
pub const METHOD_NOT_FOUND: i64 = -32601;

/// The JSON-RPC error code for a request line that is not valid JSON.
pub const PARSE_ERROR: i64 = -32700;

/// One extension-point handler. Every method maps to one protocol
/// method; the defaults decline (an honest `Err` becomes a JSON-RPC
/// error reply, never a silent success).
pub trait PluginHandler: Send + Sync {
    /// Runs one declared action (`action.invoke`). `arg` is the parsed
    /// JSON argument the rule supplied.
    ///
    /// # Errors
    ///
    /// Return `Err(message)` to answer a JSON-RPC error reply with
    /// `message` as the text (e.g. an invalid argument shape).
    fn handle_action(&self, action: &str, arg: &Value) -> Result<Value, String>;

    /// Receives one declared event (`event`). Defaults to a decline.
    ///
    /// # Errors
    ///
    /// Return `Err(message)` for a JSON-RPC error reply.
    fn handle_event(&self, event: &str, payload: &Value) -> Result<Value, String> {
        let _ = (event, payload);
        Err("this plugin does not receive events".to_string())
    }

    /// Answers one declared-host fetch (`fetch`). Defaults to a
    /// decline.
    ///
    /// # Errors
    ///
    /// Return `Err(message)` for a JSON-RPC error reply.
    fn handle_fetch(&self, host: &str, params: &Value) -> Result<Value, String> {
        let _ = (host, params);
        Err("this plugin does not fetch".to_string())
    }

    /// Answers one declared-dir write (`fs.write`). Defaults to a
    /// decline.
    ///
    /// # Errors
    ///
    /// Return `Err(message)` for a JSON-RPC error reply.
    fn handle_write(&self, path: &str, content: &Value) -> Result<Value, String> {
        let _ = (path, content);
        Err("this plugin does not write".to_string())
    }
}

/// The plugin identity the handshake advertises (from the manifest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    /// The manifest's `name`.
    pub name: String,
    /// The manifest's `version`.
    pub version: String,
}

impl PluginInfo {
    /// Builds the identity from the manifest fields.
    #[must_use]
    pub fn new(name: &str, version: &str) -> Self {
        Self {
            name: name.to_string(),
            version: version.to_string(),
        }
    }
}

/// Serves the M202 host protocol over `reader`/`writer` until EOF (T1).
/// One line in, one reply line out; the SDK side stays stateless.
///
/// # Errors
///
/// Returns the I/O error only when the reply channel itself breaks
/// (the host closed our stdout) — protocol-level problems answer as
/// JSON-RPC error replies instead.
pub fn serve<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    handler: &Arc<dyn PluginHandler>,
    info: &PluginInfo,
) -> std::io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            // EOF: the host closed the request channel — a clean exit.
            return Ok(());
        }
        let reply = dispatch(line.trim(), handler.as_ref(), info);
        writeln!(writer, "{reply}")?;
        writer.flush()?;
    }
}

/// Serves the protocol over this process's stdio (the `main` helper
/// the templates call).
///
/// # Errors
///
/// Propagates [`serve`]'s I/O errors.
pub fn serve_stdio(handler: &Arc<dyn PluginHandler>, info: &PluginInfo) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(stdin.lock(), stdout.lock(), handler, info)
}

/// Handles one request line and returns the reply line (the shared
/// tail of [`serve`]; also the conformance suite's direct oracle).
#[must_use]
pub fn dispatch(line: &str, handler: &dyn PluginHandler, info: &PluginInfo) -> String {
    let parsed: Result<Value, _> = serde_json::from_str(line);
    let Ok(request) = parsed else {
        return error_reply(
            &Value::Null,
            PARSE_ERROR,
            "the request line is not valid JSON",
        );
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        "initialize" => json!({
            "jsonrpc": "2.0", "id": id,
            "result": {
                "protocolVersion": PLUGIN_API_VERSION,
                "pluginInfo": { "name": info.name, "version": info.version },
            },
        })
        .to_string(),
        "action.invoke" => result_reply(&id, invoke_action(handler, &params)),
        "event" => {
            let event = params.get("event").and_then(Value::as_str).unwrap_or("");
            let payload = params.get("payload").cloned().unwrap_or_else(|| json!({}));
            result_reply(&id, handler.handle_event(event, &payload))
        }
        "fetch" => {
            let host = params.get("host").and_then(Value::as_str).unwrap_or("");
            let fetch_params = params.get("params").cloned().unwrap_or_else(|| json!({}));
            result_reply(&id, handler.handle_fetch(host, &fetch_params))
        }
        "fs.write" => {
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let content = params.get("content").cloned().unwrap_or_else(|| json!({}));
            result_reply(&id, handler.handle_write(path, &content))
        }
        // The protocol-level error: no handler runs for an unknown
        // method.
        _ => error_reply(
            &id,
            METHOD_NOT_FOUND,
            "the request carries an unknown method",
        ),
    }
}

/// Wraps one handler outcome as the reply line (a handler `Err` is a
/// JSON-RPC error reply, never a crash — INV-11).
fn result_reply(id: &Value, result: Result<Value, String>) -> String {
    match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }).to_string(),
        Err(message) => error_reply(id, HANDLER_ERROR, &message),
    }
}

/// The `action.invoke` shape: `params.action` names the action and
/// `params.arg` carries the rule's JSON argument **as a string** (the
/// host sends the raw arg text; the SDK parses it so handlers see a
/// `Value`). A malformed arg answers as a handler error, never a
/// panic.
fn invoke_action(handler: &dyn PluginHandler, params: &Value) -> Result<Value, String> {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "the request carries no action".to_string())?;
    let arg_text = params.get("arg").and_then(Value::as_str).unwrap_or("{}");
    let arg: Value = serde_json::from_str(arg_text)
        .map_err(|err| format!("the action argument is not valid JSON: {err}"))?;
    handler.handle_action(action, &arg)
}

/// Builds one JSON-RPC error reply line.
fn error_reply(id: &Value, code: i64, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The echo handler the examples ship: returns the argument.
    struct Echo;

    impl PluginHandler for Echo {
        fn handle_action(&self, action: &str, arg: &Value) -> Result<Value, String> {
            if action != "echo" {
                return Err(format!("unknown action {action:?}"));
            }
            Ok(json!({ "echo": arg }))
        }
    }

    fn info() -> PluginInfo {
        PluginInfo::new("Echo Plugin", "0.1.0")
    }

    #[test]
    fn handshake_advertises_the_protocol_version() {
        let line = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}
        })
        .to_string();
        let reply: Value = serde_json::from_str(&dispatch(&line, &Echo, &info())).expect("reply");
        assert_eq!(
            reply["result"]["protocolVersion"],
            json!(PLUGIN_API_VERSION)
        );
        assert_eq!(reply["result"]["pluginInfo"]["name"], json!("Echo Plugin"));
    }

    #[test]
    fn action_round_trip_returns_the_handler_value() {
        let line = json!({
            "jsonrpc": "2.0", "id": 2, "method": "action.invoke",
            "params": { "action": "echo", "arg": "{\"text\":\"hi\"}" }
        })
        .to_string();
        let reply: Value = serde_json::from_str(&dispatch(&line, &Echo, &info())).expect("reply");
        assert_eq!(reply["result"]["echo"]["text"], json!("hi"));
    }

    #[test]
    fn handler_error_answers_as_an_error_reply() {
        let line = json!({
            "jsonrpc": "2.0", "id": 3, "method": "action.invoke",
            "params": { "action": "deploy", "arg": "{}" }
        })
        .to_string();
        let reply: Value = serde_json::from_str(&dispatch(&line, &Echo, &info())).expect("reply");
        assert_eq!(reply["error"]["code"], json!(HANDLER_ERROR));
        assert!(
            reply["error"]["message"]
                .as_str()
                .expect("message")
                .contains("unknown action")
        );
    }

    #[test]
    fn unknown_method_answers_method_not_found() {
        let line = json!({
            "jsonrpc": "2.0", "id": 4, "method": "self_destruct", "params": {}
        })
        .to_string();
        let reply: Value = serde_json::from_str(&dispatch(&line, &Echo, &info())).expect("reply");
        assert_eq!(reply["error"]["code"], json!(METHOD_NOT_FOUND));
    }

    #[test]
    fn malformed_line_answers_parse_error_with_null_id() {
        let reply: Value =
            serde_json::from_str(&dispatch("not json", &Echo, &info())).expect("reply");
        assert_eq!(reply["error"]["code"], json!(PARSE_ERROR));
        assert_eq!(reply["id"], json!(null));
    }

    #[test]
    fn serve_loops_until_eof_and_flushes_every_reply() {
        let input = "not json\n\
             {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let mut output: Vec<u8> = Vec::new();
        let handler: Arc<dyn PluginHandler> = Arc::new(Echo);
        serve(
            input.as_bytes(),
            &mut output,
            &handler,
            &PluginInfo::new("p", "0"),
        )
        .expect("serve");
        let text = String::from_utf8(output).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "one reply per request line: {text}");
        assert!(
            lines[0].contains("-32700"),
            "first reply is the parse error: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("protocolVersion"),
            "second is the handshake"
        );
    }
}
