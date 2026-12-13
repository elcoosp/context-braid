//! The M209 remote-host surface (`docs/milestones/M209.md` T1): the
//! `braid remote install` helper. The daemon's remote-reporter ingress
//! (`braid-daemon`'s `remote_ingress`) listens on `braid-remote.sock` next
//! to the daemon socket when `[remote].enabled` is set; a remote agent
//! publishes `asp.report` through it over `ssh -R`. This command mints the
//! per-host helper script the operator pastes on the remote machine — data
//! only, never executed here (INV-11: the script wires the host token into
//! the reporter invocation as a positional argument, not a shell
//! interpolation).
//!
//! Trust comes from the same layered config the daemon reads: a host absent
//! from `[remote].trusted_hosts` has no identity to mint (`E3003`), and a
//! disabled `[remote]` refuses with the ingress's coded `E2001` — a script
//! for a tunnel the daemon will never bind would be a lie about state
//! (INV-15).

use anyhow::{Context, Result};
use braid_model::config_v2::{RuntimeOverrides, load_layered_for_paths};
use braid_model::remote_host::{HostToken, RemoteHostId, remote_install_script};
use rust_i18n::t;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Runs one `braid remote …` command against the user's live configuration
/// (CLI entry).
///
/// # Errors
///
/// Returns an error for config-load failures, a disabled `[remote]`
/// (`E2001`), an untrusted host (`E3003`), or a usage mistake.
pub fn run_remote_command(args: &[String]) -> Result<()> {
    let user = braid_model::BraidConfig::config_path()?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    run_remote_command_for_paths(args, &user, &mut out)?;
    Ok(())
}

/// Runs one `braid remote …` command against an explicit user-config path
/// (CLI entry and tests) writing through `out`; returns the printed script.
///
/// # Errors
///
/// Same as [`run_remote_command`].
pub fn run_remote_command_for_paths(
    args: &[String],
    user_config: &Path,
    out: &mut dyn Write,
) -> Result<String> {
    match args.first().map(String::as_str) {
        Some("install") => {}
        _ => {
            return Err(anyhow::anyhow!("{}", t!("cli.remote.usage")));
        }
    }
    let Some(host) = args.get(1).map(String::as_str) else {
        return Err(anyhow::anyhow!("{}", t!("cli.remote.usage")));
    };
    install_host(user_config, host, out)
}

/// Mints and prints the `braid remote install` script for `host` (M209 T1).
fn install_host(user_config: &Path, host: &str, out: &mut dyn Write) -> Result<String> {
    let runtime = RuntimeOverrides::from_env();
    let report = load_layered_for_paths(None, user_config, &runtime)
        .context("loading the layered configuration")?;
    for error in report.errors() {
        // M14 A1: surface the same per-layer errors the daemon logs, then
        // continue on the effective (defaults-wins) view.
        eprintln!(
            "{}",
            t!("cli.remote.config_error", message = error.message.clone())
        );
    }
    let config = report.effective_config(&runtime);
    let remote = &config.remote;
    if !remote.enabled {
        return Err(anyhow::anyhow!("E2001: {}", t!("cli.remote.disabled")));
    }
    let Some(entry) = remote.trusted_hosts.get(host) else {
        return Err(anyhow::anyhow!(
            "E3003: {}",
            t!("cli.remote.unknown_host", host = host)
        ));
    };
    if entry.token.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "E3003: {}",
            t!("cli.remote.empty_token", host = host)
        ));
    }
    let remote_socket = remote_socket_path(&config.daemon.socket_path)?;
    let script = remote_install_script(
        &RemoteHostId::new(host),
        &remote_socket,
        &HostToken::new(&entry.token),
    );
    writeln!(
        out,
        "{}",
        t!(
            "cli.remote.script_header",
            host = host,
            socket = remote_socket.display().to_string()
        )
    )?;
    writeln!(out, "{script}")?;
    Ok(script)
}

/// Derives the forwarded-socket path the daemon binds (M209 T1): the daemon
/// listens on `braid-remote.sock` in the same directory as its v2 socket
/// (`braid-daemon` `server.rs`). An unset `daemon.socket_path` is a config
/// value failure — the script would forward a socket that does not exist.
fn remote_socket_path(socket_path: &str) -> Result<PathBuf> {
    let trimmed = socket_path.trim();
    if trimmed.is_empty() {
        return Err(anyhow::anyhow!("E3003: {}", t!("cli.remote.no_socket")));
    }
    Ok(PathBuf::from(trimmed).with_file_name("braid-remote.sock"))
}
