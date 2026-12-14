//! M209 T1 (`docs/milestones/M209.md`) — the `braid remote install` helper:
//! "ASP over a forwarded Unix socket (`ssh -R`) with `braid remote install`
//! helper script; host identity and per-host trust; remote-to-local repo
//! mapping via configured aliases." The command reads the effective layered
//! config (`[remote]` + `[daemon]`), derives the forwarded socket path the
//! daemon binds (`braid-remote.sock` next to the daemon socket) and prints
//! the generated helper script — data the operator pastes, never executed
//! here. A disabled `[remote]` or an unknown host refuses with the coded
//! error the ingress uses, so the operator sees the same remedy.

use braid_cli::cli_remote::run_remote_command_for_paths;
use std::path::PathBuf;

fn config_toml(enabled: bool, host: &str) -> String {
    format!(
        "schema_version = 2\n\
         \n\
         [daemon]\n\
         socket_path = \"/tmp/braid-m209/braid.sock\"\n\
         \n\
         [remote]\n\
         enabled = {enabled}\n\
         \n\
         [remote.trusted_hosts.\"{host}\"]\n\
         repo_alias = \"monorepo\"\n\
         token = \"tok-buildbot\"\n"
    )
}

fn with_config(body: &str) -> std::io::Result<(tempfile::NamedTempFile, PathBuf)> {
    let file = tempfile::Builder::new()
        .prefix("braid-m209-config-")
        .suffix(".toml")
        .tempfile()?;
    std::fs::write(file.path(), body)?;
    let path = file.path().to_path_buf();
    Ok((file, path))
}

/// T1 (quoted above): a trusted host's install script forwards the daemon's
/// remote ASP socket over `ssh -R`, names the host, the forwarded socket and
/// the host token — so the remote reporter publishes through the trusted
/// tunnel with its per-host capability.
#[test]
fn install_prints_the_forwarding_script_for_a_trusted_host() -> std::io::Result<()> {
    let (_keep, path) = with_config(&config_toml(true, "buildbot.lab"))?;
    let mut out = Vec::new();
    let script = run_remote_command_for_paths(
        &["install".to_string(), "buildbot.lab".to_string()],
        &path,
        &mut out,
    )
    .expect("a trusted host installs");
    assert!(script.contains("ssh -R"), "the script forwards over ssh -R");
    assert!(
        script.contains("buildbot.lab"),
        "the script names the host: {script}"
    );
    assert!(
        script.contains("/tmp/braid-m209/braid-remote.sock"),
        "the forwarded socket is derived from the daemon socket's directory: {script}"
    );
    assert!(
        script.contains("tok-buildbot"),
        "the script wires the per-host token into the reporter invocation"
    );
    let printed = String::from_utf8(out).expect("stdout is utf-8");
    assert!(
        printed.contains("buildbot.lab"),
        "the command prints the script to its writer"
    );
    Ok(())
}

/// T3 ("disable by default" posture): while `[remote].enabled` is false the
/// helper refuses with the ingress's coded `E2001` — a script for a tunnel
/// the daemon will never bind would be a lie about state (INV-15).
#[test]
fn install_refuses_while_remote_reporting_is_disabled() -> std::io::Result<()> {
    let (_keep, path) = with_config(&config_toml(false, "buildbot.lab"))?;
    let mut out = Vec::new();
    let err = run_remote_command_for_paths(
        &["install".to_string(), "buildbot.lab".to_string()],
        &path,
        &mut out,
    )
    .expect_err("a disabled remote refuses");
    assert!(
        err.to_string().contains("E2001"),
        "the refusal carries the coded error: {err}"
    );
    Ok(())
}

/// A host absent from `[remote].trusted_hosts` has no identity to mint —
/// the coded E3003 (`InvalidConfigValue`) names the host and the section.
#[test]
fn install_refuses_an_untrusted_host() -> std::io::Result<()> {
    let (_keep, path) = with_config(&config_toml(true, "buildbot.lab"))?;
    let mut out = Vec::new();
    let err = run_remote_command_for_paths(
        &["install".to_string(), "attacker.lab".to_string()],
        &path,
        &mut out,
    )
    .expect_err("an untrusted host has no script");
    assert!(
        err.to_string().contains("E3003") && err.to_string().contains("attacker.lab"),
        "the refusal names the unknown host: {err}"
    );
    Ok(())
}

/// A missing subcommand (or an unknown one) is a usage error, not a panic.
#[test]
fn usage_without_a_subcommand_is_an_error() -> std::io::Result<()> {
    let (_keep, path) = with_config(&config_toml(true, "buildbot.lab"))?;
    let mut out = Vec::new();
    assert!(
        run_remote_command_for_paths(&[], &path, &mut out).is_err(),
        "no subcommand is a usage error"
    );
    assert!(
        run_remote_command_for_paths(&["nonsense".to_string()], &path, &mut out).is_err(),
        "an unknown subcommand is a usage error"
    );
    Ok(())
}
