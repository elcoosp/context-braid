//! The M196 MCP server (`docs/milestones/M196.md`): ContextBraid's
//! workspace context exposed over the Model Context Protocol so other
//! agents and tools can query repos, sessions, artifacts and context
//! packs.
//!
//! > **T1.** "`braid mcp` stdio (and local HTTP-over-UDS bridge)
//! > implementing tools (`list_workspaces`, `get_session_status`,
//! > `build_context_pack`, `list_artifacts`, `focus_workspace`) and
//! > resources; read-only by default."
//! > **T2.** "Permission model: per-client allowlists, per-tool consent
//! > prompts, audit log; rate limits."
//!
//! ## Protocol surface
//!
//! A strict JSON-RPC 2.0 subset of the MCP stdio transport (newline-
//! delimited messages, protocol version `2024-11-05`): `initialize`,
//! `notifications/initialized`, `ping`, `tools/list`, `tools/call`,
//! `resources/list` and `resources/read`. The same message handler backs
//! the local HTTP-over-UDS bridge ([`serve_http_over_uds`]) so an MCP
//! streamable-HTTP client on the same machine reaches the identical
//! surface (POST `/mcp`; plain JSON bodies, never a chunked stream).
//!
//! ## Permission model (T2, A1, A2)
//!
//! - **Read-only by default (A1):** the one write-capable tool
//!   (`focus_workspace`) is refused unless the operator started the
//!   server with explicit enablement ([`McpServerConfig::allow_write`] —
//!   the headless form of the plan's per-tool consent prompt).
//! - **Per-client allowlists (T2):** when
//!   [`McpServerConfig::allowed_clients`] is non-empty, a client whose
//!   `initialize` name is not listed is rejected at the handshake and all
//!   its calls are refused.
//! - **Rate limits (T2):** a per-client fixed-window budget on tool and
//!   resource calls ([`McpServerConfig::rate_limit_per_minute`]).
//! - **Audit log (A2):** every request (allowed or denied) appends one
//!   JSONL record to [`McpServerConfig::audit_path`] with the client,
//!   method, tool and decision — the seam the cockpit UI surfaces.
//!
//! ## The backend seam
//!
//! [`McpBackend`] is the one seam between the protocol layer and the
//! daemon: registry-backed tools read the dashboard over the protocol v2
//! socket ([`DaemonMcpBackend`]), the context-pack tool renders locally
//! through the M145 pack builder, the artifact tool reads the M131
//! store, and tests inject a deterministic fake — no macOS, no browser,
//! no live daemon required.

use braid_proto::v2::DashboardPayload;
use braid_store::pack::{ContextPackBuilder as _, DefaultPackBuilder, PackLimits, PackRequest};
use clap::Parser as _;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, Read as _, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::warn;

/// The MCP protocol version this server speaks (the 2024-11-05 baseline
/// every reference client negotiates first).
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// The server name reported in the `initialize` result.
pub const SERVER_NAME: &str = "context-braid";

/// JSON-RPC: invalid JSON was received (the -32700 parse error).
const PARSE_ERROR: i64 = -32700;
/// JSON-RPC: the method does not exist (-32601).
const METHOD_NOT_FOUND: i64 = -32601;
/// MCP server extension: the per-client rate budget is exhausted.
const RATE_LIMITED: i64 = -32000;
/// MCP server extension: the client is not on the operator's allowlist.
const CLIENT_NOT_ALLOWED: i64 = -32001;

/// Why one tool or resource call failed (the message rides the MCP
/// `isError` content block; never a panic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolError {
    /// The stable machine code (`not_found`, `invalid_params`, …).
    pub code: String,
    /// The human-readable message (safe to surface to the client).
    pub message: String,
}

impl McpToolError {
    /// Builds an error with `code` and `message`.
    #[must_use]
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for McpToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for McpToolError {}

/// One workspace (repository) the registry tracks — the
/// `list_workspaces` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSummary {
    /// The repository display name.
    pub repo_name: String,
    /// The absolute repository path.
    pub repo_path: String,
    /// The current git branch.
    pub git_branch: String,
    /// The dirty-file count.
    pub dirty_files: usize,
    /// How many tracked agent sessions the workspace carries.
    pub sessions: usize,
}

/// One agent session's status — the `get_session_status` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStatusSummary {
    /// The repository the session works in.
    pub repo_name: String,
    /// The `browser:window:tab` reference.
    pub tab_ref: String,
    /// The tab title.
    pub title: String,
    /// The conversation URL.
    pub url: String,
    /// The M38 machine state (`working`, `idle`, …).
    pub status: String,
    /// The last update (epoch ms).
    pub updated_at_ms: u64,
    /// Whether the tab is currently focused.
    pub is_focused: bool,
}

/// One stored artifact — the `list_artifacts` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSummary {
    /// The stable artifact id.
    pub id: String,
    /// What the artifact is (`archive`, `context_pack`, …).
    pub kind: String,
    /// Where it came from.
    pub source: String,
    /// The content size in bytes.
    pub size_bytes: u64,
    /// When it was ingested (epoch ms).
    pub created_at_ms: u64,
}

/// The seam between the MCP protocol layer and the daemon (T1): one
/// implementation per deployment — the daemon-backed one for the real
/// cockpit, deterministic fakes for tests and demos.
pub trait McpBackend: Send + Sync {
    /// Lists the tracked workspaces (registry-backed).
    ///
    /// # Errors
    ///
    /// When the registry cannot be reached.
    fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, McpToolError>;

    /// Reads one session's status. `session_ref` accepts a repository
    /// name (its most recent session) or a `browser:window:tab` reference.
    ///
    /// # Errors
    ///
    /// [`McpToolError`] with code `not_found` when no session matches.
    fn get_session_status(&self, session_ref: &str) -> Result<SessionStatusSummary, McpToolError>;

    /// Renders the context pack for `repo_name` (the M145 builder; the
    /// pack text is secret-scrubbed and budget-bounded before it leaves
    /// the process).
    ///
    /// # Errors
    ///
    /// [`McpToolError`] with code `not_found` when the repository is
    /// unknown, or the render failure.
    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError>;

    /// Lists up to `limit` stored artifacts (newest first).
    ///
    /// # Errors
    ///
    /// [`McpToolError`] with code `invalid_params` for a zero limit, or
    /// the store failure.
    fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactSummary>, McpToolError>;

    /// Focuses `repo_name`'s agent tab — the one write-capable tool (A1:
    /// refused unless the operator enabled writes).
    ///
    /// # Errors
    ///
    /// When the daemon rejects the focus request.
    fn focus_workspace(&self, repo_name: &str) -> Result<(), McpToolError>;

    /// Reads one resource body by URI (the `braid://` catalogue).
    ///
    /// # Errors
    ///
    /// [`McpToolError`] with code `not_found` for an unknown URI.
    fn read_resource(&self, uri: &str) -> Result<String, McpToolError>;
}

/// The operator policy (T2). The zero value is the safe default: read
/// only, every client allowed, no rate budget, no audit file.
#[derive(Debug, Clone, Default)]
pub struct McpServerConfig {
    /// Enables the write-capable tool (A1: "write-capable tools require
    /// explicit user enablement").
    pub allow_write: bool,
    /// The client allowlist (T2); empty means every client may connect.
    pub allowed_clients: Vec<String>,
    /// Tool/resource calls per client per 60 s window (T2); `None` means
    /// unbounded.
    pub rate_limit_per_minute: Option<u32>,
    /// The JSONL audit log path (A2); `None` disables the file (the demo
    /// writes to tracing instead).
    pub audit_path: Option<PathBuf>,
}

/// One connection's handshake state: the client identity and whether the
/// MCP lifecycle (initialize first, then calls) is satisfied.
#[derive(Debug, Clone, Default)]
pub struct ClientSession {
    /// The client's `initialize` name (empty until the handshake).
    pub client_name: String,
    /// Whether `initialize` completed.
    pub initialized: bool,
    /// Whether the client was rejected (allowlist) — every call refused.
    pub rejected: bool,
}

impl ClientSession {
    /// A fresh, uninitialized session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// One audit record (A2): one JSONL line per request, allowed or denied.
#[derive(Debug, Serialize)]
struct AuditRecord<'a> {
    ts_ms: u64,
    client: &'a str,
    method: &'a str,
    tool: Option<&'a str>,
    decision: &'a str,
    detail: String,
}

/// The per-client fixed-window rate limiter (T2).
#[derive(Default)]
struct RateLimiter {
    /// client → (window start ms, calls in window).
    windows: BTreeMap<String, (u64, u32)>,
}

impl RateLimiter {
    /// Returns `true` when `client` may make one more call under a
    /// `limit`-per-minute budget (`None` is unbounded).
    fn admit(&mut self, client: &str, limit: Option<u32>, now_ms: u64) -> bool {
        let Some(limit) = limit else {
            return true;
        };
        let window = self
            .windows
            .entry(client.to_string())
            .or_insert((now_ms, 0));
        if now_ms.saturating_sub(window.0) >= 60_000 {
            *window = (now_ms, 0);
        }
        if window.1 >= limit {
            return false;
        }
        window.1 += 1;
        true
    }
}

/// One advertised tool's declarative description (name, description and
/// the JSON-schema input the reference clients render).
struct ToolDef {
    name: &'static str,
    description: &'static str,
    schema: serde_json::Value,
    write: bool,
}

/// Builds the tool catalogue (T1: exactly the five plan-named tools).
fn tool_catalogue() -> Vec<ToolDef> {
    fn schema(properties: &[(&str, &str, &str)], required: &[&str]) -> serde_json::Value {
        let mut props = serde_json::Map::new();
        for (name, ty, description) in properties {
            props.insert(
                (*name).to_string(),
                serde_json::json!({"type": ty, "description": description}),
            );
        }
        serde_json::json!({
            "type": "object",
            "properties": props,
            "required": required,
        })
    }
    vec![
        ToolDef {
            name: "list_workspaces",
            description: "List the git repositories (workspaces) tracked, with branch, dirty-file count and tracked session count.",
            schema: schema(&[], &[]),
            write: false,
        },
        ToolDef {
            name: "get_session_status",
            description: "Read one agent session's status. `session` accepts a repository name (its most recent session) or a `browser:window:tab` reference.",
            schema: schema(
                &[(
                    "session",
                    "string",
                    "Repository name or browser:window:tab reference",
                )],
                &["session"],
            ),
            write: false,
        },
        ToolDef {
            name: "build_context_pack",
            description: "Build a budgeted, secret-scrubbed context pack (Markdown) for one repository — the M145 builder.",
            schema: schema(
                &[(
                    "repo",
                    "string",
                    "The repository name as listed by list_workspaces",
                )],
                &["repo"],
            ),
            write: false,
        },
        ToolDef {
            name: "list_artifacts",
            description: "List the stored artifacts (agent ZIP drops, context packs) newest first.",
            schema: schema(&[("limit", "integer", "Maximum entries (default 20)")], &[]),
            write: false,
        },
        ToolDef {
            name: "focus_workspace",
            description: "Focus the agent tab of one repository (the one write-capable tool; requires the operator to enable writes).",
            schema: schema(
                &[("repo", "string", "The repository name to focus")],
                &["repo"],
            ),
            write: true,
        },
    ]
}

/// The fixed resource catalogue (T1: "and resources").
fn resource_catalogue() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "uri": "braid://workspaces",
            "name": "Workspaces",
            "description": "The tracked repositories with branch and session counts (JSON).",
            "mimeType": "application/json",
        }),
        serde_json::json!({
            "uri": "braid://sessions",
            "name": "Agent sessions",
            "description": "Every tracked agent session with its machine state (JSON).",
            "mimeType": "application/json",
        }),
    ]
}

/// The MCP server (M196): the protocol layer over any [`McpBackend`].
pub struct McpServer<B: McpBackend> {
    backend: B,
    config: McpServerConfig,
    rate_limiter: Mutex<RateLimiter>,
}

impl<B: McpBackend> McpServer<B> {
    /// Builds a server over `backend` under `config`.
    #[must_use]
    pub fn new(backend: B, config: McpServerConfig) -> Self {
        Self {
            backend,
            config,
            rate_limiter: Mutex::new(RateLimiter::default()),
        }
    }

    /// The backend (the write-enablement test inspects the call log).
    #[must_use]
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Handles one newline-delimited JSON-RPC message. Returns the reply
    /// line (without the trailing newline) or `None` for notifications —
    /// the same function both transports ([`Self::serve`],
    /// [`serve_http_over_uds`]) and the tests drive.
    pub fn handle_message(&self, line: &str, session: &mut ClientSession) -> Option<String> {
        let mut parsed: serde_json::Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => {
                return Some(Self::error_reply(
                    None,
                    PARSE_ERROR,
                    "parse error: the line is not valid JSON",
                ));
            }
        };
        let Some(obj) = parsed.as_object_mut() else {
            return Some(Self::error_reply(
                None,
                PARSE_ERROR,
                "parse error: the message is not an object",
            ));
        };
        let Some(method) = obj
            .get("method")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
        else {
            return Some(Self::error_reply(
                obj.get("id"),
                METHOD_NOT_FOUND,
                "the message carries no method",
            ));
        };
        let id = obj.get("id").cloned();
        let is_notification = id.is_none();

        // Notifications never reply; the lifecycle notification just
        // confirms the handshake.
        if is_notification {
            return None;
        }

        match method.as_str() {
            "initialize" => Some(self.initialize(&method, id.as_ref(), obj.get("params"), session)),
            "ping" => {
                self.audit(&method, session, None, "allowed", "ping");
                Some(Self::result_reply(id.as_ref(), &serde_json::json!({})))
            }
            "tools/list" => {
                self.audit(&method, session, None, "allowed", "catalogue");
                Some(Self::result_reply(
                    id.as_ref(),
                    &serde_json::json!({ "tools": tool_reply() }),
                ))
            }
            "tools/call" => Some(self.tools_call(&method, id.as_ref(), obj.get("params"), session)),
            "resources/list" => {
                self.audit(&method, session, None, "allowed", "catalogue");
                Some(Self::result_reply(
                    id.as_ref(),
                    &serde_json::json!({ "resources": resource_catalogue() }),
                ))
            }
            "resources/read" => {
                Some(self.resources_read(&method, id.as_ref(), obj.get("params"), session))
            }
            _ => Some(Self::error_reply(
                id.as_ref(),
                METHOD_NOT_FOUND,
                format!("method not found: {method}"),
            )),
        }
    }

    /// The `initialize` handshake: negotiates the protocol version,
    /// applies the per-client allowlist (T2) and announces capabilities.
    fn initialize(
        &self,
        method: &str,
        id: Option<&serde_json::Value>,
        params: Option<&serde_json::Value>,
        session: &mut ClientSession,
    ) -> String {
        // The client announces itself in `clientInfo.name` (T2: the
        // allowlist identity); an unnamed client stays `unknown`.
        session.client_name = params
            .and_then(|params| params.get("clientInfo"))
            .and_then(|info| info.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        if !self.config.allowed_clients.is_empty()
            && !self
                .config
                .allowed_clients
                .iter()
                .any(|name| name == &session.client_name)
        {
            session.rejected = true;
            self.audit(
                method,
                session,
                None,
                "denied",
                "client not on the allowlist",
            );
            return Self::error_reply(
                id,
                CLIENT_NOT_ALLOWED,
                format!(
                    "client {:?} is not on the operator allowlist",
                    session.client_name
                ),
            );
        }
        session.initialized = true;
        self.audit(method, session, None, "allowed", "handshake accepted");
        Self::result_reply(
            id,
            &serde_json::json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {}, "resources": {} },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "title": "ContextBraid",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        )
    }

    /// The `tools/call` dispatcher: rate limit (T2), the write gate (A1),
    /// then the backend call with tool-shaped errors (never a panic).
    fn tools_call(
        &self,
        method: &str,
        id: Option<&serde_json::Value>,
        params: Option<&serde_json::Value>,
        session: &mut ClientSession,
    ) -> String {
        if let Some(reply) = self.lifecycle_guard(method, id, session) {
            return reply;
        }
        let name = params
            .and_then(|params| params.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let arguments = params
            .and_then(|params| params.get("arguments"))
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(reply) = self.rate_guard(method, &name, id, session) {
            return reply;
        }
        let catalogue = tool_catalogue();
        let Some(def) = catalogue.iter().find(|def| def.name == name) else {
            self.audit(method, session, Some(&name), "denied", "unknown tool");
            return Self::tool_error_reply(
                id,
                &McpToolError::new("not_found", format!("unknown tool: {name}")),
            );
        };
        if def.write && !self.config.allow_write {
            self.audit(method, session, Some(&name), "denied", "write not enabled");
            return Self::tool_error_reply(
                id,
                &McpToolError::new(
                    "permission_denied",
                    "focus_workspace is write-capable and the server was not started with \
                     explicit write enablement (--allow-write)",
                ),
            );
        }
        let outcome = match name.as_str() {
            "list_workspaces" => self.backend.list_workspaces().map(|workspaces| {
                serde_json::to_string_pretty(&workspaces).unwrap_or_else(|_| "[]".to_string())
            }),
            "get_session_status" => {
                let reference = arguments
                    .get("session")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if reference.is_empty() {
                    Err(McpToolError::new(
                        "invalid_params",
                        "the `session` argument is required",
                    ))
                } else {
                    self.backend
                        .get_session_status(&reference)
                        .and_then(|status| {
                            serde_json::to_string_pretty(&status)
                                .map_err(|err| McpToolError::new("internal", err.to_string()))
                        })
                }
            }
            "build_context_pack" => {
                let repo = arguments
                    .get("repo")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if repo.is_empty() {
                    Err(McpToolError::new(
                        "invalid_params",
                        "the `repo` argument is required",
                    ))
                } else {
                    self.backend.build_context_pack(&repo)
                }
            }
            "list_artifacts" => {
                let limit = arguments
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(20);
                match usize::try_from(limit) {
                    Ok(limit) => self.backend.list_artifacts(limit).and_then(|artifacts| {
                        serde_json::to_string_pretty(&artifacts)
                            .map_err(|err| McpToolError::new("internal", err.to_string()))
                    }),
                    Err(_) => Err(McpToolError::new(
                        "invalid_params",
                        "the `limit` argument overflows",
                    )),
                }
            }
            "focus_workspace" => {
                let repo = arguments
                    .get("repo")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if repo.is_empty() {
                    Err(McpToolError::new(
                        "invalid_params",
                        "the `repo` argument is required",
                    ))
                } else {
                    self.backend
                        .focus_workspace(&repo)
                        .map(|()| format!("focused the agent tab of {repo}"))
                }
            }
            _ => Err(McpToolError::new(
                "not_found",
                format!("unknown tool: {name}"),
            )),
        };
        match outcome {
            Ok(text) => {
                self.audit(method, session, Some(&name), "allowed", "tool ran");
                Self::tool_text_reply(id, &text, false)
            }
            Err(err) => {
                self.audit(method, session, Some(&name), "denied", &err.message);
                Self::tool_error_reply(id, &err)
            }
        }
    }

    /// The `resources/read` dispatcher: rate limit (T2), then the backend
    /// read with the `contents` block shape.
    fn resources_read(
        &self,
        method: &str,
        id: Option<&serde_json::Value>,
        params: Option<&serde_json::Value>,
        session: &mut ClientSession,
    ) -> String {
        if let Some(reply) = self.lifecycle_guard(method, id, session) {
            return reply;
        }
        let uri = params
            .and_then(|params| params.get("uri"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if let Some(reply) = self.rate_guard(method, &uri, id, session) {
            return reply;
        }
        match self.backend.read_resource(&uri) {
            Ok(text) => {
                self.audit(method, session, None, "allowed", &format!("read {uri}"));
                Self::result_reply(
                    id,
                    &serde_json::json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text,
                        }],
                    }),
                )
            }
            Err(err) => {
                self.audit(method, session, None, "denied", &err.message);
                Self::tool_error_reply(id, &err)
            }
        }
    }

    /// The MCP lifecycle guard: calls before `initialize` (or from a
    /// rejected client) are refused with tool-shaped errors. `Some(reply)`
    /// refuses the call; `None` lets it proceed.
    fn lifecycle_guard(
        &self,
        method: &str,
        id: Option<&serde_json::Value>,
        session: &ClientSession,
    ) -> Option<String> {
        if session.rejected {
            self.audit(method, session, None, "denied", "client rejected");
            return Some(Self::error_reply(
                id,
                CLIENT_NOT_ALLOWED,
                "this client was rejected at the handshake",
            ));
        }
        if !session.initialized {
            self.audit(method, session, None, "denied", "call before initialize");
            return Some(Self::tool_error_reply(
                id,
                &McpToolError::new(
                    "permission_denied",
                    "initialize must complete before any call (the MCP lifecycle)",
                ),
            ));
        }
        None
    }

    /// The per-client rate budget guard (T2). `Some(reply)` refuses the
    /// call; `None` lets it proceed.
    fn rate_guard(
        &self,
        method: &str,
        subject: &str,
        id: Option<&serde_json::Value>,
        session: &mut ClientSession,
    ) -> Option<String> {
        let now_ms = now_ms();
        let admitted = self.rate_limiter.lock().map_or(true, |mut limiter| {
            limiter.admit(
                &session.client_name,
                self.config.rate_limit_per_minute,
                now_ms,
            )
        });
        if admitted {
            return None;
        }
        self.audit(
            method,
            session,
            Some(subject),
            "denied",
            "rate limit exceeded",
        );
        Some(Self::error_reply(
            id,
            RATE_LIMITED,
            "rate limit exceeded; retry after the window resets",
        ))
    }

    /// Appends one audit record (A2). An audit write failure never fails
    /// the request — it is logged so the operator can fix the path.
    fn audit(
        &self,
        method: &str,
        session: &ClientSession,
        tool: Option<&str>,
        decision: &str,
        detail: &str,
    ) {
        let record = AuditRecord {
            ts_ms: now_ms(),
            client: &session.client_name,
            method,
            tool,
            decision,
            detail: detail.to_string(),
        };
        let line = match serde_json::to_string(&record) {
            Ok(line) => line,
            Err(err) => {
                warn!(error = %err, "serializing the M196 audit record failed");
                return;
            }
        };
        if let Some(path) = &self.config.audit_path {
            let append = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path);
            match append {
                Ok(mut file) => {
                    if let Err(err) = writeln!(file, "{line}") {
                        warn!(error = %err, path = %path.display(), "writing the M196 audit record failed");
                    }
                }
                Err(err) => {
                    warn!(error = %err, path = %path.display(), "opening the M196 audit log failed");
                }
            }
        }
        info_audit(session, method, tool, decision);
    }

    /// Builds a JSON-RPC success reply.
    fn result_reply(id: Option<&serde_json::Value>, result: &serde_json::Value) -> String {
        compact_json(&serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// Builds a JSON-RPC error reply.
    fn error_reply(
        id: Option<&serde_json::Value>,
        code: i64,
        message: impl Into<String>,
    ) -> String {
        compact_json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message.into() },
        }))
    }

    /// Builds a `tools/call` text-content reply.
    fn tool_text_reply(id: Option<&serde_json::Value>, text: &str, is_error: bool) -> String {
        compact_json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": is_error,
            },
        }))
    }

    /// Builds a `tools/call` error reply (the MCP tool-error shape).
    fn tool_error_reply(id: Option<&serde_json::Value>, err: &McpToolError) -> String {
        Self::tool_text_reply(id, &format!("{} ({})", err.message, err.code), true)
    }

    /// Serves newline-delimited JSON-RPC over any reader/writer pair —
    /// the stdio transport (T1) and the tests' in-memory duplex.
    ///
    /// # Errors
    ///
    /// [`std::io::Error`] when a line cannot be read or a reply cannot be
    /// written (the caller decides whether to restart).
    pub fn serve<R: BufRead, W: Write>(&self, mut reader: R, mut writer: W) -> std::io::Result<()> {
        let mut session = ClientSession::new();
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                return Ok(());
            }
            if let Some(reply) = self.handle_message(line.trim_end(), &mut session) {
                writeln!(writer, "{reply}")?;
                writer.flush()?;
            }
        }
    }
}

/// The tool catalogue as the `tools/list` reply (name, description and
/// input schema per tool).
fn tool_reply() -> Vec<serde_json::Value> {
    tool_catalogue()
        .iter()
        .map(|def| {
            serde_json::json!({
                "name": def.name,
                "description": def.description,
                "inputSchema": def.schema,
            })
        })
        .collect()
}

/// Serializes `value` compactly (one line, the stdio framing).
fn compact_json(value: &serde_json::Value) -> String {
    serde_json::to_string(&value).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialization failed"}}"#
            .to_string()
    })
}

/// The wall clock in epoch ms (the audit timestamps).
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis())
        .try_into()
        .unwrap_or(0)
}

/// The tracing half of the audit trail (A2: "visible in the UI" — the
/// cockpit's log view shows these records like every daemon log line).
fn info_audit(session: &ClientSession, method: &str, tool: Option<&str>, decision: &str) {
    let client = if session.client_name.is_empty() {
        "unidentified"
    } else {
        &session.client_name
    };
    if let Some(tool) = tool {
        tracing::info!(client, method, tool, decision, "mcp call audited");
    } else {
        tracing::info!(client, method, decision, "mcp call audited");
    }
}

/// A minimal HTTP/1.1 request parsed off one UDS connection: method,
/// path and the content-length body (the bridge's entire surface).
struct HttpRequest {
    method: String,
    path: String,
    body: String,
}

/// Reads one HTTP request from `stream` (bounded: fixed header area,
/// content-length body; keep-alive is not negotiated — one request per
/// connection, the streamable-HTTP client's default reconnect behaviour).
///
/// # Errors
///
/// [`std::io::Error`] on socket failures; an unparseable request becomes
/// [`None`].
fn read_http_request(
    stream: &mut std::os::unix::net::UnixStream,
) -> std::io::Result<Option<HttpRequest>> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    // The header/body split: find the CRLFCRLF terminator.
    let header_end = loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_subsequence(&buffer, b"\r\n\r\n") {
            break position;
        }
        if buffer.len() > 64 * 1024 {
            return Ok(None);
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut content_length = 0_usize;
    for line in lines {
        let mut header = line.splitn(2, ':');
        let name = header
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let value = header.next().unwrap_or_default().trim().to_string();
        if name == "content-length" {
            content_length = value.parse().unwrap_or(0);
        }
    }
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    let body = String::from_utf8_lossy(&body[..content_length.min(body.len())]).into_owned();
    Ok(Some(HttpRequest { method, path, body }))
}

/// Finds `needle` in `haystack` (the header terminator scan).
fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Writes one HTTP response and closes (one request per connection).
fn write_http_response(
    stream: &mut std::os::unix::net::UnixStream,
    status: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

/// Serves the local HTTP-over-UDS bridge (T1): MCP streamable-HTTP
/// clients on the same machine POST JSON-RPC messages to `/mcp` and get
/// the identical [`McpServer::handle_message`] result as plain JSON —
/// one request per connection, never a chunked stream, no egress (the
/// socket is the operator's own run directory).
///
/// # Errors
///
/// [`std::io::Error`] when the accept loop or one connection fails; the
/// loop keeps serving until the listener itself errors.
pub fn serve_http_over_uds<B: McpBackend>(
    listener: &std::os::unix::net::UnixListener,
    server: &McpServer<B>,
) -> std::io::Result<()> {
    for stream in listener.incoming() {
        let mut stream = stream?;
        let request = read_http_request(&mut stream)?;
        let Some(request) = request else {
            write_http_response(
                &mut stream,
                "400 Bad Request",
                "{\"error\":\"unparseable request\"}",
            )?;
            continue;
        };
        if request.method != "POST" || request.path != "/mcp" {
            write_http_response(
                &mut stream,
                "405 Method Not Allowed",
                "{\"error\":\"POST /mcp is the only bridge endpoint\"}",
            )?;
            continue;
        }
        // One HTTP request, one client identity: the bridge clients
        // announce themselves in the initialize body like stdio clients.
        let mut session = ClientSession::new();
        if let Some(reply) = server.handle_message(&request.body, &mut session) {
            write_http_response(&mut stream, "200 OK", &reply)?;
        } else {
            write_http_response(
                &mut stream,
                "202 Accepted",
                "{\"jsonrpc\":\"2.0\",\"result\":{},\"note\":\"notification accepted\"}",
            )?;
        }
    }
    Ok(())
}

/// The daemon-backed backend (T1): registry tools over the protocol v2
/// socket, the context-pack tool through the M145 builder, the artifact
/// tool through the M131 store.
pub struct DaemonMcpBackend {
    socket: PathBuf,
}

impl DaemonMcpBackend {
    /// A backend pointed at the daemon socket (connected per call — the
    /// `braid` CLI's own query pattern, so a restarted daemon is picked
    /// up without a server restart).
    #[must_use]
    pub fn connect(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    /// Reads the dashboard (the shared read path of every registry tool).
    fn dashboard(&self) -> Result<DashboardPayload, McpToolError> {
        let mut client = crate::query::DaemonClient::connect(&self.socket).map_err(|err| {
            McpToolError::new("unavailable", format!("daemon unreachable: {err}"))
        })?;
        client
            .dashboard()
            .map_err(|err| McpToolError::new("unavailable", format!("dashboard.get failed: {err}")))
    }
}

/// The M38 machine state's stable wire string.
fn status_wire(status: braid_model::domain::AgentStatus) -> &'static str {
    match status {
        braid_model::domain::AgentStatus::Idle => "idle",
        braid_model::domain::AgentStatus::Working => "working",
        braid_model::domain::AgentStatus::NeedsAttention => "needs_attention",
        braid_model::domain::AgentStatus::Completed => "completed",
    }
}

impl McpBackend for DaemonMcpBackend {
    fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, McpToolError> {
        let dashboard = self.dashboard()?;
        Ok(dashboard
            .projects
            .iter()
            .map(|project| WorkspaceSummary {
                repo_name: project.repo_name.clone(),
                repo_path: project.repo_path.clone(),
                git_branch: project.git_branch.clone(),
                dirty_files: project.dirty_files,
                sessions: project.tabs.len(),
            })
            .collect())
    }

    fn get_session_status(&self, session_ref: &str) -> Result<SessionStatusSummary, McpToolError> {
        let dashboard = self.dashboard()?;
        for project in &dashboard.projects {
            for tab in &project.tabs {
                let tab_ref = format!("{}:{}:{}", tab.browser, tab.window_id, tab.tab_id);
                let matches = tab_ref == session_ref
                    || project.repo_name == session_ref
                    || tab.tab_id.to_string() == session_ref;
                if matches {
                    return Ok(SessionStatusSummary {
                        repo_name: project.repo_name.clone(),
                        tab_ref,
                        title: tab.title.clone(),
                        url: tab.url.clone(),
                        status: status_wire(tab.status).to_string(),
                        updated_at_ms: tab.updated_at_ms,
                        is_focused: tab.is_focused,
                    });
                }
            }
        }
        Err(McpToolError::new(
            "not_found",
            format!("no tracked session matches {session_ref:?}"),
        ))
    }

    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError> {
        let dashboard = self.dashboard()?;
        let project = dashboard
            .projects
            .iter()
            .find(|project| project.repo_name == repo_name)
            .ok_or_else(|| {
                McpToolError::new(
                    "not_found",
                    format!("no tracked repository named {repo_name:?}"),
                )
            })?;
        let request = PackRequest::new(project.repo_path.clone(), project.repo_name.clone());
        let builder = DefaultPackBuilder::new(PackLimits::default());
        let output = builder
            .build(&request)
            .map_err(|err| McpToolError::new("internal", format!("pack build failed: {err}")))?;
        String::from_utf8(output.bytes)
            .map_err(|err| McpToolError::new("internal", format!("pack text is not UTF-8: {err}")))
    }

    fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactSummary>, McpToolError> {
        if limit == 0 {
            return Err(McpToolError::new(
                "invalid_params",
                "the limit must be positive",
            ));
        }
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path())
            .map_err(|err| McpToolError::new("unavailable", format!("store open failed: {err}")))?;
        let service = braid_store::artifacts::ArtifactService::new(
            &braid_store::artifacts::ArtifactService::default_root(),
            std::sync::Arc::new(std::sync::Mutex::new(Box::new(db))),
            None,
            std::sync::Arc::new(braid_store::artifacts::DesktopOpener),
        )
        .map_err(|err| McpToolError::new("unavailable", format!("artifact service: {err}")))?;
        let artifacts = service
            .list(limit)
            .map_err(|err| McpToolError::new("internal", format!("artifact list failed: {err}")))?;
        Ok(artifacts
            .iter()
            .map(|artifact| ArtifactSummary {
                id: artifact.id.clone(),
                kind: artifact.kind.as_str().to_string(),
                source: artifact.source.platform.clone(),
                size_bytes: artifact.size,
                created_at_ms: artifact.created_at_ms,
            })
            .collect())
    }

    fn focus_workspace(&self, repo_name: &str) -> Result<(), McpToolError> {
        let mut client = crate::query::DaemonClient::connect(&self.socket).map_err(|err| {
            McpToolError::new("unavailable", format!("daemon unreachable: {err}"))
        })?;
        client
            .repo_open(repo_name, true)
            .map_err(|err| McpToolError::new("internal", format!("focus failed: {err}")))
    }

    fn read_resource(&self, uri: &str) -> Result<String, McpToolError> {
        match uri {
            "braid://workspaces" => {
                let workspaces = self.list_workspaces()?;
                serde_json::to_string_pretty(&workspaces)
                    .map_err(|err| McpToolError::new("internal", err.to_string()))
            }
            "braid://sessions" => {
                let dashboard = self.dashboard()?;
                let sessions: Vec<SessionStatusSummary> = dashboard
                    .projects
                    .iter()
                    .flat_map(|project| {
                        project.tabs.iter().map(move |tab| SessionStatusSummary {
                            repo_name: project.repo_name.clone(),
                            tab_ref: format!("{}:{}:{}", tab.browser, tab.window_id, tab.tab_id),
                            title: tab.title.clone(),
                            url: tab.url.clone(),
                            status: status_wire(tab.status).to_string(),
                            updated_at_ms: tab.updated_at_ms,
                            is_focused: tab.is_focused,
                        })
                    })
                    .collect();
                serde_json::to_string_pretty(&sessions)
                    .map_err(|err| McpToolError::new("internal", err.to_string()))
            }
            _ => Err(McpToolError::new(
                "not_found",
                format!("unknown resource: {uri}"),
            )),
        }
    }
}

/// The `braid mcp` argument surface (M196 T1): serve the MCP session on
/// stdio by default, or on the local HTTP-over-UDS bridge with
/// `--uds-http`.
#[derive(Debug, clap::Parser)]
#[command(
    name = "braid mcp",
    about = "Serve the local cockpit as an MCP server (M196)"
)]
pub struct McpArgs {
    /// Override the daemon socket path (defaults to the configured socket).
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub socket: Option<PathBuf>,
    /// Serve the local HTTP-over-UDS bridge on this socket path instead
    /// of stdio (MCP streamable-HTTP clients POST to `/mcp`).
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub uds_http: Option<PathBuf>,
    /// Enable the write-capable tool (`focus_workspace`) — the explicit
    /// user enablement A1 requires; without it the server is read-only.
    #[arg(long)]
    pub allow_write: bool,
    /// Restrict the server to these clients (repeatable; the MCP
    /// `initialize` `clientInfo.name` must match one entry).
    #[arg(long = "allow-client", value_name = "NAME")]
    pub allowed_clients: Vec<String>,
    /// Per-client tool/resource calls per minute (T2; default unbounded).
    #[arg(long, value_name = "N")]
    pub rate_limit: Option<u32>,
    /// The JSONL audit log path (A2; default under the run directory).
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub audit: Option<PathBuf>,
}

/// Runs the `braid mcp` invocation: builds the daemon-backed backend and
/// the operator policy from `args`, then serves the transport.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any transport failure.
pub fn run_mcp_command(args: &[String]) -> anyhow::Result<()> {
    let parsed: Vec<String> = std::iter::once("mcp".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = McpArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    let socket = args
        .socket
        .clone()
        .map_or_else(crate::query::configured_socket_path, Ok)?;
    let audit_path = args.audit.clone().map_or_else(
        || {
            Some(
                braid_model::default_run_dir()
                    .join("logs")
                    .join("mcp-audit.jsonl"),
            )
        },
        Some,
    );
    let config = McpServerConfig {
        allow_write: args.allow_write,
        allowed_clients: args.allowed_clients.clone(),
        rate_limit_per_minute: args.rate_limit,
        audit_path,
    };
    let server = McpServer::new(DaemonMcpBackend::connect(socket), config);
    if let Some(path) = &args.uds_http {
        // best-effort cleanup: a stale socket path is not an error (M29 rationale)
        let _ = std::fs::remove_file(path);
        let listener = std::os::unix::net::UnixListener::bind(path)
            .map_err(|err| anyhow::anyhow!("binding the UDS bridge {}: {err}", path.display()))?;
        tracing::info!(
            path = %path.display(),
            "braid mcp: the HTTP-over-UDS bridge is listening (POST /mcp)"
        );
        serve_http_over_uds(&listener, &server)
            .map_err(|err| anyhow::anyhow!("the UDS bridge failed: {err}"))?;
    } else {
        tracing::info!("braid mcp: serving the MCP stdio transport (Ctrl-D to stop)");
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        server
            .serve(stdin.lock(), stdout.lock())
            .map_err(|err| anyhow::anyhow!("the stdio transport failed: {err}"))?;
    }
    Ok(())
}
