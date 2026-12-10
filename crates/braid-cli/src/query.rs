//! The daemon-backed CLI commands (M19 T1/T2): `status`, `repos`,
//! `sessions`, `focus`, `open`, `mute`, `unmute`, `jump-alert` and `cycle`
//! over the private Unix socket, following the M17 `braid stats` client
//! pattern (blocking std socket, `session.open` handshake with the `cli`
//! role, one request per invocation).
//!
//! Read commands take `--json` (T2: machine-readable output from the M6
//! schema types); human output renders compact tables with colour only on a
//! TTY, honouring `NO_COLOR`. `jump-alert`/`cycle` have no v2 catalogue
//! counterpart yet (`docs/protocol/v2.md` §5), so they travel on the v1
//! shim (§8: the first line decides the wire mode) on a dedicated
//! connection — exactly the path the Raycast no-view commands use.

use crate::cli::CliError;
use anyhow::{Context, Result, anyhow};
use braid_model::domain::TabContextPayload;
use braid_proto::v2::{
    ClientRole, DashboardPayload, Envelope, EnvelopeKind, RepoAddResult, RepoMuteResult,
    RepoOpenParams, RepoOpenTarget, RepoRemoveResult, SessionCapabilities, SessionOpenParams,
    TabFocusParams, TabSyncParams, TabSyncResult,
};
use serde::Serialize;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

// M1 A3 budget split: the human renderers live in `crate::render` now; the
// public import paths (`braid_cli::query::render_status`, `::Output`,
// `::SessionRow`) keep working through this re-export.
pub use crate::render::{Output, SessionRow, render_repos, render_sessions, render_status};

/// How long the client waits for the daemon before giving up (bounded, so a
/// hung daemon cannot hang a script).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// A blocking protocol v2 client session: one connection, handshake done,
/// correlated request ids.
pub struct DaemonClient {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
    next_id: u64,
}

impl DaemonClient {
    /// Connects to `socket` and performs the mandatory `session.open`
    /// handshake (REQ-014) with the `cli` role.
    ///
    /// # Errors
    ///
    /// Returns an error when the socket is unreachable, the handshake is
    /// refused (foreign peer `E2001`, safe-mode restrictions aside) or the
    /// reply is malformed.
    pub fn connect(socket: &Path) -> Result<Self> {
        let stream = UnixStream::connect(socket).map_err(|err| {
            anyhow::Error::new(braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::DaemonSocketUnavailable,
                format!(
                    "connecting to the daemon socket {}: {err}",
                    socket.display()
                ),
            ))
        })?;
        stream
            .set_read_timeout(Some(REQUEST_TIMEOUT))
            .context("setting the socket read timeout")?;
        stream
            .set_write_timeout(Some(REQUEST_TIMEOUT))
            .context("setting the socket write timeout")?;
        let writer = stream
            .try_clone()
            .context("cloning the socket handle for writes")?;
        let mut client = Self {
            writer,
            reader: BufReader::new(stream),
            next_id: 0,
        };
        let capabilities: SessionCapabilities = client.request(
            "session.open",
            &SessionOpenParams {
                role: ClientRole::Cli,
                client_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                accept: vec!["v2".to_string()],
                // M23 T1: the CLI declares its component identity so the
                // daemon computes the compatibility verdict.
                component: Some("cli".to_string()),
                protocol_min: Some("v2".to_string()),
                protocol_max: Some("v2".to_string()),
            },
        )?;
        // REQ-013: the negotiated protocol major must be one we accept.
        anyhow::ensure!(
            capabilities.protocol == "v2",
            "the daemon negotiated an unsupported protocol version: {}",
            capabilities.protocol
        );
        Ok(client)
    }

    /// Sends one v2 request and parses the typed result.
    ///
    /// # Errors
    ///
    /// Returns an error when the reply is an error envelope (coded `E*`),
    /// the connection drops or the result does not match the expected type.
    pub fn request<P: Serialize, R: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        params: &P,
    ) -> Result<R> {
        let params_value =
            serde_json::to_value(params).context("serializing the request params")?;
        let raw = self.request_raw(method, &params_value)?;
        serde_json::from_value(raw)
            .with_context(|| format!("parsing the {method} result (M6 schema mismatch?)"))
    }

    /// Sends one v2 request and returns the raw JSON result.
    ///
    /// # Errors
    ///
    /// Returns an error when the reply is an error envelope, the connection
    /// drops or the reply is malformed.
    pub fn request_raw(
        &mut self,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.next_id += 1;
        let id = format!("cli-{}", self.next_id);
        let envelope = Envelope {
            v: 2,
            id: id.clone(),
            kind: EnvelopeKind::Request,
            method: Some(method.to_string()),
            event: None,
            params: Some(params.clone()),
            result: None,
            error: None,
            data: None,
            ts: None,
        };
        let line = serde_json::to_string(&envelope).context("serializing the request")?;
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.write_all(b"\n"))
            .and_then(|()| self.writer.flush())
            .context("writing the request")?;
        let mut reply_line = String::new();
        let read = self
            .reader
            .read_line(&mut reply_line)
            .context("reading the daemon reply")?;
        anyhow::ensure!(
            read > 0,
            "the daemon closed the connection before replying to {method}"
        );
        let reply: Envelope = serde_json::from_str(reply_line.trim())
            .with_context(|| format!("parsing the {method} reply envelope"))?;
        if let Some(error) = &reply.error {
            // M29 A1: daemon error envelopes carry the registry code (plus
            // title/remedy); the CLI renders the coded, actionable form.
            let code = braid_proto::error_codes::ErrorCode::from_code(error.code)
                .unwrap_or(braid_proto::error_codes::ErrorCode::HandlerFailed);
            return Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    code,
                    format!("{} ({method})", error.message),
                ),
            ));
        }
        anyhow::ensure!(
            reply.kind == EnvelopeKind::Response,
            "unexpected reply kind for {method}: {:?}",
            reply.kind
        );
        Ok(reply.result.unwrap_or(serde_json::Value::Null))
    }

    /// `dashboard.get` — the alert-sorted snapshot (§5).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn dashboard(&mut self) -> Result<DashboardPayload> {
        self.request("dashboard.get", &serde_json::json!({}))
    }

    /// `tab.sync` — idempotent snapshot upload (REQ-023); the test seed path
    /// and future scripted uploads.
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn tab_sync(
        &mut self,
        browser: &str,
        tabs: Vec<TabContextPayload>,
    ) -> anyhow::Result<TabSyncResult> {
        self.request(
            "tab.sync",
            &TabSyncParams {
                browser: browser.to_string(),
                profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                tabs,
            },
        )
    }

    /// `tab.focus` — focus one tab by coordinates (§7).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn tab_focus(&mut self, browser: &str, window_id: i64, tab_id: i64) -> Result<()> {
        let _: serde_json::Value = self.request(
            "tab.focus",
            &TabFocusParams {
                browser: browser.to_string(),
                profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                window_id,
                tab_id,
            },
        )?;
        Ok(())
    }

    /// `repo.open` — open a validated repository path (REQ-048).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`]; the
    /// daemon answers `E3001` for undiscovered paths.
    pub fn repo_open(&mut self, repo_path: &str, as_editor: bool) -> Result<()> {
        let _: serde_json::Value = self.request(
            "repo.open",
            &RepoOpenParams {
                repo_path: repo_path.to_string(),
                target: if as_editor {
                    RepoOpenTarget::Editor
                } else {
                    RepoOpenTarget::Terminal
                },
            },
        )?;
        Ok(())
    }

    /// `repo.add` — pin a repository into the catalogue (M66 T3).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn repo_add(&mut self, path: &str) -> Result<RepoAddResult> {
        self.request(
            "repo.add",
            &braid_proto::v2::RepoAddParams {
                path: path.to_string(),
            },
        )
    }

    /// `repo.remove` — unpin a repository (M66 T3).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn repo_remove(&mut self, path: &str) -> Result<RepoRemoveResult> {
        self.request(
            "repo.remove",
            &braid_proto::v2::RepoRemoveParams {
                path: path.to_string(),
            },
        )
    }

    /// `repo.mute` — arm/toggle the mute window (M0 semantics; `0` clears).
    ///
    /// # Errors
    ///
    /// Propagates the connection/decode errors of [`Self::request`].
    pub fn repo_mute(&mut self, repo_name: &str, duration_ms: u64) -> Result<u64> {
        let result: RepoMuteResult = self.request(
            "repo.mute",
            &braid_proto::v2::RepoMuteParams {
                repo_name: repo_name.to_string(),
                duration_ms,
            },
        )?;
        Ok(result.muted_until_ms)
    }
}

/// One legacy v1 request on a dedicated connection (§8: the first line
/// decides the wire mode).
///
/// # Errors
///
/// Returns an error when the socket is unreachable or the daemon answers a
/// coded error instead of an ack.
pub fn send_v1(socket: &Path, payload: &serde_json::Value) -> Result<()> {
    let stream = UnixStream::connect(socket)
        .with_context(|| format!("connecting to the daemon socket {}", socket.display()))?;
    stream
        .set_read_timeout(Some(REQUEST_TIMEOUT))
        .context("setting the socket read timeout")?;
    let mut writer = stream
        .try_clone()
        .context("cloning the socket handle for writes")?;
    let mut reader = BufReader::new(stream);
    let line = serde_json::to_string(payload).context("serializing the v1 request")?;
    writer
        .write_all(line.as_bytes())
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
        .context("writing the v1 request")?;
    let mut reply = String::new();
    let read = reader
        .read_line(&mut reply)
        .context("reading the v1 reply")?;
    anyhow::ensure!(read > 0, "the daemon closed the connection before replying");
    let value: serde_json::Value =
        serde_json::from_str(reply.trim()).context("parsing the v1 reply")?;
    match value.get("type").and_then(serde_json::Value::as_str) {
        Some("ack") => Ok(()),
        Some(_) => {
            let code = value
                .get("code")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(4000);
            let message = value
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unspecified daemon error");
            let code =
                braid_proto::error_codes::ErrorCode::from_code(u16::try_from(code).unwrap_or(4000))
                    .unwrap_or(braid_proto::error_codes::ErrorCode::HandlerFailed);
            Err(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(code, message),
            ))
        }
        None => Err(anyhow::Error::new(
            braid_proto::error_codes::CodedError::new(
                braid_proto::error_codes::ErrorCode::MalformedJson,
                "malformed reply from the daemon",
            ),
        )),
    }
}

/// Runs a daemon-client operation and maps its failure onto the operation
/// exit code (M19 T2: connectivity/coded errors are operation failures,
/// exit 1).
pub(crate) fn op<T>(body: impl FnOnce() -> anyhow::Result<T>) -> Result<T, CliError> {
    body().map_err(CliError::Operation)
}

/// `braid status` — the alert-sorted cockpit snapshot (Raycast List and
/// menu-bar read the same payload).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable or a
/// request fails; rendering never fails.
pub fn status(socket: &Path, output: Output) -> Result<String, CliError> {
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        let payload = client.dashboard()?;
        Ok(match output {
            Output::Json => serde_json::to_string_pretty(&payload)
                .context("serializing the dashboard payload")?,
            Output::Human => render_status(&payload),
        })
    })
}

/// `braid repos` — the discovered repositories with branch/dirt state.
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable.
pub fn repos(socket: &Path, output: Output) -> Result<String, CliError> {
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        let payload = client.dashboard()?;
        Ok(match output {
            Output::Json => serde_json::to_string_pretty(&payload.projects)
                .context("serializing the projects")?,
            Output::Human => render_repos(&payload),
        })
    })
}

/// `braid sessions` — the flattened agent-tab roster.
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable.
pub fn sessions(socket: &Path, output: Output) -> Result<String, CliError> {
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        let payload = client.dashboard()?;
        let rows: Vec<SessionRow<'_>> = payload
            .projects
            .iter()
            .flat_map(|project| {
                project.tabs.iter().map(|tab| SessionRow {
                    repo_name: &project.repo_name,
                    repo_path: &project.repo_path,
                    browser: &tab.browser,
                    window_id: tab.window_id,
                    tab_id: tab.tab_id,
                    title: &tab.title,
                    status: match tab.status {
                        braid_model::domain::AgentStatus::Working => "working",
                        braid_model::domain::AgentStatus::NeedsAttention => "needs-attention",
                        braid_model::domain::AgentStatus::Completed => "done",
                        braid_model::domain::AgentStatus::Idle => "idle",
                    },
                    url: &tab.url,
                })
            })
            .collect();
        Ok(match output {
            Output::Json => serde_json::to_string_pretty(&serde_json::json!({ "sessions": rows }))
                .context("serializing the session roster")?,
            Output::Human => render_sessions(&rows),
        })
    })
}

/// `braid focus <repo|tab>` — focus the agent tab of `repo` (the alerted or
/// first tracked tab, Raycast ⌘↩'s equivalent) or an explicit
/// `browser:window:tab` reference.
///
/// # Errors
///
/// Returns [`CliError::Usage`] for malformed tab references and
/// [`CliError::Operation`] (coded daemon errors) for unknown repos or repos
/// without tracked tabs.
pub fn focus(socket: &Path, target: &str) -> Result<(), CliError> {
    let parts: Vec<&str> = target.split(':').collect();
    if parts.len() == 3 {
        let browser = parts[0];
        let window_id: i64 = parts[1]
            .parse()
            .map_err(|_| CliError::Usage(anyhow!("window id must be an integer: {target}")))?;
        let tab_id: i64 = parts[2]
            .parse()
            .map_err(|_| CliError::Usage(anyhow!("tab id must be an integer: {target}")))?;
        return op(|| {
            let mut client = DaemonClient::connect(socket)?;
            client.tab_focus(browser, window_id, tab_id)
        });
    }
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        let payload = client.dashboard()?;
        let project = payload
            .projects
            .iter()
            .find(|project| project.repo_name.eq_ignore_ascii_case(target))
            .ok_or_else(|| {
                anyhow::Error::new(braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::UnknownMethod,
                    format!(
                        "no repository named '{target}' (known: {})",
                        payload
                            .projects
                            .iter()
                            .map(|project| project.repo_name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ))
            })?;
        let tab = project
            .tabs
            .iter()
            .find(|tab| tab.is_focused)
            .or_else(|| project.tabs.first())
            .ok_or_else(|| {
                anyhow::Error::new(braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::HandlerFailed,
                    format!(
                        "repo '{}' has no tracked agent tab to focus",
                        project.repo_name
                    ),
                ))
            })?;
        client.tab_focus(&tab.browser, tab.window_id, tab.tab_id)
    })
}

/// `braid open <repo> [--editor|--terminal]` — open a discovered repository
/// (the Raycast Open in Editor / Open in Terminal actions). A name resolves
/// through the dashboard; an existing path is passed through for
/// validation.
///
/// # Errors
///
/// Returns [`CliError::Usage`] when both targets are requested and
/// [`CliError::Operation`] (daemon `E3001`) for undiscovered repos.
pub fn open(socket: &Path, repo: &str, as_editor: bool, as_terminal: bool) -> Result<(), CliError> {
    if as_editor == as_terminal {
        return Err(CliError::Usage(anyhow!(
            "choose exactly one of --editor (default) or --terminal"
        )));
    }
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        let repo_path = if Path::new(repo).is_dir() {
            repo.to_string()
        } else {
            let payload = client.dashboard()?;
            let project = payload
                .projects
                .iter()
                .find(|project| project.repo_name.eq_ignore_ascii_case(repo))
                .ok_or_else(|| {
                    anyhow::Error::new(braid_proto::error_codes::CodedError::new(
                        braid_proto::error_codes::ErrorCode::InvalidRepoPath,
                        format!("'{repo}' is neither a directory nor a discovered repository"),
                    ))
                })?;
            project.repo_path.clone()
        };
        client.repo_open(&repo_path, as_editor)
    })
}

/// `braid mute <repo> [--duration-ms N]` — arm the mute window (default 30
/// minutes, M0 semantics).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon rejects the repo.
pub fn mute(socket: &Path, repo: &str, duration_ms: u64) -> Result<u64, CliError> {
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        client.repo_mute(repo, duration_ms)
    })
}

/// `braid unmute <repo>` — clear the mute window (`repo.mute` with `0`).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon rejects the repo.
pub fn unmute(socket: &Path, repo: &str) -> Result<(), CliError> {
    op(|| {
        let mut client = DaemonClient::connect(socket)?;
        client.repo_mute(repo, 0)?;
        Ok(())
    })
}

/// `braid jump-alert` — the Raycast no-view jump command (v1 shim path).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon refuses the jump.
pub fn jump_alert(socket: &Path) -> Result<(), CliError> {
    op(|| send_v1(socket, &serde_json::json!({ "type": "jump_next_alert" })))
}

/// `braid cycle [repo]` — the Raycast cycle-project command (v1 shim path).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon refuses the cycle.
pub fn cycle(socket: &Path, repo: Option<&str>) -> Result<(), CliError> {
    let mut payload = serde_json::json!({ "type": "cycle_project" });
    if let Some(name) = repo {
        payload["repo_name"] = serde_json::Value::String(name.to_string());
    }
    op(|| send_v1(socket, &payload))
}

/// The configured daemon socket path (the same source the daemon binds and
/// `doctor` reports).
///
/// # Errors
///
/// Returns an error when the configuration cannot be loaded.
pub fn configured_socket_path() -> Result<PathBuf> {
    let config_path = braid_model::BraidConfig::config_path()?;
    let config = braid_model::BraidConfig::load_from(&config_path)?;
    Ok(PathBuf::from(config.daemon.socket_path))
}

// Re-exports keep the `braid_cli::query` API stable across the M1 A3 split.
pub use crate::query_report::{AgentReport, agent_report, parse_progress};
