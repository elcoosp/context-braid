//! The M197 MCP client bridge for rules (`docs/milestones/M197.md`):
//! lets rules call user-approved MCP tools as actions.
//!
//! > **T1.** "Configure servers (stdio/HTTP) with sandboxing and
//! > per-tool permissions; actions `mcp.call`; timeouts and output
//! > limits."
//! > **T2.** "Secrets from Keychain only; no automatic tool discovery
//! > execution without consent."
//! > **T3.** "Test with mock servers including malicious responses
//! > (prompt-injection-style payloads treated as data)."
//!
//! ## Where the bridge sits
//!
//! The M178 rules engine never executes side effects — it emits an
//! action reference the M179 action library resolves. This module is the
//! library-side executor for the plan's `mcp.call` action:
//! [`McpCallExecutor`] implements the library's
//! [`Action`](crate::actions::Action) trait, reads the servers from the
//! `[mcp]` config section ([`McpV2`](braid_model::config_v2::McpV2)) and
//! drives the transport behind the [`McpClient`] seam. The action keeps
//! the catalogue's
//! [`SafetyClass::Restricted`](braid_model::actions::SafetyClass::Restricted)
//! class, so a rule must also be per-rule enabled (the M180/A2 gate)
//! before any transport call happens.
//!
//! ## Safety posture (A1/A2)
//!
//! - **Allow-list first (A1):** a server must exist in the config *and*
//!   the tool must be on that server's `allowed_tools` before anything
//!   is spawned or posted. An unconfigured bridge denies everything
//!   ([`ActionLibrary::builtin`] registers the disabled executor).
//! - **Outputs are data (A1/T3):** a tool's output is carried verbatim
//!   (bounded by `max_output_bytes`) in the
//!   [`ActionOutcome::Ran`](crate::actions::ActionOutcome::Ran) effect —
//!   it is never parsed into engine instructions, never fed back as an
//!   event and never triggers another call. The engine itself reads only
//!   the redacted event fields (`rules_engine.rs`); there is no
//!   output→rule path at all.
//! - **Failures degrade (A2):** unknown servers, unlisted tools,
//!   timeouts, transport errors and oversized outputs all answer as
//!   [`ActionOutcome::Denied`] — the rule engine keeps firing.
//! - **No automatic discovery (T2):** the bridge has no discovery API —
//!   tools run only when a rule's `mcp.call` action resolves through the
//!   library. Secrets stay in the Keychain vault (M74); the bridge never
//!   reads or stores credentials itself.

use crate::actions::{Action, ActionContext, ActionOutcome};
use braid_model::actions::{ActionSpec, ParamSpec, SafetyClass};
use braid_model::config_v2::{McpServerV2, McpTransportV2, McpV2};
use std::sync::Arc;
use std::time::Duration;

/// Why one `mcp.call` failed (the reason string rides the
/// [`ActionOutcome::Denied`] effect; never a panic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpCallError {
    /// The bridge has no configured servers (the disabled default).
    Unconfigured,
    /// The referenced server is not in the `[mcp]` section.
    UnknownServer(String),
    /// The tool is not on the server's allow-list (A1).
    ToolNotAllowed { server: String, tool: String },
    /// The transport did not answer within the server's timeout (T1).
    Timeout,
    /// The transport failed (spawn, I/O, HTTP status).
    Transport(String),
    /// The output exceeded the server's `max_output_bytes` (T1).
    OutputLimit { limit: usize },
    /// The server's reply is not a usable JSON-RPC result.
    BadResponse(String),
    /// The `mcp.call` argument is not the expected JSON shape.
    InvalidArgs(String),
}

impl std::fmt::Display for McpCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unconfigured => {
                write!(f, "the MCP bridge is not configured ([mcp] section)")
            }
            Self::UnknownServer(name) => write!(f, "MCP server {name:?} is not configured"),
            Self::ToolNotAllowed { server, tool } => {
                write!(
                    f,
                    "tool {tool:?} is not allow-listed on MCP server {server:?}"
                )
            }
            Self::Timeout => write!(f, "the MCP call timed out"),
            Self::Transport(detail) => write!(f, "MCP transport error: {detail}"),
            Self::OutputLimit { limit } => {
                write!(
                    f,
                    "the MCP tool output exceeded the {limit}-byte output limit"
                )
            }
            Self::BadResponse(detail) => {
                write!(f, "the MCP server reply is unusable: {detail}")
            }
            Self::InvalidArgs(detail) => {
                write!(f, "the mcp.call argument is malformed: {detail}")
            }
        }
    }
}

impl std::error::Error for McpCallError {}

/// The transport seam (T1): one implementation per transport — the stdio
/// and HTTP clients for the real daemon, deterministic mocks for tests.
pub trait McpClient: Send + Sync {
    /// Calls `tool` on `server` with `arguments`, returning the tool's
    /// text output (already bounded by the server's output limit at the
    /// transport layer too).
    ///
    /// # Errors
    ///
    /// [`McpCallError`] for every failure class; the executor maps each
    /// to a graceful denial (A2).
    fn call_tool(
        &self,
        server: &McpServerV2,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<String, McpCallError>;
}

/// The executor behind the plan's `mcp.call` action (T1): parses the
/// action reference's JSON argument, enforces the allow-list gate (A1)
/// and the output limit (T1), drives the [`McpClient`] transport and
/// carries the output as opaque data (A1/T3).
pub struct McpCallExecutor {
    config: McpV2,
    client: Arc<dyn McpClient>,
}

impl McpCallExecutor {
    /// Builds the executor over `config` and `client`.
    #[must_use]
    pub fn new(config: McpV2, client: Arc<dyn McpClient>) -> Self {
        Self { config, client }
    }

    /// The disabled executor [`ActionLibrary::builtin`] registers: no
    /// servers, a client that refuses everything — so the catalogue
    /// shows `mcp.call` while an unconfigured bridge denies it (T2).
    #[must_use]
    pub fn disabled() -> Self {
        Self::new(McpV2::default(), Arc::new(UnconfiguredClient))
    }

    /// The action's declarative spec (T1: the `mcp.call` shape —
    /// restricted, `mcp`-capability-gated, JSON argument).
    #[must_use]
    pub fn spec() -> ActionSpec {
        ActionSpec::new(
            "mcp.call",
            SafetyClass::Restricted,
            "Call one allow-listed tool on a user-configured MCP server (M197).",
            vec![
                ParamSpec::new("server", "The configured MCP server name ([mcp] section)."),
                ParamSpec::new(
                    "tool",
                    "The tool name — must be on the server's allow-list.",
                ),
                ParamSpec::new("arguments", "The JSON object passed to the tool."),
            ],
            "MCP call: {arg}",
            vec!["mcp".to_string()],
        )
    }
}

impl Action for McpCallExecutor {
    fn spec(&self) -> ActionSpec {
        Self::spec()
    }

    /// Executes one `mcp.call` under `ctx` (A1/A2): every failure class
    /// answers as [`ActionOutcome::Denied`]; the output rides
    /// [`ActionOutcome::Ran`] verbatim as data. Never panics.
    fn execute(&self, arg: &str, ctx: &ActionContext) -> ActionOutcome {
        match self.run_checked(arg, ctx) {
            Ok(effect) => ActionOutcome::Ran {
                name: "mcp.call".to_string(),
                arg: arg.to_string(),
                effect,
            },
            Err(err) => ActionOutcome::Denied {
                name: "mcp.call".to_string(),
                reason: err.to_string(),
            },
        }
    }
}

impl McpCallExecutor {
    /// The checked path behind [`Action::execute`]: capability gate →
    /// parse → server lookup → allow-list → transport → output cap.
    fn run_checked(&self, arg: &str, ctx: &ActionContext) -> Result<String, McpCallError> {
        // The capability gate (T2 sandboxing): the executor context must
        // grant `mcp` before any transport work.
        if !ctx.has("mcp") {
            return Err(McpCallError::InvalidArgs(
                "missing capability (requires [\"mcp\"])".to_string(),
            ));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(arg).map_err(|err| McpCallError::InvalidArgs(err.to_string()))?;
        let server_name = parsed
            .get("server")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| McpCallError::InvalidArgs("missing `server`".to_string()))?
            .to_string();
        let tool = parsed
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| McpCallError::InvalidArgs("missing `tool`".to_string()))?
            .to_string();
        let arguments = parsed
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        if !arguments.is_object() {
            return Err(McpCallError::InvalidArgs(
                "`arguments` must be a JSON object".to_string(),
            ));
        }

        if self.config.servers.is_empty() {
            return Err(McpCallError::Unconfigured);
        }
        let server = self
            .config
            .servers
            .iter()
            .find(|server| server.name == server_name)
            .ok_or_else(|| McpCallError::UnknownServer(server_name.clone()))?;
        // The allow-list gate (A1): only allow-listed tools run.
        if !server.allowed_tools.iter().any(|allowed| allowed == &tool) {
            return Err(McpCallError::ToolNotAllowed {
                server: server.name.clone(),
                tool: tool.clone(),
            });
        }
        let output = self.client.call_tool(server, &tool, &arguments)?;
        // The output cap (T1) — enforced at the executor too, so every
        // transport is bounded even if its own cap is looser.
        if output.len() > server.max_output_bytes {
            return Err(McpCallError::OutputLimit {
                limit: server.max_output_bytes,
            });
        }
        // The output is data (A1/T3): carried verbatim, never parsed
        // into instructions, never re-fed into the engine.
        Ok(format!("mcp.call {server_name}.{tool} → {output}"))
    }
}

/// The disabled default transport (T2): refuses every call so the
/// catalogue's `mcp.call` entry cannot run before the operator
/// configured the bridge.
struct UnconfiguredClient;

impl McpClient for UnconfiguredClient {
    fn call_tool(
        &self,
        _server: &McpServerV2,
        _tool: &str,
        _arguments: &serde_json::Value,
    ) -> Result<String, McpCallError> {
        Err(McpCallError::Unconfigured)
    }
}

/// Registers (or replaces) the `mcp.call` executor on `library` with the
/// operator's server config and transport — the daemon's and the CLI's
/// wire-up point (T1). The action keeps its Restricted class: rules must
/// still be per-rule enabled
/// ([`crate::actions::ActionLibrary::enable_for_rule`]).
pub fn install(
    library: &mut crate::actions::ActionLibrary,
    config: &McpV2,
    client: Arc<dyn McpClient>,
) {
    library.register(Box::new(McpCallExecutor::new(config.clone(), client)));
}

/// The stdio transport (T1): spawns the configured MCP server process
/// (argv direct, never a shell), speaks the JSON-RPC handshake plus
/// `tools/call` over its stdio, bounds every read by the server's
/// timeout and output limit, and kills the child on exit.
pub struct StdioMcpClient {
    /// The handshake identity the spawned server sees.
    client_name: String,
}

impl StdioMcpClient {
    /// A client announcing `braid-rules` at the handshake.
    #[must_use]
    pub fn new() -> Self {
        Self {
            client_name: "braid-rules".to_string(),
        }
    }

    /// The handshake → tools/call conversation over one child process.
    fn drive(
        child: &mut std::process::Child,
        client_name: &str,
        server: &McpServerV2,
        tool: &str,
        arguments: &serde_json::Value,
        timeout: Duration,
    ) -> Result<String, McpCallError> {
        use std::io::Write as _;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpCallError::Transport("child stdin unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpCallError::Transport("child stdout unavailable".to_string()))?;

        // One reader thread feeds every stdout line into a channel; the
        // main thread bounds each wait by the server's timeout (T1) — a
        // silent server degrades to [`McpCallError::Timeout`], never a
        // wedged rule.
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let read_cap = u64::try_from(server.max_output_bytes.saturating_add(1)).unwrap_or(u64::MAX);
        std::thread::spawn(move || {
            use std::io::Read as _;
            let mut reader = std::io::BufReader::new(stdout.take(read_cap));
            let mut line = String::new();
            loop {
                line.clear();
                match std::io::BufRead::read_line(&mut reader, &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if tx.send(line.clone()).is_err() {
                            return;
                        }
                    }
                }
            }
        });

        let initialize = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": client_name, "version": env!("CARGO_PKG_VERSION") },
            },
        });
        let call = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let mut exchange = |request: &serde_json::Value| -> Result<String, McpCallError> {
            writeln!(stdin, "{request}")
                .map_err(|err| McpCallError::Transport(format!("writing the request: {err}")))?;
            stdin
                .flush()
                .map_err(|err| McpCallError::Transport(format!("flushing the request: {err}")))?;
            rx.recv_timeout(timeout).map_err(|_| McpCallError::Timeout)
        };

        // The handshake reply must be a JSON-RPC result (shape-lax: the
        // bridge only requires the result envelope, per the local-server
        // reality of T1's stdio/HTTP pair).
        let handshake = exchange(&initialize)?;
        if !handshake.contains("\"result\"") {
            return Err(McpCallError::BadResponse(handshake.trim().to_string()));
        }
        // The tools/call reply carries the content blocks.
        let reply = exchange(&call)?;
        parse_tool_text(&reply)
    }
}

impl Default for StdioMcpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl McpClient for StdioMcpClient {
    fn call_tool(
        &self,
        server: &McpServerV2,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<String, McpCallError> {
        let McpTransportV2::Stdio { command, args } = &server.transport else {
            return Err(McpCallError::Transport(format!(
                "server {:?} is not a stdio server",
                server.name
            )));
        };
        let timeout = Duration::from_millis(server.timeout_ms);
        let mut child = std::process::Command::new(command)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|err| McpCallError::Transport(format!("spawning {command:?}: {err}")))?;
        let outcome = Self::drive(
            &mut child,
            &self.client_name,
            server,
            tool,
            arguments,
            timeout,
        );
        // The child's pipes close when the handles drop; whichever way
        // the call went, the engine degrades gracefully (A2).
        let _ = child.kill();
        // best-effort teardown: the pipes close with the handles either way (M29 rationale)
        let _ = child.wait();
        outcome
    }
}

/// Parses one JSON-RPC `tools/call` reply into the tool's text output
/// (the shared tail of both transports).
fn parse_tool_text(reply: &str) -> Result<String, McpCallError> {
    let parsed: serde_json::Value = serde_json::from_str(reply.trim())
        .map_err(|err| McpCallError::BadResponse(err.to_string()))?;
    let result = parsed
        .get("result")
        .ok_or_else(|| McpCallError::BadResponse("the reply carries no result".to_string()))?;
    if result
        .get("isError")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let message = result
            .get("content")
            .and_then(serde_json::Value::as_array)
            .and_then(|blocks| blocks.first())
            .and_then(|block| block.get("text"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("tool error");
        return Err(McpCallError::Transport(message.to_string()));
    }
    let mut text = String::new();
    for block in result
        .get("content")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| McpCallError::BadResponse("the result carries no content".to_string()))?
    {
        if let Some(piece) = block.get("text").and_then(serde_json::Value::as_str) {
            text.push_str(piece);
        }
    }
    Ok(text)
}

/// The HTTP transport (T1): POSTs the JSON-RPC handshake and the
/// `tools/call` to the configured local endpoint, bounded by the
/// server's timeout. Secrets never ride these requests — the transport
/// sends only the rule's arguments (T2: "Secrets from Keychain only").
pub struct HttpMcpClient {
    /// The shared blocking client (per-call timeouts come from the
    /// server config, not the shared client).
    inner: reqwest::blocking::Client,
}

impl HttpMcpClient {
    /// Builds the transport over a fresh blocking client.
    ///
    /// # Errors
    ///
    /// [`McpCallError::Transport`] when the underlying client cannot be
    /// built (TLS backend failure).
    pub fn new() -> Result<Self, McpCallError> {
        let inner = reqwest::blocking::Client::builder()
            .build()
            .map_err(|err| McpCallError::Transport(err.to_string()))?;
        Ok(Self { inner })
    }
}

impl McpClient for HttpMcpClient {
    fn call_tool(
        &self,
        server: &McpServerV2,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<String, McpCallError> {
        let McpTransportV2::Http { url } = &server.transport else {
            return Err(McpCallError::Transport(format!(
                "server {:?} is not an HTTP server",
                server.name
            )));
        };
        let timeout = Duration::from_millis(server.timeout_ms);
        let initialize = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "braid-rules", "version": env!("CARGO_PKG_VERSION") },
            },
        });
        let call = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let exchange = |request: &serde_json::Value| -> Result<serde_json::Value, McpCallError> {
            let response = self
                .inner
                .post(url)
                .json(request)
                .timeout(timeout)
                .send()
                .map_err(|err| {
                    if err.is_timeout() {
                        McpCallError::Timeout
                    } else {
                        McpCallError::Transport(err.to_string())
                    }
                })?;
            let status = response.status();
            if !status.is_success() {
                return Err(McpCallError::Transport(format!("HTTP {status}")));
            }
            response
                .json::<serde_json::Value>()
                .map_err(|err| McpCallError::BadResponse(err.to_string()))
        };
        let handshake = exchange(&initialize)?;
        if handshake.get("result").is_none() {
            return Err(McpCallError::BadResponse(
                "the handshake carries no result".to_string(),
            ));
        }
        let reply = exchange(&call)?;
        let text = parse_tool_text(
            &serde_json::to_string(&reply)
                .map_err(|err| McpCallError::BadResponse(err.to_string()))?,
        )?;
        Ok(text)
    }
}

/// The `mcp.call` action reference helper (T1): builds the JSON argument
/// string a rule authors — the exact shape [`McpCallExecutor::execute`]
/// parses.
#[must_use]
pub fn call_argument(server: &str, tool: &str, arguments: &serde_json::Value) -> String {
    serde_json::json!({ "server": server, "tool": tool, "arguments": arguments }).to_string()
}
