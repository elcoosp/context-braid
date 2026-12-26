//! The `braid` subcommand tree (M19 T1). Support commands delegate to
//! their existing parsers (one source of truth for their flags). Split out
//! of `cli.rs` (M129 slice 4: the per-surface socket policy grew the file
//! past the M1 A3 600-line budget, `braid-model/tests/source_file_budget.rs`);
//! `cli.rs` re-exports these types so every existing `crate::cli::…` path
//! keeps working.

use crate::cli::SocketOverride;
use crate::cli_args::{
    AgentCommand, IntegrateCommand, PluginCommand, RegistryCommand, ReposCommand, ResearchCommand,
};
use crate::cli_auth::AuthCommand;
use crate::completions::CompletionShellArg;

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
#[derive(clap::Subcommand)]
pub enum Command {
    /// Show the alert-sorted cockpit snapshot (dashboard.get).
    Status {
        /// Emit the M6-schema JSON instead of a human table.
        #[arg(long)]
        json: bool,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// List the tracked agent sessions (tabs) with status.
    Sessions {
        /// Emit machine-readable JSON instead of a human roster.
        #[arg(long)]
        json: bool,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// Focus an agent tab: a repo name, or `browser:window:tab`.
    Focus {
        /// Repo name or `browser:window:tab` reference.
        target: String,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// Arm the mute window for a repository (default 30 minutes).
    Mute {
        /// Repository name (as listed by `braid repos`).
        repo: String,
        /// Mute duration in milliseconds.
        #[arg(long, default_value_t = 1_800_000, value_name = "MS")]
        duration_ms: u64,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// Clear the mute window for a repository.
    Unmute {
        /// Repository name (as listed by `braid repos`).
        repo: String,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// Jump to the next alerting tab (no-view command).
    JumpAlert {
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
    },
    /// Cycle between the windows of a repository (or all of them).
    Cycle {
        /// Restrict cycling to one repository.
        repo: Option<String>,
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
        /// The daemon socket override (M129 U-004's per-surface policy).
        #[command(flatten)]
        socket: SocketOverride,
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
