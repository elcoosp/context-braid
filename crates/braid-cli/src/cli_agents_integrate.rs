//! Mechanical M1 A3 split: the `braid integrate` executors (Codex CLI and
//! opencode, M55/M56) and the opencode plugin template moved verbatim out of
//! `cli_agents.rs` so both files stay under the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`). The public paths are
//! unchanged: `cli_agents.rs` re-exports these items from here.

use crate::cli::IntegrateAction;
use crate::cli_agents::{
    backup_for, default_codex_config_path, install_codex_config, preview_codex_config, run_locale,
    uninstall_codex_config,
};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The opencode plugin file the integration installs.
const OPENCODE_PLUGIN_NAME: &str = "context-braid.mjs";

/// The opencode plugin source (data-only, D-07): shells out to the pinned
/// `braid` binary per documented event, swallows every error (a plugin
/// must never break the editor), and never touches event content.
pub(crate) const OPENCODE_PLUGIN_SOURCE: &str = r#"// @context-braid agent status plugin (M56, docs/milestones/M56.md).
// Reports opencode session lifecycle onto the Agent Status Protocol.
// Data-only: this file never inspects message content; it maps the
// documented session events onto `braid agent report` and exits silently
// on any error. Uninstall: `braid integrate opencode uninstall`.
const BRAID = "__BRAID_BIN__";

function report(state, sessionId) {
  try {
    const { execFileSync } = require("node:child_process");
    execFileSync(
      BRAID,
      ["agent", "report", "--state", state, "--agent", "opencode", "--session", sessionId],
      { stdio: "ignore" },
    );
  } catch {
    // A missing daemon or binary must never break the editor (A2 contract).
  }
}

export const ContextBraidStatusPlugin = async ({ event }) => {
  const sessionId = event?.properties?.info?.id;
  if (!sessionId) return;
  switch (event.type) {
    case "session.created":
      report("working", sessionId);
      break;
    case "session.idle":
      report("completed", sessionId);
      break;
    case "session.deleted":
      report("idle", sessionId);
      break;
    default:
      break;
  }
};
"#;

/// The default opencode plugin path (`$XDG_CONFIG_HOME/opencode/plugin/`,
/// falling back to `~/.config`).
///
/// # Errors
///
/// Returns an error when the home directory cannot be resolved.
pub fn default_opencode_plugin_path() -> Result<PathBuf> {
    let config = dirs::config_dir().context("resolving the configuration directory")?;
    Ok(config
        .join("opencode")
        .join("plugin")
        .join(OPENCODE_PLUGIN_NAME))
}

/// Renders the plugin source with the pinned binary path.
#[must_use]
pub fn opencode_plugin_source(braid_bin: &Path) -> String {
    OPENCODE_PLUGIN_SOURCE.replace("__BRAID_BIN__", &braid_bin.display().to_string())
}

/// The report of one `braid integrate opencode` run.
#[derive(Debug, Clone)]
pub struct OpencodeReport {
    pub installed: bool,
    pub backup: Option<PathBuf>,
}

/// M56 T1 — installs the opencode plugin file (backing up any existing
/// plugin once); idempotent when the file already matches ours.
///
/// # Errors
///
/// Returns an error when the write fails.
pub fn install_opencode_plugin(plugin: &Path, braid_bin: &Path) -> Result<OpencodeReport> {
    let source = opencode_plugin_source(braid_bin);
    let raw = match std::fs::read(plugin) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err).with_context(|| format!("reading {}", plugin.display())),
    };
    if raw == source.as_bytes() {
        return Ok(OpencodeReport {
            installed: false,
            backup: None,
        });
    }
    if let Some(parent) = plugin.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let backup_path = backup_for(plugin);
    let backup = if backup_path.exists() {
        backup_path
    } else {
        std::fs::write(&backup_path, &raw)
            .with_context(|| format!("writing the backup {}", backup_path.display()))?;
        backup_path
    };
    std::fs::write(plugin, &source).with_context(|| format!("writing {}", plugin.display()))?;
    Ok(OpencodeReport {
        installed: true,
        backup: Some(backup),
    })
}

/// M56 T1 — removes the opencode plugin: restores the backup when it
/// exists, otherwise deletes the file only when it is byte-for-byte ours.
///
/// # Errors
///
/// Returns an error when the restore or delete fails.
pub fn uninstall_opencode_plugin(plugin: &Path) -> Result<bool> {
    let backup_path = backup_for(plugin);
    if backup_path.exists() {
        let original = std::fs::read(&backup_path)
            .with_context(|| format!("reading {}", backup_path.display()))?;
        if original.is_empty() {
            std::fs::remove_file(plugin)
                .with_context(|| format!("removing {}", plugin.display()))?;
        } else {
            std::fs::write(plugin, &original)
                .with_context(|| format!("restoring {}", plugin.display()))?;
        }
        return Ok(true);
    }
    let Ok(raw) = std::fs::read(plugin) else {
        return Ok(false);
    };
    // The installed file carries the pinned binary path (never the
    // template), so removal keys on the plugin signature, not byte equality.
    if String::from_utf8_lossy(&raw).contains("ContextBraidStatusPlugin") {
        std::fs::remove_file(plugin).with_context(|| format!("removing {}", plugin.display()))?;
        return Ok(true);
    }
    Ok(false)
}

/// The `braid integrate codex-cli` CLI arm (M56 T1): localized output for
/// install/preview/uninstall, the config path defaulting to
/// `~/.codex/config.toml`, and the notify argv pinning the running binary
/// path.
///
/// # Errors
///
/// Install/uninstall propagate their I/O and parse errors.
pub fn run_codex_integrate(action: IntegrateAction, config: Option<&Path>) -> Result<()> {
    let config = config.map_or_else(default_codex_config_path, |path| Ok(path.to_path_buf()))?;
    let locale = run_locale();
    let braid_bin = std::env::current_exe().context("resolving the braid binary path")?;
    match action {
        IntegrateAction::Install => {
            let report = install_codex_config(&config, &braid_bin)?;
            if report.conflict {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.codex.conflict",
                        locale = locale,
                        path = config.display().to_string()
                    )
                );
            } else if report.installed {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.codex.installed",
                        locale = locale,
                        path = config.display().to_string()
                    )
                );
                if let Some(backup) = &report.backup {
                    println!("backup: {}", backup.display());
                }
            } else {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = config.display().to_string()
                    )
                );
            }
        }
        IntegrateAction::Preview => {
            let preview = preview_codex_config(&config, &braid_bin)?;
            if preview.is_empty() {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = config.display().to_string()
                    )
                );
            } else {
                println!("{preview}");
            }
        }
        IntegrateAction::Uninstall => {
            let restored = uninstall_codex_config(&config)?;
            println!(
                "{}",
                rust_i18n::t!(
                    "cli.integrate.codex.uninstalled",
                    locale = locale,
                    path = config.display().to_string(),
                    restored = if restored { "1" } else { "0" }
                )
            );
        }
    }
    Ok(())
}

/// The `braid integrate opencode` CLI arm (M56 T1): localized output for
/// install/preview/uninstall, the plugin path defaulting to
/// `$XDG_CONFIG_HOME/opencode/plugin/context-braid.mjs`.
///
/// # Errors
///
/// Install/uninstall propagate their I/O errors.
pub fn run_opencode_integrate(action: IntegrateAction, plugin: Option<&Path>) -> Result<()> {
    let plugin = plugin.map_or_else(default_opencode_plugin_path, |path| Ok(path.to_path_buf()))?;
    let locale = run_locale();
    let braid_bin = std::env::current_exe().context("resolving the braid binary path")?;
    match action {
        IntegrateAction::Install => {
            let report = install_opencode_plugin(&plugin, &braid_bin)?;
            if report.installed {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.opencode.installed",
                        locale = locale,
                        path = plugin.display().to_string()
                    )
                );
                if let Some(backup) = &report.backup {
                    println!("backup: {}", backup.display());
                }
            } else {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = plugin.display().to_string()
                    )
                );
            }
        }
        IntegrateAction::Preview => {
            let source = opencode_plugin_source(&braid_bin);
            let raw = std::fs::read_to_string(&plugin).unwrap_or_default();
            if raw == source {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = plugin.display().to_string()
                    )
                );
            } else {
                let preview = rust_i18n::t!(
                    "cli.integrate.opencode.preview",
                    locale = locale,
                    path = plugin.display().to_string()
                );
                println!("{preview}");
                for line in source.lines().take(6) {
                    println!("  {line}");
                }
            }
        }
        IntegrateAction::Uninstall => {
            let restored = uninstall_opencode_plugin(&plugin)?;
            println!(
                "{}",
                rust_i18n::t!(
                    "cli.integrate.opencode.uninstalled",
                    locale = locale,
                    path = plugin.display().to_string(),
                    restored = if restored { "1" } else { "0" }
                )
            );
        }
    }
    Ok(())
}
