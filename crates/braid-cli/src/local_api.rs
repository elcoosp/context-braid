//! The M198 local API (`docs/milestones/M198.md`): a stable, documented
//! local REST surface for integrators, served over the private
//! HTTP-over-UDS transport with the M9 auth and scopes, and an OpenAPI
//! document plus generated TypeScript/Python SDKs emitted from the same
//! route table.
//!
//! > **T1.** "Define the public API subset (stable methods/events),
//! > publish OpenAPI/AsyncAPI generated from the schema; HTTP-over-UDS
//! > transport with the same auth and scopes."
//! > **T2.** "Generate and publish SDKs (npm, PyPI, SwiftPM) with
//! > examples; semantic versioning and deprecation policy."
//! > **T3.** "Contract tests ensuring SDKs match the daemon."
//!
//! ## One table, three artifacts
//!
//! [`route_table()`] is the single source of truth: the dispatcher, the
//! OpenAPI document ([`openapi_document()`]) and the SDK emitters
//! ([`typescript_sdk()`], [`python_sdk()`]) all render from it, so the
//! docs, the SDKs and the running server cannot drift apart. The A2
//! drift gate pins the rendered document against the committed
//! `schema/local-api.v1.json` snapshot (`xtask api-diff --check`, plus a
//! Rust contract test that fails on any drift).
//!
//! ## Transport and auth (T1, M9)
//!
//! The server binds a Unix domain socket in the operator's own run
//! directory — no TCP, no egress (INV-08). When
//! [`LocalApiConfig::token`] is set every request (except the open
//! `GET /v1/health`) must carry `Authorization: Bearer <token>`;
//! otherwise the run directory's ownership is the only gate. Scopes are
//! granted per server process (`--scope`): every GET needs `read`
//! (default) and the one write route needs `focus` — a request outside
//! its scope is refused with `403` before the backend is touched.
//!
//! ## Backend seam
//!
//! [`LocalApiServer`] is generic over the M196 [`McpBackend`]: the REST
//! routes are the protocol-independent spelling of the same five
//! capabilities (`list_workspaces`, `get_session_status`,
//! `build_context_pack`, `list_artifacts`, `focus_workspace`), so the
//! MCP surface and the REST surface share one tested backend and tests
//! inject the same deterministic fake.

use crate::cli_events::{DEFAULT_MAX_EVENT_STREAMS, EventFeed, EventStreamOptions};
use crate::mcp_server::{McpBackend, McpToolError};
use clap::Parser as _;
use serde_json::json;
use std::io::{Read as _, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The scope every read route requires (the M9 scoped-capability
/// grammar; granted by default).
pub const SCOPE_READ: &str = "read";
/// The scope the one write route requires (never granted by default).
pub const SCOPE_FOCUS: &str = "focus";
/// The scope the event stream route requires (M199 T2: "scopes limit
/// which events a client may read" — granted only by explicit
/// `--scope events`, never by the safe default).
pub const SCOPE_EVENTS: &str = "events";

/// The operator policy (T1): the bearer token and the granted scopes.
/// The zero value is the safe default — no token (the run directory is
/// the gate), read-only.
#[derive(Debug, Clone, Default)]
pub struct LocalApiConfig {
    /// When set, every non-health request must carry
    /// `Authorization: Bearer <token>` (M9 peer credentials).
    pub token: Option<String>,
    /// The scopes this server instance grants (`read` by default; add
    /// `focus` to enable the write route).
    pub scopes: Vec<String>,
}

impl LocalApiConfig {
    /// Whether `scope` is granted to every authenticated caller.
    #[must_use]
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|granted| granted == scope)
    }
}

/// One route of the public API subset (the contract all three artifacts
/// render from).
pub struct RouteDef {
    /// The HTTP method.
    pub method: &'static str,
    /// The path (with `{param}` placeholders).
    pub path: &'static str,
    /// The human summary (lands in the API doc and the SDK docblocks).
    pub summary: &'static str,
    /// The scope the route requires (`None` = open, e.g. health).
    pub scope: Option<&'static str>,
    /// Whether the route carries a JSON request body.
    pub body: bool,
}

/// The stable public API subset (T1: "stable methods/events") — every
/// artifact renders from this table.
#[must_use]
pub fn route_table() -> Vec<RouteDef> {
    vec![
        RouteDef {
            method: "GET",
            path: "/v1/health",
            summary: "Liveness and server version (open, no auth).",
            scope: None,
            body: false,
        },
        RouteDef {
            method: "GET",
            path: "/v1/workspaces",
            summary: "List the tracked git repositories with branch and session counts.",
            scope: Some(SCOPE_READ),
            body: false,
        },
        RouteDef {
            method: "GET",
            path: "/v1/sessions",
            summary: "List every tracked agent session with its machine state.",
            scope: Some(SCOPE_READ),
            body: false,
        },
        RouteDef {
            method: "GET",
            path: "/v1/sessions/{session}",
            summary: "Read one agent session's status by repository name or browser:window:tab reference.",
            scope: Some(SCOPE_READ),
            body: false,
        },
        RouteDef {
            method: "POST",
            path: "/v1/packs",
            summary: "Build a budgeted, secret-scrubbed context pack for one repository.",
            scope: Some(SCOPE_READ),
            body: true,
        },
        RouteDef {
            method: "GET",
            path: "/v1/artifacts",
            summary: "List the stored artifacts newest first (limit query parameter, default 20).",
            scope: Some(SCOPE_READ),
            body: false,
        },
        RouteDef {
            method: "GET",
            path: "/v1/events",
            summary: "Stream the durable event log as NDJSON (or SSE with Accept: \
                      text/event-stream); cursor= resumes after a seq, follow=1 tails \
                      appends, filter= narrows kinds (M199).",
            scope: Some(SCOPE_EVENTS),
            body: false,
        },
        RouteDef {
            method: "POST",
            path: "/v1/focus",
            summary: "Focus the agent tab of one repository (write route; requires the focus scope).",
            scope: Some(SCOPE_FOCUS),
            body: true,
        },
    ]
}

/// One HTTP response (the dispatcher's return type; `to_http` renders it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The reason phrase.
    pub reason: &'static str,
    /// The JSON body.
    pub body: String,
}

impl HttpResponse {
    /// A JSON success response.
    #[must_use]
    pub fn json(status: u16, reason: &'static str, body: &serde_json::Value) -> Self {
        Self {
            status,
            reason,
            body: serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string()),
        }
    }

    /// Renders one HTTP/1.1 response (headers + body, connection close).
    #[must_use]
    pub fn to_http(&self) -> String {
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.reason,
            self.body.len(),
            self.body
        )
    }
}

/// A parsed request's auth state: the bearer token and the granted
/// scopes after the config check.
#[derive(Debug, Clone, Default)]
pub struct AuthState {
    /// The bearer token the client presented (`None` = absent).
    pub token: Option<String>,
}

/// The M199 stream plan: the parsed [`EventStreamOptions`] plus the
/// response head's content type — everything `serve_until` needs to
/// hand the connection to its stream thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventStreamPlan {
    /// The response head's `Content-Type` (the negotiated wire format).
    pub content_type: &'static str,
    /// The parsed stream options (cursor, follow, filters, format,
    /// poll interval).
    pub options: EventStreamOptions,
}

/// The local API server (M198): the REST layer over any [`McpBackend`],
/// with the optional M199 event stream attached.
pub struct LocalApiServer<B: McpBackend> {
    backend: B,
    config: LocalApiConfig,
    /// The M199 event feed (`None` = `/v1/events` answers `503`).
    events: Option<Arc<dyn EventFeed>>,
    /// The live event-stream count (INV-13: the stream cap is enforced
    /// against this, never against an unbounded thread pool).
    active_event_streams: Arc<AtomicUsize>,
    /// The concurrent-stream cap for `/v1/events`.
    max_event_streams: usize,
}

impl<B: McpBackend> LocalApiServer<B> {
    /// Builds a server over `backend` under `config`.
    #[must_use]
    pub fn new(backend: B, config: LocalApiConfig) -> Self {
        Self {
            backend,
            config,
            events: None,
            active_event_streams: Arc::new(AtomicUsize::new(0)),
            max_event_streams: DEFAULT_MAX_EVENT_STREAMS,
        }
    }

    /// Attaches the M199 event feed (the `/v1/events` stream source).
    #[must_use]
    pub fn with_events(mut self, feed: Arc<dyn EventFeed>) -> Self {
        self.events = Some(feed);
        self
    }

    /// Caps the concurrent `/v1/events` streams (INV-13; default
    /// [`DEFAULT_MAX_EVENT_STREAMS`]).
    #[must_use]
    pub fn with_event_stream_cap(mut self, cap: usize) -> Self {
        self.max_event_streams = cap.max(1);
        self
    }

    /// Whether the request carries the configured bearer token (M9:
    /// `None` configured = the run directory is the only gate).
    fn token_ok(&self, headers: &[(String, String)]) -> bool {
        headers.iter().any(|(name, value)| {
            name == "authorization"
                && value
                    .strip_prefix("Bearer ")
                    .is_some_and(|bearer| Some(bearer.to_string()) == self.config.token)
        })
    }

    /// Handles one request (pure and testable — both the UDS accept loop
    /// and the tests drive it). `method`/`path`/`query` are the request
    /// line's parts, `headers` the lower-cased header pairs, `body` the
    /// raw body.
    pub fn handle_request(
        &self,
        method: &str,
        path: &str,
        query: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> HttpResponse {
        // Auth first (M9): the health route stays open for liveness
        // probes; everything else demands the bearer token when one is
        // configured.
        let open = method == "GET" && path == "/v1/health";
        let token_present = self.token_ok(headers);
        if !open && self.config.token.is_some() && !token_present {
            return HttpResponse::json(
                401,
                "Unauthorized",
                &json!({ "error": "missing or invalid bearer token" }),
            );
        }

        // Scope gate (M9 scoped capabilities): every route declares its
        // scope; a request outside the granted scopes is refused before
        // the backend is touched.
        let table = route_table();
        let Some(route) = table
            .iter()
            .find(|route| route.path == path)
            .or_else(|| table.iter().find(|route| path_matches(route.path, path)))
        else {
            return HttpResponse::json(
                404,
                "Not Found",
                &json!({ "error": format!("no route for {path}") }),
            );
        };
        if route.method != method {
            return HttpResponse::json(
                405,
                "Method Not Allowed",
                &json!({ "error": format!("{} expects {}", path, route.method) }),
            );
        }
        if let Some(scope) = route.scope {
            let required = if scope == SCOPE_READ && !self.config.has_scope(SCOPE_READ) {
                // An operator who granted no scopes at all still gets the
                // safe read surface (the documented default).
                self.config.scopes.is_empty()
            } else {
                self.config.has_scope(scope)
            };
            if !required {
                return HttpResponse::json(
                    403,
                    "Forbidden",
                    &json!({ "error": format!("this server was not started with the {scope:?} scope") }),
                );
            }
        }

        match (route.method, route.path) {
            ("GET", "/v1/health") => HttpResponse::json(
                200,
                "OK",
                &json!({ "status": "ok", "name": "context-braid", "version": env!("CARGO_PKG_VERSION") }),
            ),
            ("GET", "/v1/workspaces") => match self.backend.list_workspaces() {
                Ok(workspaces) => {
                    HttpResponse::json(200, "OK", &json!({ "workspaces": workspaces }))
                }
                Err(err) => Self::backend_error(&err),
            },
            ("GET", "/v1/sessions") => match self.backend.read_resource("braid://sessions") {
                Ok(payload) => match serde_json::from_str::<serde_json::Value>(&payload) {
                    Ok(sessions) => HttpResponse::json(200, "OK", &json!({ "sessions": sessions })),
                    Err(err) => HttpResponse::json(
                        500,
                        "Internal Server Error",
                        &json!({ "error": format!("session payload is not JSON: {err}") }),
                    ),
                },
                Err(err) => Self::backend_error(&err),
            },
            ("GET", "/v1/sessions/{session}") => {
                let session = path_param(path, "/v1/sessions/");
                match self.backend.get_session_status(&session) {
                    Ok(status) => HttpResponse::json(200, "OK", &json!(status)),
                    Err(err) if err.code == "not_found" => {
                        HttpResponse::json(404, "Not Found", &json!({ "error": err.message }))
                    }
                    Err(err) => Self::backend_error(&err),
                }
            }
            ("POST", "/v1/packs") => match Self::body_field(body, "repo") {
                Some(repo) => match self.backend.build_context_pack(&repo) {
                    Ok(pack) => {
                        HttpResponse::json(200, "OK", &json!({ "repo": repo, "pack": pack }))
                    }
                    Err(err) => Self::backend_error(&err),
                },
                None => HttpResponse::json(
                    400,
                    "Bad Request",
                    &json!({ "error": "the JSON body must carry a \"repo\" field" }),
                ),
            },
            ("GET", "/v1/artifacts") => {
                let limit = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("limit="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(20);
                match self.backend.list_artifacts(limit.max(1)) {
                    Ok(artifacts) => {
                        HttpResponse::json(200, "OK", &json!({ "artifacts": artifacts }))
                    }
                    Err(err) => Self::backend_error(&err),
                }
            }
            ("POST", "/v1/focus") => match Self::body_field(body, "repo") {
                Some(repo) => match self.backend.focus_workspace(&repo) {
                    Ok(()) => HttpResponse::json(200, "OK", &json!({ "focused": repo })),
                    Err(err) => Self::backend_error(&err),
                },
                None => HttpResponse::json(
                    400,
                    "Bad Request",
                    &json!({ "error": "the JSON body must carry a \"repo\" field" }),
                ),
            },
            // The dispatcher is a one-shot JSON surface: the M199 event
            // stream streams over the serve loop. The auth/scope gates
            // above already ran, so reaching this arm means the caller
            // is in scope but bypassed `serve`/`serve_until`.
            ("GET", "/v1/events") => HttpResponse::json(
                503,
                "Service Unavailable",
                &json!({ "error": "/v1/events streams over the serve loop — dispatch it \
                         through LocalApiServer::serve (an events feed may be unconfigured)" }),
            ),
            _ => HttpResponse::json(
                404,
                "Not Found",
                &json!({ "error": format!("no route for {method} {path}") }),
            ),
        }
    }

    /// Maps a backend failure to a `502`-shaped JSON response (the
    /// daemon, not the caller, failed).
    fn backend_error(err: &McpToolError) -> HttpResponse {
        HttpResponse::json(
            502,
            "Bad Gateway",
            &json!({ "error": err.message, "code": err.code }),
        )
    }

    /// The pure M199 stream planner: runs the same M9 gates as the REST
    /// dispatcher (bearer token, then method, then the `events` scope —
    /// T2) and parses the query into [`EventStreamOptions`]. `Ok` means
    /// "stream it"; the `Err` response is the refusal the client sees.
    ///
    /// # Errors
    ///
    /// Returns the JSON refusal (`401`/`403`/`405`/`400`) as the error
    /// side.
    pub fn plan_events_request(
        &self,
        method: &str,
        query: &str,
        headers: &[(String, String)],
    ) -> Result<EventStreamPlan, HttpResponse> {
        if self.config.token.is_some() && !self.token_ok(headers) {
            return Err(HttpResponse::json(
                401,
                "Unauthorized",
                &json!({ "error": "missing or invalid bearer token" }),
            ));
        }
        if method != "GET" {
            return Err(HttpResponse::json(
                405,
                "Method Not Allowed",
                &json!({ "error": format!("{method} expects GET") }),
            ));
        }
        if !self.config.has_scope(SCOPE_EVENTS) {
            return Err(HttpResponse::json(
                403,
                "Forbidden",
                &json!({ "error": "this server was not started with the \"events\" scope" }),
            ));
        }

        let mut options = EventStreamOptions::default();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            match name {
                "cursor" => {
                    options.cursor = value.parse::<i64>().map_err(|_| {
                        HttpResponse::json(
                            400,
                            "Bad Request",
                            &json!({ "error": "cursor must be an integer seq (-1 = from the \
                                     oldest retained event)" }),
                        )
                    })?;
                }
                "follow" => options.follow = value == "1" || value == "true",
                "filter" => {
                    options.filters = value
                        .split(',')
                        .filter(|token| !token.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                "poll-ms" => {
                    options.poll_ms = value.parse::<u64>().map_err(|_| {
                        HttpResponse::json(
                            400,
                            "Bad Request",
                            &json!({ "error": "poll-ms must be an integer of milliseconds" }),
                        )
                    })?;
                }
                "format" => match value {
                    "ndjson" => {}
                    "sse" => options.format = crate::cli_events::EventStreamFormat::Sse,
                    _ => {
                        return Err(HttpResponse::json(
                            400,
                            "Bad Request",
                            &json!({ "error": "format must be ndjson or sse" }),
                        ));
                    }
                },
                // Unknown query keys are ignored (forward compatibility).
                _ => {}
            }
        }
        // SSE negotiation (T1): the Accept header wins over the default,
        // `?format=` stays the explicit spelling for scripts.
        if headers
            .iter()
            .any(|(name, value)| name == "accept" && value.contains("text/event-stream"))
        {
            options.format = crate::cli_events::EventStreamFormat::Sse;
        }
        // EventSource resume (A1): the browser sends the last seen `id:`
        // back as `Last-Event-ID` — honour it when no explicit cursor.
        if options.cursor < 0
            && let Some(marker) = headers
                .iter()
                .find_map(|(name, value)| (name == "last-event-id").then_some(value.as_str()))
        {
            options.cursor = marker.parse::<i64>().map_err(|_| {
                HttpResponse::json(
                    400,
                    "Bad Request",
                    &json!({ "error": "Last-Event-ID must be an integer seq" }),
                )
            })?;
        }
        Ok(EventStreamPlan {
            content_type: options.format.content_type(),
            options,
        })
    }

    /// Serves the API over one UDS listener (T1): the accept loop parses
    /// one HTTP request per connection, dispatches through
    /// [`Self::handle_request`] and writes the response; `GET /v1/events`
    /// streams on its own connection thread with the bounded stream cap
    /// (M199 A2: a slow client blocks only itself).
    ///
    /// # Errors
    ///
    /// [`std::io::Error`] when the accept loop fails; per-connection
    /// failures answer `400` and keep serving.
    pub fn serve(&self, listener: &std::os::unix::net::UnixListener) -> std::io::Result<()> {
        let stop = std::sync::atomic::AtomicBool::new(false);
        self.serve_until(listener, &stop)
    }

    /// [`Self::serve`] with a stop flag: the accept loop exits cleanly
    /// between connections once `stop` flips (the test seam; production
    /// runs [`Self::serve`]).
    ///
    /// # Errors
    ///
    /// [`std::io::Error`] when the accept loop fails; per-connection
    /// failures answer `400` and keep serving.
    pub fn serve_until(
        &self,
        listener: &std::os::unix::net::UnixListener,
        stop: &std::sync::atomic::AtomicBool,
    ) -> std::io::Result<()> {
        for stream in listener.incoming() {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let mut stream = stream?;
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            let request = match read_request(&mut stream) {
                Ok(Some(request)) => request,
                Ok(None) => {
                    stream.write_all(
                        HttpResponse::json(
                            400,
                            "Bad Request",
                            &json!({ "error": "unparseable request" }),
                        )
                        .to_http()
                        .as_bytes(),
                    )?;
                    continue;
                }
                Err(err) => return Err(err),
            };

            // M199: the event stream is long-lived — plan it inline
            // (pure gates), then hand the connection to its own thread so
            // a slow or stalled client blocks only itself (A2), under the
            // bounded stream cap (INV-13).
            if request.method == "GET" && request.path == "/v1/events" {
                let plan = match self.plan_events_request(
                    &request.method,
                    &request.query,
                    &request.headers,
                ) {
                    Ok(plan) => plan,
                    Err(refusal) => {
                        stream.write_all(refusal.to_http().as_bytes())?;
                        stream.flush()?;
                        continue;
                    }
                };
                let Some(feed) = &self.events else {
                    stream.write_all(
                        HttpResponse::json(
                            503,
                            "Service Unavailable",
                            &json!({ "error": "the events feed is not configured" }),
                        )
                        .to_http()
                        .as_bytes(),
                    )?;
                    stream.flush()?;
                    continue;
                };
                if self.active_event_streams.fetch_add(1, Ordering::SeqCst)
                    >= self.max_event_streams
                {
                    self.active_event_streams.fetch_sub(1, Ordering::SeqCst);
                    stream.write_all(
                        HttpResponse::json(
                            503,
                            "Service Unavailable",
                            &json!({ "error": format!(
                                "too many concurrent event streams (cap {})",
                                self.max_event_streams
                            ) }),
                        )
                        .to_http()
                        .as_bytes(),
                    )?;
                    stream.flush()?;
                    continue;
                }
                let feed = Arc::clone(feed);
                let active = Arc::clone(&self.active_event_streams);
                // The thread owns the connection, the feed handle and the
                // plan; its write failures (a vanished consumer) end the
                // stream and free the slot — the accept loop never waits
                // on it.
                std::thread::spawn(move || {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        plan.content_type
                    );
                    let never_stop = std::sync::atomic::AtomicBool::new(false);
                    let outcome = (|| {
                        stream.write_all(head.as_bytes())?;
                        stream.flush()?;
                        crate::cli_events::stream_events(
                            feed.as_ref(),
                            &plan.options,
                            &mut stream,
                            &never_stop,
                        )
                        .map(|_| ())
                    })();
                    if let Err(error) = outcome {
                        tracing::debug!(%error, "event stream ended");
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                });
                continue;
            }

            let response = self.handle_request(
                &request.method,
                &request.path,
                &request.query,
                &request.headers,
                &request.body,
            );
            stream.write_all(response.to_http().as_bytes())?;
            stream.flush()?;
        }
        Ok(())
    }

    /// Extracts one string field from a JSON body (`None` when absent or
    /// not a string — never a panic on untrusted input).
    fn body_field(body: &str, field: &str) -> Option<String> {
        serde_json::from_str::<serde_json::Value>(body)
            .ok()?
            .get(field)?
            .as_str()
            .map(str::to_string)
    }
}

/// A parsed HTTP request (the local API's whole transport surface).
struct ApiRequest {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
}

/// Reads one HTTP/1.1 request off `stream` (bounded header area,
/// content-length body; one request per connection).
///
/// # Errors
///
/// [`std::io::Error`] on socket failures; an unparseable request
/// becomes [`None`].
fn read_request(
    stream: &mut std::os::unix::net::UnixStream,
) -> std::io::Result<Option<ApiRequest>> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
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
    let target = parts.next().unwrap_or_default().to_string();
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target, String::new()),
    };
    let mut headers = Vec::new();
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
        headers.push((name, value));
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
    Ok(Some(ApiRequest {
        method,
        path,
        query,
        headers,
        body,
    }))
}

/// Whether `concrete` matches a templated route path (same segment
/// count; every `{param}` segment consumes exactly one non-empty
/// segment).
fn path_matches(template: &str, concrete: &str) -> bool {
    if !template.contains('{') {
        return false;
    }
    let template_segments: Vec<&str> = template.split('/').collect();
    let concrete_segments: Vec<&str> = concrete.split('/').collect();
    template_segments.len() == concrete_segments.len()
        && template_segments
            .iter()
            .zip(&concrete_segments)
            .all(|(template, concrete)| template.starts_with('{') || template == concrete)
}

/// Extracts the `{param}` value from a matched route path.
fn path_param(path: &str, prefix: &str) -> String {
    path.strip_prefix(prefix).unwrap_or_default().to_string()
}

/// The `OpenAPI` 3.1 document for the public API subset (T1), rendered
/// from [`route_table`] — the artifact the A2 drift gate pins.
#[must_use]
pub fn openapi_document() -> serde_json::Value {
    let mut paths = serde_json::Map::new();
    for route in route_table() {
        let mut operation = serde_json::Map::new();
        operation.insert("summary".to_string(), json!(route.summary));
        operation.insert("operationId".to_string(), json!(operation_id(&route)));
        if let Some(scope) = route.scope {
            operation.insert("security".to_string(), json!([{ "bearerAuth": [scope] }]));
        }
        if route.body {
            operation.insert(
                "requestBody".to_string(),
                json!({
                    "required": true,
                    "content": {
                        "application/json": {
                            "schema": { "type": "object", "required": ["repo"],
                                        "properties": { "repo": { "type": "string" } } }
                        }
                    }
                }),
            );
        }
        if route.path == "/v1/events" {
            // The M199 stream route answers 200 with a never-ending
            // NDJSON or SSE body, not one JSON object.
            operation.insert(
                "responses".to_string(),
                json!({
                    "200": { "description": route.summary,
                             "content": {
                                 "application/x-ndjson": { "schema": { "type": "string" } },
                                 "text/event-stream": { "schema": { "type": "string" } }
                             } },
                    "401": { "description": "missing or invalid bearer token" },
                    "403": { "description": "the server was not started with the required scope" },
                }),
            );
        } else {
            operation.insert(
                "responses".to_string(),
                json!({
                    "200": { "description": route.summary,
                             "content": { "application/json": { "schema": { "type": "object" } } } },
                    "401": { "description": "missing or invalid bearer token" },
                    "403": { "description": "the server was not started with the required scope" },
                }),
            );
        }
        let parameters = route_params(&route);
        if !parameters.is_empty() {
            operation.insert("parameters".to_string(), json!(parameters));
        }
        paths.insert(
            route.path.to_string(),
            json!({ route.method.to_lowercase(): operation }),
        );
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "ContextBraid Local API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "The stable local API subset (M198) served over HTTP-over-UDS. \
                            Semantic versioning: breaking path/payload changes bump the major version.",
        },
        "servers": [ { "url": "uds+http://context-braid", "description": "The private run-directory socket (braid local-api --uds-http)" } ],
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer" }
            },
            "schemas": {
                "WorkspaceSummary": {
                    "type": "object",
                    "required": ["repo_name", "repo_path", "git_branch", "dirty_files", "sessions"],
                    "properties": {
                        "repo_name": { "type": "string" },
                        "repo_path": { "type": "string" },
                        "git_branch": { "type": "string" },
                        "dirty_files": { "type": "integer" },
                        "sessions": { "type": "integer" }
                    }
                },
                "SessionStatusSummary": {
                    "type": "object",
                    "required": ["repo_name", "tab_ref", "title", "url", "status", "updated_at_ms", "is_focused"],
                    "properties": {
                        "repo_name": { "type": "string" },
                        "tab_ref": { "type": "string" },
                        "title": { "type": "string" },
                        "url": { "type": "string" },
                        "status": { "type": "string" },
                        "updated_at_ms": { "type": "integer" },
                        "is_focused": { "type": "boolean" }
                    }
                },
                "ArtifactSummary": {
                    "type": "object",
                    "required": ["id", "kind", "source", "size_bytes", "created_at_ms"],
                    "properties": {
                        "id": { "type": "string" },
                        "kind": { "type": "string" },
                        "source": { "type": "string" },
                        "size_bytes": { "type": "integer" },
                        "created_at_ms": { "type": "integer" }
                    }
                }
            }
        },
        "paths": paths,
    })
}

/// The camelCase operation id for one route (`GET /v1/workspaces` →
/// `getWorkspaces`).
fn operation_id(route: &RouteDef) -> String {
    let mut words: Vec<String> = route
        .path
        .trim_start_matches("/v1/")
        .split('/')
        .filter(|segment| !segment.starts_with('{'))
        .map(|segment| segment.split('-').map(capitalize).collect::<String>())
        .collect();
    if route.method == "POST" {
        words.insert(0, "Create".to_string());
    } else {
        words.insert(0, capitalize(route.method.to_lowercase().as_str()));
    }
    let head = words.remove(0);
    format!("{head}{}", words.concat())
}

/// Capitalizes the first ASCII letter of `word`.
fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// The `OpenAPI` parameter list for one route (path/query parameters).
fn route_params(route: &RouteDef) -> Vec<serde_json::Value> {
    let mut params = Vec::new();
    if route.path.contains("{session}") {
        params.push(json!({
            "name": "session", "in": "path", "required": true,
            "schema": { "type": "string" },
            "description": "Repository name or browser:window:tab reference",
        }));
    }
    if route.path == "/v1/artifacts" {
        params.push(json!({
            "name": "limit", "in": "query", "required": false,
            "schema": { "type": "integer", "default": 20 },
            "description": "Maximum entries returned",
        }));
    }
    if route.path == "/v1/events" {
        params.push(json!({
            "name": "cursor", "in": "query", "required": false,
            "schema": { "type": "integer", "default": -1 },
            "description": "Resume after this seq (-1 = from the oldest retained event; \
                            A1: a reconnecting client receives all missed events)",
        }));
        params.push(json!({
            "name": "follow", "in": "query", "required": false,
            "schema": { "type": "boolean", "default": false },
            "description": "Keep streaming appends until the client disconnects",
        }));
        params.push(json!({
            "name": "filter", "in": "query", "required": false,
            "schema": { "type": "string" },
            "description": "Comma-separated kind names or prefixes (e.g. turn.completed,ci)",
        }));
        params.push(json!({
            "name": "poll-ms", "in": "query", "required": false,
            "schema": { "type": "integer", "default": 250 },
            "description": "Follow poll interval in milliseconds (10..=5000)",
        }));
        params.push(json!({
            "name": "format", "in": "query", "required": false,
            "schema": { "type": "string", "enum": ["ndjson", "sse"] },
            "description": "Wire format; text/event-stream via Accept also selects SSE",
        }));
    }
    params
}

/// The generated TypeScript SDK (T2): one method per route, speaking
/// HTTP over the UDS socket with Node's `http` module. Regenerate with
/// `braid local-api --print-sdk ts`.
/// Renders the generated TypeScript SDK.
///
/// # Errors
///
/// Returns an error when the method docs cannot be formatted (a
/// programming bug, never runtime input).
pub fn typescript_sdk() -> anyhow::Result<String> {
    use std::fmt::Write as _;
    let mut methods = String::new();
    for route in route_table() {
        let name = sdk_method_name(&route);
        if route.path == "/v1/events" {
            // The M199 stream route: a callback-based streaming method,
            // not a buffered request (follow=1 never ends).
            write!(
                methods,
                "  /** {} */\n  streamEvents(onEvent: (event: unknown) => void, query = \"\"): void {{\n    this.stream(`/v1/events${{query ? `?${{query}}` : \"\"}}`, onEvent);\n  }}\n\n",
                route.summary
            )?;
            continue;
        }
        let param_decl = if route.path.contains("{session}") {
            "session: string"
        } else if route.body {
            "payload: Record<string, string>"
        } else {
            ""
        };
        let call = if route.path.contains("{session}") {
            format!(
                "this.request(\"{}\", `/v1/sessions/${{session}}`)",
                route.method
            )
        } else if route.body {
            format!(
                "this.request(\"{}\", \"{}\", payload)",
                route.method, route.path
            )
        } else {
            format!("this.request(\"{}\", \"{}\")", route.method, route.path)
        };
        write!(
            methods,
            "  /** {} */\n  {}({}): Promise<unknown> {{\n    return {call};\n  }}\n\n",
            route.summary, name, param_decl
        )?;
    }
    Ok(format!(
        r#"// Generated by `braid local-api --print-sdk ts` (M198). Do not edit by hand:
// regenerate from the running daemon so the SDK always matches the server.
// Semantic versioning: the SDK major version tracks the API major version.
import http from "node:http";

export interface LocalApiOptions {{
  /** The daemon's local API socket path (`braid local-api --uds-http`). */
  socketPath: string;
  /** The bearer token when the server was started with `--token`. */
  token?: string;
}}

/** The generated ContextBraid local API client (M198 T2). */
export class ContextBraidLocalApi {{
  constructor(private readonly options: LocalApiOptions) {{}}

  private request(method: string, path: string, payload?: unknown): Promise<unknown> {{
    return new Promise((resolve, reject) => {{
      const body = payload === undefined ? undefined : JSON.stringify(payload);
      const headers: Record<string, string | number | undefined> = {{}};
      if (this.options.token !== undefined) {{
        headers.Authorization = `Bearer ${{this.options.token}}`;
      }}
      if (body !== undefined) {{
        headers["Content-Type"] = "application/json";
        headers["Content-Length"] = Buffer.byteLength(body);
      }}
      const req = http.request(
        {{ socketPath: this.options.socketPath, path, method, headers }},
        (res) => {{
          let data = "";
          res.on("data", (chunk: string) => {{
            data += chunk;
          }});
          res.on("end", () => {{
            const parsed = data.length === 0 ? {{}} : JSON.parse(data);
            if (res.statusCode !== undefined && res.statusCode >= 400) {{
              reject(new Error(`${{res.statusCode}} ${{data}}`));
            }} else {{
              resolve(parsed);
            }}
          }});
        }},
      );
      req.on("error", reject);
      if (body !== undefined) {{
        req.write(body);
      }}
      req.end();
    }});
  }}

  /** Streams one long-lived response (M199 `/v1/events`): every NDJSON
    * line (or SSE `data:` payload) lands in `onEvent` as it arrives. */
  private stream(path: string, onEvent: (event: unknown) => void): void {{
    const headers: Record<string, string | number | undefined> = {{}};
    if (this.options.token !== undefined) {{
      headers.Authorization = `Bearer ${{this.options.token}}`;
      headers.Accept = "text/event-stream";
    }}
    const req = http.request(
      {{ socketPath: this.options.socketPath, path, method: "GET", headers }},
      (res) => {{
        let buffered = "";
        res.on("data", (chunk: string) => {{
          buffered += chunk;
          const lines = buffered.split("\\n");
          buffered = String(lines.pop());
          for (const line of lines) {{
            const trimmed = line.trim();
            if (trimmed.startsWith("data: ")) {{
              const payload = trimmed.slice("data: ".length);
              try {{ onEvent(JSON.parse(payload)); }} catch {{ /* skip partial frame */ }}
            }} else if (trimmed.startsWith("{{")) {{
              try {{ onEvent(JSON.parse(trimmed)); }} catch {{ /* skip partial line */ }}
            }}
          }}
        }});
      }},
    );
    req.on("error", () => {{ /* the stream ended (server closed) */ }});
    req.end();
  }}

{methods}}}
"#
    ))
}

/// The camelCase SDK method name for one route.
fn sdk_method_name(route: &RouteDef) -> String {
    let id = operation_id(route);
    format!(
        "{}{}",
        id.chars().next().unwrap_or('x').to_lowercase(),
        id.chars().skip(1).collect::<String>()
    )
}

/// The generated Python SDK (T2): `http.client` over a Unix socket.
/// Regenerate with `braid local-api --print-sdk python`.
/// Renders the generated Python SDK.
///
/// # Errors
///
/// Returns an error when the method docs cannot be formatted (a
/// programming bug, never runtime input).
pub fn python_sdk() -> anyhow::Result<String> {
    use std::fmt::Write as _;
    let mut methods = String::new();
    for route in route_table() {
        let name = sdk_method_name(&route);
        if route.path == "/v1/events" {
            // The M199 stream route: an iterator over the streamed
            // payloads, not one buffered response (follow=1 never ends).
            write!(
                methods,
                "    \"\"\"{}\"\"\"\n    def stream_events(self, query: str = \"\"):\n        yield from self._stream(\"/v1/events\" + (\"?\" + query if query else \"\"))\n\n",
                route.summary
            )?;
            continue;
        }
        let signature = if route.path.contains("{session}") {
            "def get_sessions_item(self, session: str):".to_string()
        } else {
            format!("def {name}(self):")
        };
        let call = if route.path.contains("{session}") {
            "self._request(\"GET\", f\"/v1/sessions/{session}\")".to_string()
        } else {
            format!("self._request(\"{}\", \"{}\")", route.method, route.path)
        };
        write!(
            methods,
            "    \"\"\"{}\"\"\"\n    {}\n        return {call}\n\n",
            route.summary, signature
        )?;
    }
    Ok(format!(
        r#"# Generated by `braid local-api --print-sdk python` (M198). Do not edit by
# hand: regenerate from the running daemon so the SDK always matches the
# server. Semantic versioning: the SDK major version tracks the API's.

import http.client
import json
import socket


class ContextBraidLocalApi:
    """The generated ContextBraid local API client (M198 T2)."""

    def __init__(self, socket_path: str, token: str | None = None) -> None:
        self.socket_path = socket_path
        self.token = token

    def _request(self, method: str, path: str, payload: dict | None = None):
        conn = http.client.HTTPConnection("context-braid", timeout=30)
        # http.client has no native UDS support: swap the connection's
        # socket for one bound to the daemon's run-directory socket.
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(self.socket_path)
        conn.sock = sock
        headers = {{}}
        if self.token is not None:
            headers["Authorization"] = f"Bearer {{self.token}}"
        body = json.dumps(payload) if payload is not None else None
        if body is not None:
            headers["Content-Type"] = "application/json"
        conn.request(method, path, body=body, headers=headers)
        response = conn.getresponse()
        data = response.read().decode()
        conn.close()
        parsed = json.loads(data) if data else {{}}
        if response.status >= 400:
            raise RuntimeError(f"{{response.status}} {{data}}")
        return parsed

    def _stream(self, path: str):
        """Yields every payload of a long-lived NDJSON/SSE response
        (M199 ``/v1/events``) as it arrives."""
        conn = http.client.HTTPConnection("context-braid", timeout=None)
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(self.socket_path)
        conn.sock = sock
        headers = {{}}
        if self.token is not None:
            headers["Authorization"] = f"Bearer {{self.token}}"
        conn.request("GET", path, headers=headers)
        response = conn.getresponse()
        if response.status >= 400:
            raise RuntimeError(f"{{response.status}}")
        for raw_line in response:
            line = raw_line.decode().strip()
            if not line:
                continue
            if line.startswith("data: "):
                line = line[len("data: "):]
            if line.startswith("{{"):
                yield json.loads(line)

{methods}}}
"#
    ))
}

/// The `braid local-api` argument surface (M198 T1).
#[derive(Debug, clap::Parser)]
#[command(
    name = "braid local-api",
    about = "Serve the stable local REST API over HTTP-over-UDS (M198)"
)]
pub struct LocalApiArgs {
    /// Override the daemon socket path (defaults to the configured socket).
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub socket: Option<PathBufHolder>,
    /// Serve the API on this Unix socket path.
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub uds_http: Option<PathBufHolder>,
    /// Require this bearer token on every non-health request (M9).
    #[arg(long, value_name = "TOKEN")]
    pub token: Option<String>,
    /// Grant a scope to this server instance (repeatable: `read`,
    /// `focus`; `read` is granted by default).
    #[arg(long = "scope", value_name = "SCOPE")]
    pub scopes: Vec<String>,
    /// Print the `OpenAPI` 3.1 document to stdout and exit (the A2 drift
    /// snapshot's generator).
    #[arg(long)]
    pub print_openapi: bool,
    /// Print the generated SDK (`ts` or `python`) to stdout and exit.
    #[arg(long, value_name = "LANG")]
    pub print_sdk: Option<String>,
}

/// A path holder so the parser stays testable without platform paths.
pub type PathBufHolder = std::path::PathBuf;

/// Runs the `braid local-api` invocation.
///
/// # Errors
///
/// [`anyhow::Error`] for usage problems and any transport failure.
pub fn run_local_api_command(args: &[String]) -> anyhow::Result<()> {
    let parsed: Vec<String> = std::iter::once("local-api".to_string())
        .chain(args.iter().cloned())
        .collect();
    let args = LocalApiArgs::try_parse_from(&parsed)
        .map_err(|err| anyhow::anyhow!("{}", err.render().ansi()))?;
    if args.print_openapi {
        println!("{}", serde_json::to_string_pretty(&openapi_document())?);
        return Ok(());
    }
    if let Some(lang) = &args.print_sdk {
        match lang.as_str() {
            "ts" | "typescript" => println!("{}", typescript_sdk()?),
            "python" | "py" => println!("{}", python_sdk()?),
            other => anyhow::bail!("unknown SDK language {other:?} (ts | python)"),
        }
        return Ok(());
    }
    let Some(path) = &args.uds_http else {
        anyhow::bail!("--uds-http PATH is required to serve (or use --print-openapi/--print-sdk)");
    };
    let socket = args
        .socket
        .clone()
        .map_or_else(crate::query::configured_socket_path, Ok)?;
    let mut scopes = args.scopes.clone();
    if scopes.is_empty() {
        scopes.push(SCOPE_READ.to_string());
    }
    let config = LocalApiConfig {
        token: args.token.clone(),
        scopes,
    };
    let server = LocalApiServer::new(crate::mcp_server::DaemonMcpBackend::connect(socket), config);
    // best-effort cleanup: a stale socket path is not an error (M29 rationale)
    let _ = std::fs::remove_file(path);
    let listener = braid_platform::unix::bind_unix_listener_owner_only(path)
        .map_err(|err| anyhow::anyhow!("binding the local API socket {}: {err}", path.display()))?;
    // The REST surface carries workspaces, sessions and events: keep the
    // socket owner-only (0600) regardless of the process umask, like the
    // daemon socket (server.rs).
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
            anyhow::anyhow!(
                "setting 0600 on the local API socket {}: {err}",
                path.display()
            )
        })?;
    }
    tracing::info!(
        path = %path.display(),
        "braid local-api: serving the stable REST surface (see docs/local-api.md)"
    );
    server
        .serve(&listener)
        .map_err(|err| anyhow::anyhow!("the local API transport failed: {err}"))
}
