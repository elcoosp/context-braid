//! Mechanical M1 A3 split: the subcommand dispatch and its `run_*` arms
//! moved verbatim out of `cli.rs` so both files stay under the 600-line
//! source budget (`braid-model/tests/source_file_budget.rs`). The public
//! API is unchanged: `cli.rs` re-imports [`dispatch`] from here.

use crate::cli::{
    AgentCommand, Cli, CliError, Command, CompletionShellArg, IntegrateCommand, ReposCommand,
    SocketOverride,
};
use crate::completions;
use crate::query::{self, Output};
use anyhow::{Result, anyhow};
use std::path::PathBuf;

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
            branch,
            focused,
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
                branch: branch.as_deref(),
                focused: *focused,
            },
        ),
        // M58 T1: the bridge drives one ACP turn; the agent id falls back
        // to the documented default so the cockpit reads a stable identity.
        AgentCommand::AcPBridge {
            agent,
            repo,
            cwd,
            command,
        } => {
            let turns = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| CliError::Operation(anyhow::anyhow!(err)))?
                .block_on(crate::acp_bridge::run_bridge(
                    crate::acp_bridge::BridgeConfig {
                        agent_id: agent.clone().unwrap_or_else(|| "acp-agent".to_string()),
                        repo: repo.clone(),
                        cwd: cwd.clone(),
                        socket: socket.to_path_buf(),
                        command: command.clone(),
                    },
                ))
                .map_err(CliError::Operation)?;
            match turns.session_id {
                Some(session) => println!(
                    "acp turn complete: session {session}, {} report(s) delivered",
                    turns.reports
                ),
                None => println!("acp turn complete: the agent answered no session"),
            }
            Ok(())
        }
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
        // M184 T1: the zsh/fish/bash prompt-hook block (backup/uninstall).
        IntegrateCommand::Shell { shell, action, rc } => {
            crate::cli_shell::run_shell_integrate(*action, *shell, rc.as_deref())
                .map_err(CliError::Operation)
        }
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
    let Some(command) = &cli.command else {
        // v0.2.0 compatibility: bare `braid` starts the daemon.
        return run_daemon(false);
    };
    match command {
        Command::Status { json, socket } => {
            print_read(
                query::status,
                &surface_socket(socket, cli.socket.as_ref())?,
                if *json { Output::Json } else { Output::Human },
            )?;
        }
        Command::Repos {
            json,
            command,
            socket,
        } => {
            run_repos_command(
                *json,
                command.as_ref(),
                &surface_socket(socket, cli.socket.as_ref())?,
            )?;
        }
        Command::Sessions { json, socket } => {
            print_read(
                query::sessions,
                &surface_socket(socket, cli.socket.as_ref())?,
                if *json { Output::Json } else { Output::Human },
            )?;
        }
        Command::Focus { target, socket } => {
            query::focus(&surface_socket(socket, cli.socket.as_ref())?, target)?;
        }
        Command::Open {
            repo,
            editor,
            terminal,
            socket,
        } => {
            query::open(
                &surface_socket(socket, cli.socket.as_ref())?,
                repo,
                *editor,
                *terminal,
            )?;
        }
        Command::Mute {
            repo,
            duration_ms,
            socket,
        } => {
            run_mute_command(
                &surface_socket(socket, cli.socket.as_ref())?,
                repo,
                *duration_ms,
            )?;
        }
        Command::Unmute { repo, socket } => {
            run_unmute_command(&surface_socket(socket, cli.socket.as_ref())?, repo)?;
        }
        Command::JumpAlert { socket } => {
            query::jump_alert(&surface_socket(socket, cli.socket.as_ref())?)?;
        }
        Command::Cycle { repo, socket } => {
            query::cycle(
                &surface_socket(socket, cli.socket.as_ref())?,
                repo.as_deref(),
            )?;
        }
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
        Command::Git { args } => {
            delegated(crate::cli_git::run_git_command, args)?;
        }
        Command::CommitMsg { args } => {
            delegated(crate::cli_commit_msg::run_commit_msg_command, args)?;
        }
        Command::Artifacts { args } => {
            delegated(crate::cli_artifacts::run_artifacts_command, args)?;
        }
        Command::Storage { args } => {
            delegated(crate::cli_storage::run_storage_command, args)?;
        }
        Command::Pack { args } => {
            delegated(crate::cli_pack::run_pack_command, args)?;
        }
        Command::Handoff { args } => {
            delegated(crate::cli_handoff::run_handoff_command, args)?;
        }
        Command::Notes { args } => {
            delegated(crate::cli_notes::run_notes_command, args)?;
        }
        Command::Standup { args } => {
            delegated(crate::cli_standup::run_standup_command, args)?;
        }
        Command::Prompts { args } => {
            delegated(crate::cli_prompts::run_prompts_command, args)?;
        }
        Command::Snapshot { args } => {
            delegated(crate::cli_snapshot::run_snapshot_command, args)?;
        }
        Command::Mcp { args } => {
            delegated(crate::mcp_server::run_mcp_command, args)?;
        }
        Command::Plugin { command } => {
            crate::plugin_cmd::dispatch(command.clone()).map_err(CliError::Operation)?;
        }
        Command::Registry { command } => {
            crate::registry_cmd::dispatch(command.clone()).map_err(CliError::Operation)?;
        }
        Command::Research { command } => {
            crate::research_cmd::dispatch(command.clone()).map_err(CliError::Operation)?;
        }
        Command::LocalApi { args } => {
            delegated(crate::local_api::run_local_api_command, args)?;
        }
        Command::Events { args } => {
            delegated(crate::cli_events::run_events_command, args)?;
        }
        Command::Remote { args } => {
            delegated(crate::cli_remote::run_remote_command, args)?;
        }
        Command::Drop { args } => {
            delegated(crate::cli_drop::run_drop_command, args)?;
        }
        Command::Stats { args } => {
            delegated(braid_daemon::metrics::stats::run_stats_command, args)?;
        }
        Command::Doctor { args } => {
            delegated(braid_daemon::doctor::run_cli_command, args)?;
        }
        Command::Db { args } => delegated(braid_store::cli::run_db_command, args)?,
        Command::Update { args } => {
            crate::installer::update::run_update_command(args).map_err(CliError::Operation)?;
        }
        Command::Auth { command } => {
            crate::cli_auth::run_auth_command(command).map_err(CliError::Operation)?;
        }
        Command::Agent { command, socket } => {
            run_agent_command(command, &surface_socket(socket, cli.socket.as_ref())?)?;
        }
        // M184 T1/T3: the prompt-hook report entry — best-effort, silent.
        Command::Report {
            phase,
            cwd,
            branch,
            duration,
            exit,
            focused,
            socket,
        } => {
            let phase_str = match phase {
                crate::cli_args::ShellPhaseArg::Preexec => "preexec",
                crate::cli_args::ShellPhaseArg::Precmd => "precmd",
            };
            let params = crate::cli_shell::parse_report_params(
                phase_str,
                cwd.as_deref(),
                branch.as_deref(),
                duration.as_deref(),
                exit.as_deref(),
                focused.as_deref(),
            );
            let socket = surface_socket(socket, cli.socket.as_ref())?;
            crate::cli_shell::run_shell_report(Some(&socket), &params)
                .map_err(CliError::Operation)?;
        }
        Command::Run {
            command,
            worktree,
            socket,
        } => {
            let code = crate::cli_agents::run_wrapped(
                command,
                &surface_socket(socket, cli.socket.as_ref())?,
                *worktree,
            )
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
        Command::Daemon {
            debug_unsafe,
            command,
        } => match command {
            None => run_daemon(*debug_unsafe)?,
            Some(crate::cli::DaemonVerb::Quit) => run_daemon_quit()?,
        },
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

/// Resolves the effective socket for a daemon-facing arm (M129 U-004): the
/// surface's own `--socket` wins over the top-level pre-subcommand spelling,
/// and with neither present the configured socket is used.
fn surface_socket(surface: &SocketOverride, top: Option<&PathBuf>) -> Result<PathBuf, CliError> {
    surface.path.as_ref().or(top).cloned().map_or_else(
        || query::configured_socket_path().map_err(CliError::Operation),
        Ok,
    )
}

/// Runs one socket-backed read command with the resolved socket and prints
/// its output (the `--json`/human split of M19 T2).
/// The `braid repos [list|add|remove]` dispatch (M66 T3): the list arm
/// keeps the `--json`/human split; the pin arms print the daemon's answer.
fn run_repos_command(
    json: bool,
    command: Option<&ReposCommand>,
    socket: &std::path::Path,
) -> Result<(), CliError> {
    match command {
        None => {
            print_read(
                query::repos,
                socket,
                if json { Output::Json } else { Output::Human },
            )?;
        }
        Some(ReposCommand::Add { path }) => {
            println!("{}", repos_add(socket, path)?);
        }
        Some(ReposCommand::Remove { path }) => {
            println!("{}", repos_remove(socket, path)?);
        }
    }
    Ok(())
}

/// `braid repos add <path>` — pin a repository (M66 T3); prints the
/// canonical entry the daemon accepted.
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable or the
/// path is not a trackable repository (coded `E3001`).
pub fn repos_add(socket: &std::path::Path, path: &str) -> Result<String, CliError> {
    let mut client = query::DaemonClient::connect(socket).map_err(CliError::Operation)?;
    let result = client.repo_add(path).map_err(CliError::Operation)?;
    Ok(format!("pinned {} ({})", result.path, result.repo_name))
}

/// `braid repos remove <path>` — unpin a repository (M66 T3).
///
/// # Errors
///
/// Returns [`CliError::Operation`] when the daemon is unreachable.
pub fn repos_remove(socket: &std::path::Path, path: &str) -> Result<String, CliError> {
    let mut client = query::DaemonClient::connect(socket).map_err(CliError::Operation)?;
    let result = client.repo_remove(path).map_err(CliError::Operation)?;
    Ok(if result.removed {
        format!("unpinned {path}")
    } else {
        format!("{path} was not pinned")
    })
}

fn print_read(
    command: impl Fn(&std::path::Path, Output) -> Result<String, CliError>,
    socket: &std::path::Path,
    output: Output,
) -> Result<(), CliError> {
    println!("{}", command(socket, output)?);
    Ok(())
}

/// Runs one pass-through subcommand whose flags stay owned by its existing
/// parser (one source of truth for those surfaces).
fn delegated(command: impl Fn(&[String]) -> Result<()>, args: &[String]) -> Result<(), CliError> {
    command(args).map_err(CliError::Operation)
}

/// The daemon entry (M15 T2: `--debug-unsafe` is the redaction bypass).
/// M91 T4: ``braid daemon quit`` — send the one-word ``quit_daemon`` v1
/// message over the daemon socket and read the ack. The daemon drains
/// asynchronously (the ack fires before the teardown), so the command
/// never waits on the shutdown itself; the launchd supervisor (or the app
/// that unregistered the login item first) observes a clean exit.
fn run_daemon_quit() -> Result<(), CliError> {
    let op = CliError::Operation;
    let sock = query::configured_socket_path().map_err(op)?;
    if !sock.exists() {
        return Err(op(anyhow::anyhow!(
            "no daemon is running (socket {} missing)",
            sock.display()
        )));
    }
    let mut stream = std::os::unix::net::UnixStream::connect(&sock)
        .map_err(|err| op(anyhow::anyhow!("connecting to {}: {err}", sock.display())))?;
    std::io::Write::write_all(&mut stream, b"{\"type\":\"quit_daemon\"}\n")
        .map_err(|err| op(anyhow::anyhow!("sending quit_daemon: {err}")))?;
    let mut reader = std::io::BufReader::new(stream);
    let mut reply = String::new();
    std::io::BufRead::read_line(&mut reader, &mut reply)
        .map_err(|err| op(anyhow::anyhow!("reading the quit ack: {err}")))?;
    if !reply.contains("\"ack\"") {
        return Err(op(anyhow::anyhow!("the daemon refused the quit: {reply}")));
    }
    println!("ContextBraid daemon draining (config persisted; socket removed)");
    Ok(())
}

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
            ..braid_platform::NotificationPayload::default()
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
