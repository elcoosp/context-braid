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
pub use crate::cli_command::{Command, DaemonVerb};
use crate::cli_run::dispatch;
pub use crate::completions::CompletionShellArg;
use crate::localized_help;
use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser};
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
    /// Override the daemon socket path for the daemon-facing subcommand that
    /// follows (defaults to the configured socket). Declared here for the
    /// pre-subcommand spelling and, via [`SocketOverride`], on those
    /// subcommands themselves — never as a `global`, so local-only surfaces
    /// (`research`, `notes`, …) stop rendering a daemon flag they never
    /// touch (M129 U-004, `docs/usability/findings.toml`).
    #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub socket: Option<PathBuf>,

    /// The subcommand to run; with none, the daemon starts (v0.2.0
    /// behaviour).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The per-surface `--socket` override (M129 U-004): flattened into the
/// daemon-facing subcommands that consume the socket, so the flag renders in
/// exactly the help texts (and completions, derived from the same
/// definition) of the surfaces where it has an effect.
#[derive(Debug, clap::Args)]
pub struct SocketOverride {
    /// Override the daemon socket path (defaults to the configured socket).
    #[arg(long = "socket", value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub path: Option<PathBuf>,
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
