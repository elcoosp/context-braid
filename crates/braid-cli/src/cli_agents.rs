//! The M56 CLI-agent integrations (`docs/milestones/M56.md`): per-agent
//! wiring for the tools the roadmap tracks beyond Claude Code — Codex CLI,
//! opencode (documented hook mechanisms) and the uniform `braid run`
//! wrapper for everything else (Gemini CLI, aider, goose, unknown commands).
//!
//! Milestone tasks pinned here (quote for plan-fidelity):
//! - **M56 T1** — "Write per-agent integrations (`braid integrate <agent>`)
//!   using documented notification/hook mechanisms; fall back to … output
//!   heuristics only when no hook exists and never store output."
//!   - **Codex CLI**: the documented `notify` program in
//!     `~/.codex/config.toml` — one JSON argument (`agent-turn-complete`,
//!     fields `thread-id`/`turn-id`/`cwd`/`last-assistant-message`) — mapped
//!     onto one `asp.report` per turn.
//!   - **opencode**: a data-only plugin file under
//!     `<config>/opencode/plugin/` that shells out to `braid agent report`
//!     on the documented `session.created`/`session.idle`/`session.deleted`
//!     events.
//!   - **Gemini CLI, aider, goose**: no documented hook mechanism — the
//!     integration surfaces the [`run_wrapped`] command instead of
//!     inventing one.
//! - **M56 T2** — "`braid run -- <cmd>` wrapper reporting
//!   working/completed/failed with duration for any long command or
//!   unknown agent."
//! - **M56 A2** — "No terminal output is persisted or logged by default."
//!   Every path here inherits the child's stdio (never captured), reports
//!   no command content (titles carry the redacted assistant message or a
//!   duration only), and a missing daemon is a clean skip — the wrapper
//!   never blocks the wrapped tool.
//! - **M56 T3** — the agent identity resolves through the signature
//!   database (`braid_model::agent_registry`), so the cockpit label and the
//!   versioned fixture tests (`tests/fixtures/cli-agents/`) stay in step
//!   with the M53 catalogue.

use crate::claude_hooks::{HookOutcome, redact_preview};
use crate::cli::HookAgentArg;
use crate::query::{self, DaemonClient};
use anyhow::{Context, Result};
use braid_model::agent_registry::AgentSignatureRegistry;
use braid_proto::v2::{AspReportParams, AspState};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The agent id Codex CLI reports under (the signature DB id, `agent-signatures.yaml`).
pub const CODEX_AGENT: &str = "codex-cli";

/// The agent id the opencode plugin reports under.
pub const OPENCODE_AGENT: &str = "opencode";

/// The agent id `braid run` reports under for commands outside the
/// signature database (A1: unknown agents still surface).
pub const RUN_AGENT_FALLBACK: &str = "shell";

/// The backup suffix every integration writes before its first mutation.
pub(crate) const BACKUP_SUFFIX: &str = ".contextbraid.bak";

/// One mapped ASP report (the M55 [`crate::claude_hooks::HookReport`]
/// shape, reused across the CLI-agent wave): exactly the fields
/// `asp.report` carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionReport {
    pub state: AspState,
    pub agent: String,
    pub session_id: String,
    pub repo: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub progress: Option<braid_proto::v2::AspProgress>,
    pub url: Option<String>,
}

impl SessionReport {
    /// Builds the wire params for the `asp.report` method.
    #[must_use]
    pub fn to_params(&self) -> AspReportParams {
        AspReportParams {
            state: self.state,
            agent: self.agent.clone(),
            session_id: self.session_id.clone(),
            repo: self.repo.clone(),
            cwd: self.cwd.clone(),
            title: self.title.clone(),
            progress: self.progress.clone(),
            url: self.url.clone(),
            branch: None,
            focused: None,
        }
    }

    /// Delivers the report over the daemon socket. Integrations must never
    /// block their host tool: an absent or refusing daemon is a clean
    /// [`HookOutcome::Skipped`] (M55 T4 contract carried over).
    #[must_use]
    pub fn deliver(socket: &Path, report: &SessionReport) -> HookOutcome {
        let Ok(mut client) = DaemonClient::connect(socket) else {
            return HookOutcome::Skipped; // daemon absent: silent no-op.
        };
        let delivered = client
            .request::<AspReportParams, braid_proto::v2::AspReportResult>(
                "asp.report",
                &report.to_params(),
            )
            .is_ok();
        if delivered {
            HookOutcome::Delivered
        } else {
            HookOutcome::Skipped
        }
    }
}

/// Bounded, non-empty string helper for payload fields (INV-10 input
/// bounds): `None` outside `1..=max` chars.
fn bounded(value: Option<&str>, max: usize) -> Option<String> {
    value
        .filter(|value| !value.is_empty() && value.chars().count() <= max)
        .map(str::to_string)
}

/// Maps one Codex CLI `notify` payload (the JSON string passed as the last
/// argv element of the notify program) onto an ASP report.
///
/// The documented event set is `agent-turn-complete`; unknown event types
/// produce no report (nothing to claim). The turn's session identity is the
/// `thread-id` (falling back to `turn-id`), the `cwd` travels as the ASP
/// location hint, and the assistant message surfaces only through the
/// redacted, truncated cockpit title (A2: message content is never stored).
///
/// # Errors
///
/// Returns an error for malformed JSON — the hook entry point turns every
/// error into a silent skip; tests observe the distinction here.
pub fn map_codex_notify(payload: &str) -> Result<Option<SessionReport>> {
    let value: serde_json::Value =
        serde_json::from_str(payload).context("parsing the codex notify payload")?;
    let event_type = value.get("type").and_then(serde_json::Value::as_str);
    if event_type != Some("agent-turn-complete") {
        return Ok(None);
    }
    let session_id = bounded(
        value.get("thread-id").and_then(serde_json::Value::as_str),
        64,
    )
    .or_else(|| bounded(value.get("turn-id").and_then(serde_json::Value::as_str), 64));
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    let cwd = bounded(value.get("cwd").and_then(serde_json::Value::as_str), 4_096);
    let title = value
        .get("last-assistant-message")
        .and_then(serde_json::Value::as_str)
        .map(redact_preview);
    Ok(Some(SessionReport {
        state: AspState::Completed,
        agent: CODEX_AGENT.to_string(),
        session_id,
        repo: None, // the cwd hint resolves the repo through the git root.
        cwd,
        title,
        progress: None,
        url: None,
    }))
}

/// Maps one opencode plugin event payload (the JSON the plugin receives on
/// its event bus, recorded under `tests/fixtures/cli-agents/`) onto an ASP
/// report: `session.created` → working, `session.idle` → completed,
/// `session.deleted` → idle; anything else produces no report.
///
/// # Errors
///
/// Returns an error for malformed JSON.
pub fn map_opencode_event(payload: &str) -> Result<Option<SessionReport>> {
    let value: serde_json::Value =
        serde_json::from_str(payload).context("parsing the opencode event payload")?;
    let state = match value.get("type").and_then(serde_json::Value::as_str) {
        Some("session.created") => AspState::Working,
        Some("session.idle") => AspState::Completed,
        Some("session.deleted") => AspState::Idle,
        _ => return Ok(None),
    };
    let session_id = bounded(
        value
            .get("properties")
            .and_then(|properties| properties.get("info"))
            .and_then(|info| info.get("id"))
            .and_then(serde_json::Value::as_str),
        64,
    );
    let Some(session_id) = session_id else {
        return Ok(None);
    };
    Ok(Some(SessionReport {
        state,
        agent: OPENCODE_AGENT.to_string(),
        session_id,
        repo: None,
        cwd: None,
        title: None,
        progress: None,
        url: None,
    }))
}

/// Resolves the cockpit agent identity for a wrapped command (M56 T3): the
/// signature database's canonical id when the executable basename matches,
/// else `"shell"` (A1: unknown agents still surface, labelled honestly).
#[must_use]
pub fn agent_id_for_command(command: &str) -> String {
    let basename = Path::new(command).file_name().map_or_else(
        || command.to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let registry = AgentSignatureRegistry::builtin();
    for signature in &registry.signatures {
        if signature
            .exe_names
            .iter()
            .any(|exe| exe.eq_ignore_ascii_case(&basename))
        {
            return signature.id.clone();
        }
    }
    RUN_AGENT_FALLBACK.to_string()
}

/// The generated `session` id for one [`run_wrapped`] invocation: derived
/// from the pid and the wall-clock start so concurrent runs get distinct
/// sessions (A3-style concurrency, the M55 contract).
fn run_session_id(start: SystemTime) -> String {
    let millis = start
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    format!("run-{}-{millis}", std::process::id())
}

/// M153 T2: the disposable worktree for one wrapped run — created off the
/// session's repository root under the `braid/cli/` branch namespace (the
/// apply pipeline's `braid/` convention), so the review/apply/undo
/// surfaces and the worktree plumbing see a familiar shape. The caller
/// runs the child inside the returned path and reports it as the cwd hint.
///
/// # Errors
///
/// [`anyhow::Error`] when the working directory is outside a repository,
/// or the worktree cannot be created (an existing branch, the worktree
/// cap, a bare repository…).
fn create_run_worktree(
    agent: &str,
    session: &str,
) -> Result<braid_git::worktrees::WorktreeInfo> {
    let cwd = std::env::current_dir().context("braid run --worktree needs a working directory")?;
    let root = braid_model::discovery::git_root_containing(&cwd)
        .context("braid run --worktree needs to run inside a git repository")?;
    let short = session.split('-').next_back().unwrap_or(session);
    let branch = format!("braid/cli/{agent}-{short}");
    braid_git::worktrees::create_worktree(&root, &branch, None)
        .with_context(|| format!("creating the run worktree for {agent}"))
}

/// M56 T2 — runs `command` with the user's own stdio (never captured, A2)
/// and reports `working` → `completed`/`needs_attention` with the elapsed
/// duration. The child's exit code is returned so scripts keep their
/// semantics; a report failure never changes it (silent skip, hooks
/// contract). With `worktree` (M153 T2: "optional auto-worktree for new
/// CLI sessions") the command runs inside a disposable `braid/cli/…`
/// worktree created off the session's repository, so the agent's writes
/// never touch the user's checkout and the ASP session binds to the
/// isolated tree (the capture seam diffs it).
///
/// # Errors
///
/// Returns an error only when the command cannot be spawned at all (or
/// the `--worktree` repository/worktree cannot be prepared).
pub fn run_wrapped(command: &[String], socket: &Path, worktree: bool) -> Result<i32> {
    let Some(program) = command.first() else {
        anyhow::bail!("braid run needs a command after `--`");
    };
    let start = SystemTime::now();
    let agent = agent_id_for_command(program);
    let session = run_session_id(start);
    // M153 T2: the optional auto-worktree — created before the first
    // report so the session binds to the isolated tree from the start.
    let run_dir = if worktree {
        let info = create_run_worktree(&agent, &session)?;
        println!(
            "{}",
            rust_i18n::t!(
                "cli.run.worktree",
                locale = &run_locale(),
                path = info.path.display().to_string(),
                branch = info.branch
            )
        );
        Some(info.path)
    } else {
        None
    };
    let cwd = match &run_dir {
        Some(dir) => bounded(Some(&dir.to_string_lossy()), 4_096),
        None => std::env::current_dir()
            .ok()
            .and_then(|cwd| bounded(Some(&cwd.to_string_lossy()), 4_096)),
    };
    let report_working = SessionReport {
        state: AspState::Working,
        agent: agent.clone(),
        session_id: session.clone(),
        repo: None,
        cwd,
        title: None,
        progress: None,
        url: None,
    };
    let _outcome = SessionReport::deliver(socket, &report_working);

    // stdio::inherit: the tool's output stays in the user's terminal and is
    // never read, buffered or persisted by ContextBraid (M56 A2).
    let mut child = std::process::Command::new(program);
    child.args(command.iter().skip(1));
    if let Some(dir) = &run_dir {
        child.current_dir(dir);
    }
    let status = child
        .status()
        .with_context(|| format!("spawning {program}"))?;
    let seconds = start.elapsed().map_or(0, |elapsed| elapsed.as_secs());
    let (state, title) = if status.success() {
        (
            AspState::Completed,
            rust_i18n::t!(
                "cli.run.completed",
                locale = &run_locale(),
                seconds = seconds
            )
            .to_string(),
        )
    } else {
        (
            AspState::NeedsAttention,
            rust_i18n::t!("cli.run.failed", locale = &run_locale(), seconds = seconds).to_string(),
        )
    };
    let report_done = SessionReport {
        state,
        agent,
        session_id: session,
        repo: None,
        cwd: None,
        title: Some(title),
        progress: None,
        url: None,
    };
    let _outcome = SessionReport::deliver(socket, &report_done);
    Ok(status.code().unwrap_or(1))
}

/// The run wrapper's locale (the CLI resolution, INV-07).
pub(crate) fn run_locale() -> String {
    std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string())
}

/// The hook payload for `braid agent hook <agent> [PAYLOAD]`: the argument
/// when given, else stdin (the Claude Code shape).
///
/// # Errors
///
/// Returns an error when stdin cannot be read.
fn hook_payload(payload: Option<&str>) -> Result<String> {
    if let Some(payload) = payload {
        return Ok(payload.to_string());
    }
    let mut buf = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
        .context("reading the hook payload from stdin")?;
    Ok(buf)
}

/// The `braid agent hook <agent> [PAYLOAD]` entry point (M56 T1): maps the
/// payload through the per-agent mapper and delivers one report. **Always
/// exits 0** — every failure path is a silent skip so the hook never
/// blocks its agent, and a daemon-absent machine is a clean no-op.
pub fn run_hook_command(agent: Option<&str>, payload: Option<&str>) {
    let Ok(payload) = hook_payload(payload) else {
        return; // unreadable stdin: nothing to report.
    };
    let report = match agent {
        Some(CODEX_AGENT) => map_codex_notify(&payload),
        Some(OPENCODE_AGENT) => map_opencode_event(&payload),
        _ => Ok(None), // unknown hook agent: nothing to claim.
    };
    let Ok(Some(report)) = report else {
        return; // malformed or unmappable payload: nothing to report.
    };
    let Ok(socket) = query::configured_socket_path() else {
        return; // no readable configuration: the helper stays a no-op.
    };
    let _outcome = SessionReport::deliver(&socket, &report);
}

/// The pinned notify program argv for the Codex config (T4 posture
/// carried over from M55: the absolute, signed binary path, never a PATH
/// lookup).
#[must_use]
pub fn codex_notify_argv(braid_bin: &Path) -> Vec<String> {
    vec![
        braid_bin.display().to_string(),
        "agent".to_string(),
        "hook".to_string(),
        CODEX_AGENT.to_string(),
    ]
}

/// Whether the config's `notify` key already carries our argv. Codex stores
/// `notify` as an array of strings — the same shape `install_codex_config`
/// writes — so idempotency compares that shape directly.
fn notify_is_ours(document: &toml_edit::DocumentMut, argv: &[String]) -> bool {
    document
        .get("notify")
        .and_then(|item| item.as_array())
        .is_some_and(|array| {
            let row: Vec<String> = array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect();
            row == argv
        })
}

/// Whether the config's `notify` key exists with a foreign program.
fn notify_is_foreign(document: &toml_edit::DocumentMut, argv: &[String]) -> bool {
    document.get("notify").is_some() && !notify_is_ours(document, argv)
}

/// The report of one `braid integrate codex-cli` run.
#[derive(Debug, Clone)]
pub struct CodexReport {
    /// `true` when the `notify` key was set by this run.
    pub installed: bool,
    /// The backup file holding the pre-install config, when one was written.
    pub backup: Option<PathBuf>,
    /// `true` when install refused because a foreign `notify` exists.
    pub conflict: bool,
}

/// The default Codex config path (`~/.codex/config.toml`).
///
/// # Errors
///
/// Returns an error when the home directory cannot be resolved.
pub fn default_codex_config_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("resolving the home directory")?;
    Ok(home.join(".codex").join("config.toml"))
}

/// M56 T1 — installs the Codex CLI integration: sets `notify` in the user's
/// `~/.codex/config.toml` through `toml_edit` (formatting preserved), backs
/// up the original once, and is idempotent. A foreign `notify` program is
/// never overwritten (`conflict: true`).
///
/// # Errors
///
/// Returns an error when the file is unparseable or a write fails.
pub fn install_codex_config(config: &Path, braid_bin: &Path) -> Result<CodexReport> {
    let argv = codex_notify_argv(braid_bin);
    let raw = match std::fs::read(config) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err).with_context(|| format!("reading {}", config.display())),
    };
    let raw = String::from_utf8(raw).with_context(|| format!("decoding {}", config.display()))?;
    let mut document = raw
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("parsing {}", config.display()))?;
    if notify_is_ours(&document, &argv) {
        return Ok(CodexReport {
            installed: false,
            backup: None,
            conflict: false,
        });
    }
    if notify_is_foreign(&document, &argv) {
        return Ok(CodexReport {
            installed: false,
            backup: None,
            conflict: true,
        });
    }
    let backup_path = backup_for(config);
    let backup = if backup_path.exists() {
        backup_path
    } else {
        std::fs::write(&backup_path, &raw)
            .with_context(|| format!("writing the backup {}", backup_path.display()))?;
        backup_path
    };
    let mut array = toml_edit::Array::default();
    for entry in &argv {
        array.push(entry.as_str());
    }
    document.insert("notify", toml_edit::value(array));
    std::fs::write(config, document.to_string())
        .with_context(|| format!("writing {}", config.display()))?;
    Ok(CodexReport {
        installed: true,
        backup: Some(backup),
        conflict: false,
    })
}

/// M56 T1 — removes the Codex integration: restores the backup
/// byte-for-byte when it exists, otherwise strips our `notify` key in
/// place (a foreign key always survives).
///
/// # Errors
///
/// Returns an error when the backup or the config write fails.
pub fn uninstall_codex_config(config: &Path) -> Result<bool> {
    let backup_path = backup_for(config);
    if backup_path.exists() {
        let original = std::fs::read(&backup_path)
            .with_context(|| format!("reading {}", backup_path.display()))?;
        std::fs::write(config, &original)
            .with_context(|| format!("restoring {}", config.display()))?;
        return Ok(true);
    }
    let Ok(raw) = std::fs::read(config) else {
        return Ok(false);
    };
    let raw = String::from_utf8(raw).with_context(|| format!("decoding {}", config.display()))?;
    let mut document = raw
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("parsing {}", config.display()))?;
    let argv: Vec<String> = std::env::current_exe()
        .map_or_else(|_err| Vec::new(), |braid_bin| codex_notify_argv(&braid_bin));
    if !argv.is_empty() && notify_is_ours(&document, &argv) {
        document.remove("notify");
        std::fs::write(config, document.to_string())
            .with_context(|| format!("writing {}", config.display()))?;
    }
    Ok(false)
}

/// M56 T1 — the diff preview: the `notify` argv install would set; empty
/// when already present; the conflict note when a foreign program exists.
///
/// # Errors
///
/// Returns an error when the file is unparseable.
pub fn preview_codex_config(config: &Path, braid_bin: &Path) -> Result<String> {
    let argv = codex_notify_argv(braid_bin);
    let raw = std::fs::read_to_string(config).unwrap_or_default();
    let document = raw
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("parsing {}", config.display()))?;
    if notify_is_ours(&document, &argv) {
        return Ok(String::new());
    }
    if notify_is_foreign(&document, &argv) {
        return Ok(format!(
            "! notify is already set to a foreign program: {}",
            document.get("notify").map_or_default(ToString::to_string)
        ));
    }
    Ok(format!("+ notify = [{}]", argv.join(", ")))
}

/// The wrapper guidance for agents without a documented hook mechanism
/// (Gemini CLI, aider, goose): the uniform `braid run` command (T2).
#[must_use]
pub fn wrapper_guidance(agent: &str) -> String {
    let locale = run_locale();
    rust_i18n::t!("cli.integrate.wrapper", locale = locale, agent = agent).to_string()
}

/// Maps the clap value enum onto the hook agent id.
#[must_use]
pub fn hook_agent_id(agent: HookAgentArg) -> &'static str {
    match agent {
        HookAgentArg::ClaudeCode => crate::claude_hooks::CLAUDE_CODE_AGENT,
        HookAgentArg::CodexCli => CODEX_AGENT,
    }
}

/// The backup path for an integration file.
pub(crate) fn backup_for(file: &Path) -> PathBuf {
    let mut name = file.file_name().map_or_else(
        || "settings.json".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.push_str(BACKUP_SUFFIX);
    file.parent().unwrap_or(Path::new(".")).join(name)
}

// Re-exports keep the `braid_cli::cli_agents` API stable across the M1 A3
// split (the `braid integrate` executors live in the sibling module).
pub use crate::cli_agents_integrate::{
    OpencodeReport, default_opencode_plugin_path, install_opencode_plugin, opencode_plugin_source,
    run_codex_integrate, run_opencode_integrate, uninstall_opencode_plugin,
};
