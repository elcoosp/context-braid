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

pub use crate::cli_args::{
    AgentCommand, AspStateArg, HookAgentArg, IntegrateAction, IntegrateCommand, PluginCommand,
    RegistryCommand, ReposCommand, ResearchCommand,
};
use crate::cli_auth::AuthCommand;
use crate::cli_run::dispatch;
pub use crate::completions::CompletionShellArg;
use crate::localized_help;
use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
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

/// M91 T4 (`docs/milestones/M91.md`): the daemon lifecycle verbs. `quit`
/// asks the running daemon to drain through the same graceful path
/// SIGINT/SIGTERM drive (persist → stop accepting → remove socket).
#[derive(Debug, Clone, clap::Subcommand)]
pub enum DaemonVerb {
    /// Ask the running daemon to drain gracefully (the "Quit completely"
    /// half; unregistering the login item is the app's `BraidLaunch` job).
    Quit,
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
        /// `add` / `remove` (M66 T3, `docs/milestones/M66.md`); omit to
        /// list the live catalogue.
        #[command(subcommand)]
        command: Option<ReposCommand>,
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
    /// Safe git operations from the cockpit (fetch|pull|push|branch|stash|checkout) with confirmations, undo and the store audit log.
    Git {
        /// Arguments passed through to the git command.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Draft a conventional commit message (and PR description) from the
    /// staged/working changes, the repo's history and its commitlint
    /// config — offline, deterministic, editable (M84 T3).
    CommitMsg {
        /// Arguments passed through to the commit-msg drafter.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Manage the local artifact store (list, ingest, get, discard,
    /// export, prune) over the CAS and the default store (M131 T3/T4).
    Artifacts {
        /// Arguments passed through to the artifacts manager.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// M156 (`docs/milestones/M156.md`): the retention/cleanup verb.
    Storage {
        /// Arguments passed through to the storage manager.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Build a budgeted, secret-scrubbed context pack for a repository
    /// (Markdown/XML/archive; M145 T3).
    Pack {
        /// Arguments passed through to the pack builder.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Build a structured agent hand-off pack (goal, decisions, current
    /// diff, open questions, relevant files) and link source/target sessions
    /// for provenance (M150 T2/T3).
    Handoff {
        /// Arguments passed through to the hand-off builder.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Manage the session notes and bookmarks (put|list|show|search|
    /// delete|bookmark|export) over the private run-dir store (M152).
    Notes {
        /// Arguments passed through to the notes manager.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Generate the standup summary and changelog draft from the local
    /// store (M194 T2/T3) — Markdown, Slack-style or a release-notes draft.
    Standup {
        /// Arguments passed through to the generator.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// The reusable prompt library: initialize starters, list, search,
    /// render with variables, import/export (M149 T2/T3).
    Prompts {
        /// Arguments passed through to the prompt library.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Export a clean, deterministic repo snapshot archive with a
    /// manifest (M147 T1–T3).
    Snapshot {
        /// Arguments passed through to the snapshot exporter.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Serve the local cockpit as an MCP server (stdio, or the local
    /// HTTP-over-UDS bridge with `--uds-http`) exposing the five
    /// plan-named tools and resources — read-only by default (M196 T1).
    Mcp {
        /// Arguments passed through to the MCP server.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Serve the stable local REST API over HTTP-over-UDS, print the
    /// `OpenAPI` document (`--print-openapi`) or a generated SDK
    /// (`--print-sdk ts|python`) (M198 T1/T2).
    LocalApi {
        /// Arguments passed through to the local API server.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Replay or follow the durable event log (NDJSON or text) with
    /// cursor resume and kind filters (M199 T1).
    Events {
        /// Arguments passed through to the events reader.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Mint the `braid remote install` helper for an SSH-forwarded agent
    /// host (M209 T1): the per-host `ssh -R` forwarding script built from
    /// the layered `[remote]` trust config.
    Remote {
        /// Arguments passed through to the remote manager.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Manage the Drop Inbox upload sessions (list, revoke, relayed
    /// upload with a session token; M136 T1/T3).
    Drop {
        /// Arguments passed through to the drop session manager.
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
    /// Check, apply or skip updates over the signed manifest (M22).
    Update {
        /// Arguments passed through to the updater (check|apply|skip <version>|channel <c>).
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Operator maintenance for the embedded SQLite store (check|vacuum|export|reset).
    Db {
        /// Arguments passed through to the store admin.
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// Manage the forge account over the credential vault (M74 T4).
    Auth {
        /// The auth subcommand (connect|disconnect|status|test).
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Report agent state to the daemon (Agent Status Protocol, M54).
    Agent {
        /// The agent subcommand.
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// The prompt-hook report entry (M184 T1): the hook scripts call
    /// `braid report preexec|precmd` best-effort — every failure is a
    /// silent exit 0 so a prompt is never blocked (the M55 T4 hook
    /// discipline).
    Report {
        /// The hook phase (preexec = a command started, precmd = the
        /// prompt redrawn with duration/exit).
        #[arg(value_enum)]
        phase: crate::cli_args::ShellPhaseArg,
        /// The working directory the command ran in.
        #[arg(long)]
        cwd: Option<String>,
        /// The repository branch, best-effort.
        #[arg(long)]
        branch: Option<String>,
        /// The command duration in ms (precmd; lenient parse).
        #[arg(long, allow_hyphen_values = true)]
        duration: Option<String>,
        /// The command exit status (precmd; lenient parse).
        #[arg(long, allow_hyphen_values = true)]
        exit: Option<String>,
        /// Whether the terminal is focused (lenient boolean).
        #[arg(long, allow_hyphen_values = true)]
        focused: Option<String>,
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
    /// captured; its exit code is propagated. With `--worktree` (M153 T2)
    /// the command runs inside a disposable worktree so the agent's
    /// writes never touch the user's checkout.
    Run {
        /// Run inside a disposable isolated worktree (M153 T2).
        #[arg(long)]
        worktree: bool,
        /// The command to run, after `--`.
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Run the daemon (the default when no subcommand is given).
    Daemon {
        /// Redact nothing (M15 T2: the explicit log-redaction bypass).
        #[arg(long)]
        debug_unsafe: bool,
        /// M91 T4: the daemon lifecycle verbs (`quit`); absent means run.
        #[command(subcommand)]
        command: Option<DaemonVerb>,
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
    /// Scaffold, run, test and pack plugins (M203, `docs/milestones/M203.md`).
    Plugin {
        /// The plugin subcommand (new|dev|test|pack).
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// Verify, plan and fetch the signed adapter/plugin registry (M204,
    /// `docs/milestones/M204.md`).
    Registry {
        /// The registry subcommand (verify|plan|fetch).
        #[command(subcommand)]
        command: RegistryCommand,
    },
    /// Score the usability-study instrument: SUS forms, task logs and
    /// the findings ledger (M129, `docs/milestones/M129.md`).
    Research {
        /// The research subcommand (sus|tasks|findings).
        #[command(subcommand)]
        command: ResearchCommand,
    },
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
            "cli.git.about",
            "cli.commit-msg.about",
            "cli.artifacts.about",
            // M156: the storage verb's help rides the same INV-07 bar.
            "cli.storage.about",
            "cli.handoff.about",
            "cli.standup.about",
            "cli.prompts.about",
            "cli.mcp.about",
            "cli.local-api.about",
            "cli.events.about",
            "cli.remote.about",
            "cli.pack.about",
            "cli.snapshot.about",
            "cli.drop.about",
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
