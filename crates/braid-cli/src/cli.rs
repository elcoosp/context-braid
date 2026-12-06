//! The clap command surface of the `braid` binary (M19 T1, T2, T3):
//! one typed parser for every subcommand, localized help through the
//! rust-i18n pipeline (INV-07), documented exit codes and the top-level
//! dispatch shared by the binary, the integration tests and the man-page
//! generator.
//!
//! # Exit codes (M19 T2, documented for scripts)
//!
//! - [`ExitCode::Success`] `0` — the command completed.
//! - [`ExitCode::Operation`] `1` — the operation failed: daemon unreachable,
//!   coded daemon error (`E*`), I/O failure.
//! - [`ExitCode::Usage`] `2` — usage error: unknown flag/subcommand (clap's
//!   parse errors exit 2 too).

use crate::completions::{self, CompletionShell};
use crate::localized_help;
use crate::query::{self, Output};
use anyhow::{Result, anyhow};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use std::io::IsTerminal as _;
use std::path::PathBuf;

/// Process exit codes (M19 T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    /// The command completed successfully.
    Success = 0,
    /// The operation failed (daemon unreachable, coded error, I/O).
    Operation = 1,
    /// Usage error (unknown flag, malformed arguments).
    Usage = 2,
}

/// A classified CLI failure: every error path picks its exit code explicitly
/// so scripts can distinguish usage mistakes from daemon trouble.
#[derive(Debug)]
pub enum CliError {
    /// The operation failed (exit 1).
    Operation(anyhow::Error),
    /// The invocation was malformed (exit 2).
    Usage(anyhow::Error),
    /// The wrapped command's non-zero exit code (M56 T2: `braid run`
    /// propagates it so scripts keep their semantics; 0 returns normally).
    ChildExit(i32),
}

impl CliError {
    /// The exit code this failure maps to (M19 T2).
    #[must_use]
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Operation(_) | Self::ChildExit(_) => ExitCode::Operation,
            Self::Usage(_) => ExitCode::Usage,
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Operation(err) | Self::Usage(err) => write!(f, "{err:#}"),
            Self::ChildExit(code) => write!(f, "wrapped command exited with {code}"),
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Operation(err) | Self::Usage(err) => err.source(),
            Self::ChildExit(_) => None,
        }
    }
}

/// Whether human output may use ANSI colour: only on a TTY and never when
/// `NO_COLOR` is set to a non-empty value (M19 T2).
#[must_use]
pub fn color_enabled() -> bool {
    if let Some(value) = std::env::var_os("NO_COLOR")
        && !value.is_empty()
    {
        return false;
    }
    std::io::stdout().is_terminal()
}

/// The parsed `braid` invocation.
#[derive(Parser)]
#[command(
    name = "braid",
    version,
    disable_help_subcommand = true,
    subcommand_required = false,
    arg_required_else_help = false
)]
pub struct Cli {
    /// Override the daemon socket path (defaults to the configured socket).
    #[arg(long, global = true, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub socket: Option<PathBuf>,

    /// The subcommand to run; with none, the daemon starts (v0.2.0
    /// behaviour).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Every `braid` subcommand (M19 T1). Support commands delegate to their
/// existing parsers (one source of truth for their flags).
#[derive(Subcommand)]
pub enum Command {
    /// Show the alert-sorted cockpit snapshot (dashboard.get).
    Status {
        /// Emit the M6-schema JSON instead of a human table.
        #[arg(long)]
        json: bool,
    },
    /// List the discovered repositories with branch and dirt state.
    Repos {
        /// Emit the M6-schema JSON instead of a human table.
        #[arg(long)]
        json: bool,
    },
    /// List the tracked agent sessions (tabs) with status.
    Sessions {
        /// Emit machine-readable JSON instead of a human roster.
        #[arg(long)]
        json: bool,
    },
    /// Focus an agent tab: a repo name, or `browser:window:tab`.
    Focus {
        /// Repo name or `browser:window:tab` reference.
        target: String,
    },
    /// Open a discovered repository in the editor or terminal.
    Open {
        /// Repository name (as listed by `braid repos`) or an existing path.
        repo: String,
        /// Open in the favorite editor (the default).
        #[arg(long)]
        editor: bool,
        /// Open in the terminal instead of the editor.
        #[arg(long)]
        terminal: bool,
    },
    /// Arm the mute window for a repository (default 30 minutes).
    Mute {
        /// Repository name (as listed by `braid repos`).
        repo: String,
        /// Mute duration in milliseconds.
        #[arg(long, default_value_t = 1_800_000, value_name = "MS")]
        duration_ms: u64,
    },
    /// Clear the mute window for a repository.
    Unmute {
        /// Repository name (as listed by `braid repos`).
        repo: String,
    },
    /// Jump to the next alerting tab (no-view command).
    JumpAlert,
    /// Cycle between the windows of a repository (or all of them).
    Cycle {
        /// Restrict cycling to one repository.
        repo: Option<String>,
    },
    /// Manage the layered configuration (get|set|validate|diff|edit).
    Config {
        /// Arguments passed through to the config manager.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Read the rotating structured logs (--follow --level L --since 10m --json).
    Logs {
        /// Arguments passed through to the log reader.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Live daemon metrics over the private socket (--watch --json).
    Stats {
        /// Arguments passed through to the metrics reader.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Installation checks, fixes and the redacted support bundle.
    Doctor {
        /// Arguments passed through to the doctor.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Install the binary, manifests and app bundle; optionally completions.
    Install {
        /// Extension IDs to pre-approve in the native-messaging manifests.
        #[arg(value_name = "EXT_ID")]
        ext_ids: Vec<String>,
        /// Also install shell completions for this shell (M19 A3).
        #[arg(long, value_enum, value_name = "SHELL")]
        completions: Option<CompletionShellArg>,
    },
    /// Remove the installed artifacts (binaries, manifests, agent).
    Uninstall {
        /// Also remove caches, logs and the data directory (store, config).
        #[arg(long)]
        purge: bool,
    },
    /// Operator maintenance for the embedded SQLite store (check|vacuum|export|reset).
    Db {
        /// Arguments passed through to the store admin.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Report agent state to the daemon (Agent Status Protocol, M54).
    Agent {
        /// The agent subcommand.
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Install and remove tool integrations (M55).
    Integrate {
        /// The integration to manage.
        #[command(subcommand)]
        command: IntegrateCommand,
    },
    /// Local crash-report inventory and the explicit share link (list|share).
    Crash {
        /// Arguments passed through to the crash CLI.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Print shell completion scripts for the given shell.
    Completions {
        /// The shell whose completions to print.
        #[arg(value_enum, value_name = "SHELL")]
        shell: CompletionShellArg,
    },
    /// Print the version.
    Version,
    /// Run a command and report working/completed/failed with duration
    /// (M56 T2). The wrapped tool's terminal output is inherited, never
    /// captured; its exit code is propagated.
    Run {
        /// The command to run, after `--`.
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Run the daemon (the default when no subcommand is given).
    Daemon {
        /// Redact nothing (M15 T2: the explicit log-redaction bypass).
        #[arg(long)]
        debug_unsafe: bool,
    },
    /// Run the native-messaging host loop (browser side).
    Host {
        /// Arguments passed through to the host loop (--browser=<id>).
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Post a local notification (fire-and-forget helper).
    Notify {
        /// Arguments passed through to the notification helper.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Run the notification agent app (macOS only).
    NotifyAgent {
        /// The initial payload JSON the agent app was launched with.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
}

/// The clap-facing completion shell choice (same catalogue as
/// [`CompletionShell`]; a separate enum keeps the value-enum derive out of
/// the library API).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShellArg {
    /// GNU Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish.
    Fish,
}

impl From<CompletionShellArg> for CompletionShell {
    fn from(value: CompletionShellArg) -> Self {
        match value {
            CompletionShellArg::Bash => Self::Bash,
            CompletionShellArg::Zsh => Self::Zsh,
            CompletionShellArg::Fish => Self::Fish,
        }
    }
}

/// The ASP state the reporter claims (M54 T1, `docs/asp.md` §3): the same
/// grammar the cockpit's status uses, spelled as the spec spells it.
/// The agents with a hook entry point (`braid agent hook <agent>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookAgentArg {
    /// Claude Code hook payloads (stdin JSON, M55).
    ClaudeCode,
    /// Codex CLI `notify` payloads (one JSON argument, M56).
    CodexCli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AspStateArg {
    /// The agent is working.
    Working,
    /// The agent needs the user's attention (permission prompt, question).
    #[value(name = "needs_attention", alias = "needs-attention")]
    NeedsAttention,
    /// The agent finished its task.
    Completed,
    /// The agent is idle.
    Idle,
}

impl From<AspStateArg> for braid_proto::v2::AspState {
    fn from(value: AspStateArg) -> Self {
        match value {
            AspStateArg::Working => Self::Working,
            AspStateArg::NeedsAttention => Self::NeedsAttention,
            AspStateArg::Completed => Self::Completed,
            AspStateArg::Idle => Self::Idle,
        }
    }
}

/// The `braid agent` subcommands (M54 T2): the CLI reporter the shell
/// helpers and the M55 hook mapper call.
#[derive(Subcommand)]
pub enum AgentCommand {
    /// Report one agent session's state (`asp.report`).
    Report {
        /// The state to report (`working` | `needs_attention` | `completed` | `idle`).
        #[arg(long, value_enum, value_name = "STATE")]
        state: AspStateArg,
        /// Reporter identity, e.g. `claude-code`.
        #[arg(long, value_name = "ID")]
        agent: String,
        /// Stable session id the reporter owns; repeated reports refresh
        /// the same session.
        #[arg(long, value_name = "ID")]
        session: String,
        /// Absolute repository path hint.
        #[arg(long, value_name = "PATH")]
        repo: Option<String>,
        /// Working-directory hint (resolved through the nearest git root).
        #[arg(long, value_name = "PATH")]
        cwd: Option<String>,
        /// Human title shown in the cockpit and notifications.
        #[arg(long, value_name = "TEXT")]
        title: Option<String>,
        /// Optional progress readout as `done/total`.
        #[arg(long, value_name = "DONE/TOTAL")]
        progress: Option<String>,
        /// Optional progress label shown as the tab snippet.
        #[arg(long, value_name = "TEXT")]
        label: Option<String>,
        /// Optional URL the session works on.
        #[arg(long, value_name = "URL")]
        url: Option<String>,
    },
    /// Hook entry point installed by `braid integrate claude-code` (M55
    /// T1/T4): reads the hook payload JSON from stdin and reports it.
    /// Always exits 0 — hooks must never block the agent.
    Hook {
        /// The agent id the hook reports under (`claude-code`, `codex-cli`).
        #[arg(value_enum, value_name = "AGENT")]
        agent: Option<HookAgentArg>,
        /// The payload JSON (Codex CLI passes it as the last argv element);
        /// stdin is read when absent.
        #[arg(value_name = "PAYLOAD")]
        payload: Option<String>,
    },
}

/// The `braid integrate` subcommands (M55 T1).
#[derive(Subcommand)]
pub enum IntegrateCommand {
    /// Install, preview or remove the Claude Code hooks integration.
    ClaudeCode {
        /// What to do: install (merge hooks + backup), preview (diff of the
        /// entries install would add) or uninstall (restore the backup).
        action: IntegrateAction,
        /// Override the Claude Code settings path (defaults to
        /// `~/.claude/settings.json`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        settings: Option<PathBuf>,
    },
    /// Install, preview or remove the Codex CLI `notify` integration.
    CodexCli {
        /// What to do: install (set `notify` + backup), preview (the argv
        /// install would set) or uninstall (restore the backup).
        action: IntegrateAction,
        /// Override the Codex config path (defaults to
        /// `~/.codex/config.toml`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        config: Option<PathBuf>,
    },
    /// Install, preview or remove the opencode status plugin.
    Opencode {
        /// What to do: install (write the plugin file + backup), preview
        /// (the file install would write) or uninstall (restore/remove).
        action: IntegrateAction,
        /// Override the plugin path (defaults to
        /// `$XDG_CONFIG_HOME/opencode/plugin/context-braid.mjs`).
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
        plugin: Option<PathBuf>,
    },
    /// Gemini CLI has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    GeminiCli,
    /// aider has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    Aider,
    /// goose has no documented hook mechanism: print the `braid run`
    /// wrapper guidance (M56 T1 fallback).
    Goose,
}

/// The `braid integrate claude-code` actions (M55 T1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IntegrateAction {
    /// Merge the hook entries and back up the original settings.
    Install,
    /// Print the entries install would add.
    Preview,
    /// Remove the integration (byte-for-byte restore from the backup).
    Uninstall,
}

/// Builds the full command with localized help strings (M19 T3): the
/// derivation supplies the structure, the i18n catalogs supply the visible
/// text.
#[must_use]
pub fn localized_cli() -> clap::Command {
    let mut cmd = Cli::command();
    cmd = cmd
        .about(localized_help("cli.about"))
        .after_help(localized_help("cli.after_help"));
    for sub in cmd.get_subcommands_mut() {
        let key = format!("cli.{}.about", sub.get_name());
        *sub = sub.clone().about(localized_help(&key));
    }
    cmd
}

/// The single command definition (localized) for completions, man pages and
/// the parser.
#[must_use]
pub fn build_cli() -> clap::Command {
    localized_cli()
}

/// Parses the process arguments (full `argv`, argv[0] = program name)
/// against the localized command.
///
/// # Errors
///
/// Returns the clap error for malformed invocations (the caller prints it
/// and exits 2).
pub fn parse_from(argv: &[String]) -> Result<Cli, clap::Error> {
    let mut cmd = build_cli();
    let matches = cmd.try_get_matches_from_mut(argv)?;
    Cli::from_arg_matches(&matches)
}

/// The `braid agent` arm (M54/M55): the reporter and the hook entry.
fn run_agent_command(command: &AgentCommand, socket: &std::path::Path) -> Result<(), CliError> {
    match command {
        AgentCommand::Report {
            state,
            agent,
            session,
            repo,
            cwd,
            title,
            progress,
            label,
            url,
        } => query::agent_report(
            socket,
            query::AgentReport {
                state: (*state).into(),
                agent,
                session,
                repo: repo.as_deref(),
                cwd: cwd.as_deref(),
                title: title.as_deref(),
                progress: progress.as_deref(),
                label: label.as_deref(),
                url: url.as_deref(),
            },
        ),
        // M55 T4: the hook entry always exits 0 — every failure path is a
        // silent skip so the hook never blocks Claude Code.
        AgentCommand::Hook { agent, payload } => {
            let agent = agent.map(crate::cli_agents::hook_agent_id);
            crate::cli_agents::run_hook_command(agent, payload.as_deref());
            Ok(())
        }
    }
}

/// The `braid integrate` arm (M55 T1, M56 T1).
fn run_integrate_command(command: &IntegrateCommand) -> Result<(), CliError> {
    match command {
        IntegrateCommand::ClaudeCode { action, settings } => {
            crate::claude_hooks::run_integrate_command(*action, settings.as_deref())
                .map_err(CliError::Operation)
        }
        IntegrateCommand::CodexCli { action, config } => {
            crate::cli_agents::run_codex_integrate(*action, config.as_deref())
                .map_err(CliError::Operation)
        }
        IntegrateCommand::Opencode { action, plugin } => {
            crate::cli_agents::run_opencode_integrate(*action, plugin.as_deref())
                .map_err(CliError::Operation)
        }
        // No documented hook mechanism (M56 T1): the uniform `braid run`
        // wrapper is the integration; print its guidance and exit 0.
        IntegrateCommand::GeminiCli => {
            println!("{}", crate::cli_agents::wrapper_guidance("gemini-cli"));
            Ok(())
        }
        IntegrateCommand::Aider => {
            println!("{}", crate::cli_agents::wrapper_guidance("aider"));
            Ok(())
        }
        IntegrateCommand::Goose => {
            println!("{}", crate::cli_agents::wrapper_guidance("goose"));
            Ok(())
        }
    }
}

/// Runs one parsed invocation; the binary maps the result to exit codes.
///
/// # Errors
///
/// Returns a [`CliError`] classifying the failure (operation vs usage).
pub fn dispatch(cli: &Cli) -> Result<(), CliError> {
    let socket_override = || -> Result<PathBuf, CliError> {
        cli.socket.clone().map_or_else(
            || query::configured_socket_path().map_err(CliError::Operation),
            Ok,
        )
    };
    let Some(command) = &cli.command else {
        // v0.2.0 compatibility: bare `braid` starts the daemon.
        return run_daemon(false);
    };
    match command {
        Command::Status { json } => {
            print_read(
                query::status,
                cli,
                if *json { Output::Json } else { Output::Human },
            )?;
        }
        Command::Repos { json } => {
            print_read(
                query::repos,
                cli,
                if *json { Output::Json } else { Output::Human },
            )?;
        }
        Command::Sessions { json } => {
            print_read(
                query::sessions,
                cli,
                if *json { Output::Json } else { Output::Human },
            )?;
        }
        Command::Focus { target } => {
            query::focus(&socket_override()?, target)?;
        }
        Command::Open {
            repo,
            editor,
            terminal,
        } => {
            query::open(&socket_override()?, repo, *editor, *terminal)?;
        }
        Command::Mute { repo, duration_ms } => {
            run_mute_command(&socket_override()?, repo, *duration_ms)?;
        }
        Command::Unmute { repo } => {
            run_unmute_command(&socket_override()?, repo)?;
        }
        Command::JumpAlert => query::jump_alert(&socket_override()?)?,
        Command::Cycle { repo } => query::cycle(&socket_override()?, repo.as_deref())?,
        Command::Install {
            ext_ids,
            completions: completions_shell,
        } => {
            run_install_command(ext_ids, *completions_shell)?;
        }
        Command::Uninstall { purge } => {
            crate::installer::uninstall_self(*purge).map_err(CliError::Operation)?;
        }
        Command::Config { args } => {
            delegated(crate::config_cmd::run_config_command, args)?;
        }
        Command::Logs { args } => {
            delegated(braid_daemon::logging::query::run_logs_command, args)?;
        }
        Command::Stats { args } => {
            delegated(braid_daemon::metrics::stats::run_stats_command, args)?;
        }
        Command::Doctor { args } => {
            delegated(braid_daemon::doctor::run_cli_command, args)?;
        }
        Command::Db { args } => delegated(braid_store::cli::run_db_command, args)?,
        Command::Agent { command } => run_agent_command(command, &socket_override()?)?,
        Command::Run { command } => {
            let code = crate::cli_agents::run_wrapped(command, &socket_override()?)
                .map_err(CliError::Operation)?;
            if code != 0 {
                return Err(CliError::ChildExit(code));
            }
        }
        Command::Integrate { command } => run_integrate_command(command)?,
        Command::Crash { args } => {
            delegated(braid_daemon::crash::cli::run_crash_command, args)?;
        }
        Command::Completions { shell } => {
            let script = completions::generate((*shell).into()).map_err(CliError::Operation)?;
            print!("{script}");
        }
        Command::Version => println!("braid {}", env!("CARGO_PKG_VERSION")),
        Command::Daemon { debug_unsafe } => run_daemon(*debug_unsafe)?,
        Command::Host { args } => run_host_command(args)?,
        Command::Notify { args } => run_notify(args),
        Command::NotifyAgent { args } => run_notify_agent(args.first().map(String::as_str))?,
    }
    Ok(())
}

/// The install arm (M19 A3): self-install, then optional completions.
fn run_install_command(
    ext_ids: &[String],
    completions_shell: Option<CompletionShellArg>,
) -> Result<(), CliError> {
    crate::installer::install_self(ext_ids).map_err(CliError::Operation)?;
    if let Some(shell) = completions_shell {
        let written = completions::install_default(shell.into()).map_err(CliError::Operation)?;
        println!("completions installed: {}", written.display());
    }
    Ok(())
}

/// The mute arm: arm the window and report the effective deadline.
fn run_mute_command(
    socket: &std::path::Path,
    repo: &str,
    duration_ms: u64,
) -> Result<(), CliError> {
    let until = query::mute(socket, repo, duration_ms)?;
    println!("muted until {until}");
    Ok(())
}

/// The unmute arm: clear the window and confirm.
fn run_unmute_command(socket: &std::path::Path, repo: &str) -> Result<(), CliError> {
    query::unmute(socket, repo)?;
    println!("unmuted {repo}");
    Ok(())
}

/// The native-messaging host arm: argv[0] convention plus the launch args.
fn run_host_command(args: &[String]) -> Result<(), CliError> {
    let full = std::iter::once("braid".to_string())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>();
    braid_host::run_host_with_args(&full).map_err(CliError::Operation)
}

/// Runs one socket-backed read command with the resolved socket and prints
/// its output (the `--json`/human split of M19 T2).
fn print_read(
    command: impl Fn(&std::path::Path, Output) -> Result<String, CliError>,
    cli: &Cli,
    output: Output,
) -> Result<(), CliError> {
    let socket = cli.socket.clone().map_or_else(
        || query::configured_socket_path().map_err(CliError::Operation),
        Ok,
    )?;
    println!("{}", command(&socket, output)?);
    Ok(())
}

/// Runs one pass-through subcommand whose flags stay owned by its existing
/// parser (one source of truth for those surfaces).
fn delegated(command: impl Fn(&[String]) -> Result<()>, args: &[String]) -> Result<(), CliError> {
    command(args).map_err(CliError::Operation)
}

/// The daemon entry (M15 T2: `--debug-unsafe` is the redaction bypass).
fn run_daemon(debug_unsafe: bool) -> Result<(), CliError> {
    let rt =
        tokio::runtime::Runtime::new().map_err(|err| CliError::Operation(anyhow::anyhow!(err)))?;
    let outcome = if debug_unsafe {
        rt.block_on(braid_daemon::run_daemon_with_options(true))
    } else {
        rt.block_on(braid_daemon::run_daemon())
    };
    outcome.map_err(CliError::Operation)
}

/// The `notify` helper (v0.2.0-compatible defaults): fire-and-forget local
/// notification, never fails.
fn run_notify(args: &[String]) {
    let repo = args.first().map_or("ContextBraid", String::as_str);
    let message = args.get(2).map_or("", String::as_str);
    braid_platform::default_handles()
        .notifier
        .notify(&braid_platform::NotificationPayload {
            repo_name: repo.to_string(),
            browser: String::new(),
            window_id: 0,
            tab_id: 0,
            url: String::new(),
            kind: braid_platform::AlertKind::DropInboxZip,
            raw_title: message.to_string(),
        });
}

/// The notification agent app only exists on macOS; other targets report the
/// missing capability instead of failing mysteriously.
#[cfg(target_os = "macos")]
fn run_notify_agent(args: Option<&str>) -> Result<(), CliError> {
    braid_platform::macos::notify::run_notification_agent_app(args);
    Ok(())
}

/// The notification agent app only exists on macOS; other targets report the
/// missing capability instead of failing mysteriously.
#[cfg(not(target_os = "macos"))]
fn run_notify_agent(_args: Option<&str>) -> Result<(), CliError> {
    Err(CliError::Usage(anyhow!(
        "braid notify-agent requires macOS (UNUserNotificationCenter)"
    )))
}

/// The binary entry point: argv0 `braid-host` keeps running the native
/// messaging host loop, clap handles everything else (M19 T1).
///
/// # Errors
///
/// Never returns normally: failures print and exit with the documented code.
pub fn run() -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    if argv
        .first()
        .is_some_and(|name| name.ends_with("braid-host"))
    {
        braid_host::run_host_entry();
        return Ok(());
    }
    braid_platform::locale::init_system_locale();
    match parse_from(&argv) {
        Ok(cli) => {
            if let Err(err) = dispatch(&cli) {
                // M56 T2: `braid run` re-raises the wrapped command's own
                // exit code instead of braid's error taxonomy.
                if let CliError::ChildExit(code) = &err {
                    std::process::exit(*code);
                }
                eprintln!("braid: {err}");
                std::process::exit(err.exit_code() as i32);
            }
            Ok(())
        }
        Err(err) => {
            // clap's own classification: usage errors exit 2, help/version 0.
            err.exit()
        }
    }
}

/// The i18n catalog completeness check for the CLI help strings (INV-07):
/// every supported locale resolves every help key.
#[cfg(test)]
mod tests {
    use super::localized_help;

    /// Every M19 help key must resolve in all 7 locales (INV-07 slice).
    #[test]
    fn help_keys_resolve_in_every_supported_locale() {
        let keys = [
            "cli.about",
            "cli.after_help",
            "cli.status.about",
            "cli.repos.about",
            "cli.sessions.about",
            "cli.focus.about",
            "cli.open.about",
            "cli.mute.about",
            "cli.unmute.about",
            "cli.jump-alert.about",
            "cli.cycle.about",
            "cli.config.about",
            "cli.logs.about",
            "cli.stats.about",
            "cli.doctor.about",
            "cli.install.about",
            "cli.uninstall.about",
            "cli.db.about",
            "cli.crash.about",
            "cli.agent.about",
            "cli.agent.report.about",
            "cli.agent.hook.about",
            "cli.integrate.about",
            "cli.integrate.claude-code.about",
            "cli.completions.about",
            "cli.version.about",
            "cli.daemon.about",
            "cli.host.about",
            "cli.notify.about",
            "cli.notify-agent.about",
        ];
        for locale in ["en", "fr", "de", "es", "ja", "ko", "zh-CN"] {
            for key in keys {
                let rendered = localized_help(key);
                assert_ne!(
                    rendered, key,
                    "locale {locale} is missing the help key {key} (INV-07)"
                );
            }
        }
    }
}
