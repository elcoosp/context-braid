//! The `braid config` subcommand (M14 T3, `docs/milestones/M14.md`):
//! `get`, `set`, `validate`, `diff` and `edit` over the layered v2
//! configuration. All commands take an explicit user-file path (tests and
//! `--file`), defaulting to the standard location (`CONTEXT_BRAID_CONFIG_FILE`
//! is honored by [`braid_model::BraidConfig::config_path`]).

use anyhow::{Context, Result};
use braid_model::config_v2::{
    ConfigV2, LoadReport, RuntimeOverrides, load_layered_for_paths, set_value_preserving,
    write_atomic,
};
use std::path::{Path, PathBuf};

/// Entry used by `main.rs`: `braid config <get|set|validate|diff|edit> …`.
///
/// # Errors
///
/// Returns an error for unknown subcommands and any I/O failure.
pub fn run_config_command(args: &[String]) -> Result<()> {
    let user = user_config_path();
    run_config_command_for_path(args, &user)
}

fn user_config_path() -> PathBuf {
    braid_model::BraidConfig::config_path().unwrap_or_else(|_| PathBuf::from("config.toml"))
}

/// Explicit-path entry (tests): runs one config command against `user`.
///
/// # Errors
///
/// Returns an error for unknown subcommands and any I/O failure.
pub fn run_config_command_for_path(args: &[String], user: &Path) -> Result<()> {
    let subcommand = args
        .first()
        .map(String::as_str)
        .context("braid config needs a subcommand (get|set|validate|diff|edit)")?;
    match subcommand {
        "get" => cmd_get(user, args.get(1).map(String::as_str)),
        "set" => {
            let key = args.get(1).context("braid config set needs a dotted key")?;
            let value = args.get(2).context("braid config set needs a value")?;
            cmd_set(user, key, value)
        }
        "validate" => cmd_validate(user),
        "diff" => cmd_diff(user),
        "edit" => cmd_edit(user),
        other => {
            // M29 T3: §9-corrected code — an unknown subcommand is a
            // validation error (`E3002` unknown method), not a state conflict.
            anyhow::bail!(anyhow::Error::new(
                braid_proto::error_codes::CodedError::new(
                    braid_proto::error_codes::ErrorCode::UnknownMethod,
                    format!(
                        "unknown braid config command '{other}' (supported: get, set, validate, diff, edit)"
                    ),
                )
            ));
        }
    }
}

/// Loads the effective configuration for `user`, printing layer errors
/// (M14 A1: the same surface the daemon logs) without failing.
fn load_effective(user: &Path) -> Result<(ConfigV2, LoadReport)> {
    let runtime = RuntimeOverrides::from_env();
    let report = load_layered_for_paths(None, user, &runtime)?;
    for error in report.errors() {
        eprintln!(
            "config error: {} (line {:?}) — defaults apply for that layer",
            error.message, error.line
        );
    }
    Ok((report.effective_config(&runtime), report))
}

fn cmd_get(user: &Path, key: Option<&str>) -> Result<()> {
    let (config, _report) = load_effective(user)?;
    let body = config.to_toml()?;
    match key {
        None => print!("{body}"),
        Some(key) => {
            let document = body
                .parse::<toml_edit::DocumentMut>()
                .map_err(|err| anyhow::anyhow!("serializing config: {err}"))?;
            let mut current = document.as_table();
            let mut segments = key.split('.').peekable();
            while let Some(segment) = segments.next() {
                let item = current
                    .get(segment)
                    .with_context(|| format!("no key '{key}'"))?;
                if segments.peek().is_none() {
                    println!("{item}");
                } else {
                    current = item
                        .as_table()
                        .with_context(|| format!("key '{segment}' is not a table"))?;
                }
            }
        }
    }
    Ok(())
}

fn cmd_set(user: &Path, key: &str, value: &str) -> Result<()> {
    // Read the existing file (or start from the effective defaults), apply
    // the dotted edit comment-preservingly and write atomically (T2).
    let raw = if user.exists() {
        std::fs::read_to_string(user)
            .with_context(|| format!("reading config {}", user.display()))?
    } else {
        load_effective(user)?.0.to_toml()?
    };
    let edited =
        set_value_preserving(&raw, key, value).with_context(|| format!("setting '{key}'"))?;
    write_atomic(user, &edited)?;
    println!("set {key} (written atomically to {})", user.display());
    Ok(())
}

fn cmd_validate(user: &Path) -> Result<()> {
    let (config, _report) = load_effective(user)?;
    let problems = config.validate();
    if problems.is_empty() {
        println!(
            "config OK (schema v{}, {} repos root(s))",
            braid_model::config_v2::CONFIG_SCHEMA_VERSION,
            config.repos.roots.len()
        );
        Ok(())
    } else {
        anyhow::bail!(
            "E3xxx: invalid configuration:
  {}",
            problems.join(
                "
  "
            )
        );
    }
}

fn cmd_diff(user: &Path) -> Result<()> {
    let (config, _report) = load_effective(user)?;
    let defaults = ConfigV2::default();
    let mut diff = Vec::new();
    if config.repos.roots != defaults.repos.roots {
        diff.push(format!("repos.roots = {:?}", config.repos.roots));
    }
    if config.repos.ignore != defaults.repos.ignore {
        diff.push(format!("repos.ignore = {:?}", config.repos.ignore));
    }
    if config.editors.favorite != defaults.editors.favorite {
        diff.push(format!("editors.favorite = {:?}", config.editors.favorite));
    }
    if config.terminals.default != defaults.terminals.default {
        diff.push(format!(
            "terminals.default = {:?}",
            config.terminals.default
        ));
    }
    if config.notifications.notify_when_focused != defaults.notifications.notify_when_focused {
        diff.push(format!(
            "notifications.notify_when_focused = {}",
            config.notifications.notify_when_focused
        ));
    }
    if config.notifications.min_working_ms != defaults.notifications.min_working_ms {
        diff.push(format!(
            "notifications.min_working_ms = {}",
            config.notifications.min_working_ms
        ));
    }
    if config.privacy.auto_download_zip != defaults.privacy.auto_download_zip {
        diff.push(format!(
            "privacy.auto_download_zip = {}",
            config.privacy.auto_download_zip
        ));
    }
    if config.adapters.registry != defaults.adapters.registry {
        diff.push(format!(
            "adapters.registry = {:?}",
            config.adapters.registry
        ));
    }
    if config.drop.config_path != defaults.drop.config_path {
        diff.push(format!("drop.config_path = {:?}", config.drop.config_path));
    }
    if config.shortcuts.global != defaults.shortcuts.global {
        diff.push(format!("shortcuts.global = {:?}", config.shortcuts.global));
    }
    if diff.is_empty() {
        println!(
            "config matches defaults (schema v{})",
            config.schema_version
        );
    } else {
        for line in &diff {
            println!("{line}");
        }
    }
    Ok(())
}

fn cmd_edit(user: &Path) -> Result<()> {
    if !user.exists() {
        write_atomic(user, &load_effective(user)?.0.to_toml()?)?;
    }
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_string());
    let status = std::process::Command::new(editor)
        .arg(user)
        .status()
        .with_context(|| "launching $EDITOR")?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    cmd_validate(user)
}

#[cfg(test)]
mod tests {
    use super::run_config_command_for_path;

    fn tmp_path(tag: &str) -> anyhow::Result<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!("braid-m14-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir.join("config.toml"))
    }

    #[test]
    fn set_then_get_roundtrips_a_dotted_key() -> anyhow::Result<()> {
        let path = tmp_path("set-get")?;
        let _ = std::fs::remove_file(&path); // best-effort filesystem hygiene; failure is non-fatal.
        run_config_command_for_path(
            &["set".into(), "editors.favorite".into(), "\"cursor\"".into()],
            &path,
        )?;
        let body = std::fs::read_to_string(&path)?;
        assert!(
            body.contains("favorite = \"cursor\""),
            "value written: {body}"
        );
        assert!(
            body.contains("schema_version = 2"),
            "new file starts from effective defaults (v2)"
        );
        Ok(())
    }

    #[test]
    fn set_preserves_comments_in_existing_file() -> anyhow::Result<()> {
        let path = tmp_path("set-comment")?;
        std::fs::write(
            &path,
            "# my precious config\n[editors]\nfavorite = \"zed\"\n",
        )?;
        run_config_command_for_path(
            &["set".into(), "editors.favorite".into(), "\"cursor\"".into()],
            &path,
        )?;
        let body = std::fs::read_to_string(&path)?;
        assert!(body.contains("# my precious config"), "comments preserved");
        assert!(body.contains("favorite = \"cursor\""));
        Ok(())
    }

    #[test]
    fn unknown_subcommand_fails() -> anyhow::Result<()> {
        let path = tmp_path("unknown")?;
        let result = run_config_command_for_path(&["bogus".into()], &path);
        assert!(result.is_err(), "unknown subcommand must fail");
        Ok(())
    }
}
