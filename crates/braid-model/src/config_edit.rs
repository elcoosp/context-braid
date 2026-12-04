//! Configuration edit/IO half (M14 T2, `docs/milestones/M14.md`): atomic
//! writes, comment-preserving `toml_edit` edits, the v1→v2 migration with
//! backup and the layered loader. The schema/layering half lives in
//! `config_v2.rs`; this module is split out to honor the M1 A3 <600-line
//! budget. The public surface is re-exported from `config_v2`.

use crate::config::BraidConfig;
use crate::config_v2::{
    CONFIG_SCHEMA_VERSION, ConfigError, ConfigV2, LoadOutcome, LoadReport, RuntimeOverrides,
};
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

/// Loads the layered configuration for explicit paths (tests and CLI seam):
/// migrates the user file in place when it is v1 (with a `.v1.bak` backup,
/// T2) and reports per-layer outcomes.
///
/// # Errors
///
/// Returns an error only when the user file cannot be read or the migrated
/// document cannot be written — never for malformed content (that flows
/// through [`LoadOutcome::error`], A1).
pub fn load_layered_for_paths(
    system: Option<&Path>,
    user: &Path,
    _runtime: &RuntimeOverrides,
) -> Result<LoadReport> {
    let system_outcome = match system.filter(|p| p.exists()) {
        Some(path) => {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("reading system config {}", path.display()))?;
            Some(LoadOutcome::from_raw(&path.to_string_lossy(), &raw, false))
        }
        None => None,
    };
    let user_outcome = if user.exists() {
        let raw = fs::read_to_string(user)
            .with_context(|| format!("reading user config {}", user.display()))?;
        let outcome = LoadOutcome::from_raw(&user.to_string_lossy(), &raw, true);
        if outcome.migrated && outcome.error.is_none() {
            // T2: automatic backup on migration, then the upgrade in place.
            let backup = user.with_extension("v1.bak");
            fs::write(&backup, &raw)
                .with_context(|| format!("writing migration backup {}", backup.display()))?;
            let config = outcome.config.clone().unwrap_or_default();
            write_atomic(user, &config.to_toml()?)?;
        }
        Some(outcome)
    } else {
        None
    };
    let migrated = user_outcome.as_ref().is_some_and(|u| u.migrated);
    Ok(LoadReport {
        system: system_outcome,
        user: user_outcome,
        migrated,
    })
}

/// Migrates a v1 document to v2 **preserving comments and formatting** via
/// `toml_edit` (T2). Returns the migrated document text plus any warnings.
///
/// # Errors
///
/// Returns an error when the document is not a parseable v1 config.
pub fn migrate_v1_to_v2(raw: &str) -> Result<(String, Vec<String>)> {
    let v1 = crate::config::parse_v1(raw)
        .map_err(|message| anyhow::anyhow!("migrating config v1 → v2: {message}"))?;
    let mut doc = raw
        .parse::<toml_edit::DocumentMut>()
        .map_err(|err| anyhow::anyhow!("parsing config document: {err}"))?;
    // The file preamble (leading comments/blanks) decorates the first
    // top-level item; the migration removes that item, so carry the preamble
    // at the text level instead (toml_edit 0.24 exposes no Item decor).
    let mut preamble = String::new();
    for line in raw.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            preamble.push_str(line);
            preamble.push('\n');
        } else {
            break;
        }
    }
    let mut warnings = Vec::new();
    doc["schema_version"] = toml_edit::value(i64::from(CONFIG_SCHEMA_VERSION));
    // repos.root_dir → repos.roots[0] (T1).
    if let Some(repos) = doc.get_mut("repos") {
        let mut roots = toml_edit::Array::new();
        roots.push(v1.repos.root_dir.as_str());
        repos["roots"] = toml_edit::value(roots);
    } else {
        warnings.push("v1 file had no [repos] section; defaults apply".to_string());
    }
    // Top-level auto_download_zip → privacy.auto_download_zip (T4 home).
    let auto = v1.auto_download_zip;
    doc.remove("auto_download_zip");
    doc["privacy"] = toml_edit::table();
    doc["privacy"]["auto_download_zip"] = toml_edit::value(auto);
    let body = doc.to_string();
    let body = body.trim_start_matches('\n');
    Ok((format!("{preamble}{body}"), warnings))
}

/// Sets one dotted key in a raw document, preserving comments and unrelated
/// formatting (T2). Missing tables are appended.
///
/// # Errors
///
/// Returns an error when the document or the value does not parse as TOML.
pub fn set_value_preserving(raw: &str, dotted_key: &str, value: &str) -> Result<String> {
    let mut doc = raw
        .parse::<toml_edit::DocumentMut>()
        .map_err(|err| anyhow::anyhow!("parsing config document: {err}"))?;
    let scalar = parse_scalar(value)?;
    let segments: Vec<&str> = dotted_key.split('.').collect();
    let (last, parents) = segments
        .split_last()
        .ok_or_else(|| anyhow::anyhow!("empty dotted key"))?;
    let mut table = doc.as_table_mut();
    for segment in parents {
        table = table
            .entry(segment)
            .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("key '{segment}' is not a table"))?;
    }
    table.insert(last, scalar);
    Ok(doc.to_string())
}

/// Parses one scalar value by wrapping it in a minimal document (robust
/// across `toml_edit` versions).
fn parse_scalar(value: &str) -> Result<toml_edit::Item> {
    let document: toml_edit::DocumentMut = format!("__v = {value}")
        .parse()
        .map_err(|err| anyhow::anyhow!("invalid TOML value {value:?}: {err}"))?;
    document
        .get("__v")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("invalid TOML value {value:?}"))
}

/// Atomic write (T2): temp file in the same directory, `fsync`, rename.
///
/// # Errors
///
/// Returns an error when the parent directory or the file cannot be written.
pub fn write_atomic(path: &Path, body: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating config directory {}", parent.display()))?;
    }
    let tmp = path.with_extension("toml.tmp");
    {
        use std::io::Write as _;
        let mut file = fs::File::create(&tmp)
            .with_context(|| format!("creating temp config {}", tmp.display()))?;
        file.write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .with_context(|| format!("writing temp config {}", tmp.display()))?;
    }
    fs::rename(&tmp, path)
        .with_context(|| format!("renaming config into place {}", path.display()))?;
    Ok(())
}

/// Builds the typed error with the exact line/column (A1) from a parse
/// failure message.
pub(crate) fn config_error(raw: &str, message: &str) -> ConfigError {
    let line = message
        .rsplit("line ")
        .next()
        .and_then(|tail| tail.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse::<usize>().ok());
    let (line, column) = match line {
        Some(line) if line > 0 => (Some(line), None),
        _ => (None, None),
    };
    ConfigError {
        message: message.to_string(),
        line: line.filter(|_| !raw.is_empty()),
        column,
    }
}

/// Persists the daemon's v1-shaped in-memory configuration as the v2 file
/// format (M14 T2/T3: the daemon owns the canonical file). When the file
/// exists and the changed keys are known, the edit is **comment-preserving**
/// (`toml_edit` dotted-key updates); otherwise the full v2 document is
/// written atomically.
///
/// # Errors
///
/// Returns an error when reading, editing or writing the file fails.
pub fn persist_v1_projection(
    path: &Path,
    config: &BraidConfig,
    changed_keys: &[String],
) -> Result<()> {
    if !path.exists() || changed_keys.is_empty() {
        write_atomic(path, &ConfigV2::from_v1(config).to_toml()?)?;
        return Ok(());
    }
    let mut raw =
        fs::read_to_string(path).with_context(|| format!("reading config {}", path.display()))?;
    for key in changed_keys {
        raw = match key.as_str() {
            "auto_download_zip" => set_value_preserving(
                &raw,
                "privacy.auto_download_zip",
                if config.auto_download_zip {
                    "true"
                } else {
                    "false"
                },
            )?,
            "favorite_editor" => set_value_preserving(
                &raw,
                "editors.favorite",
                &toml_string(&config.editor.favorite),
            )?,
            "notify_when_focused" => set_value_preserving(
                &raw,
                "notifications.notify_when_focused",
                if config.notifications.notify_when_focused {
                    "true"
                } else {
                    "false"
                },
            )?,
            "min_working_ms" => set_value_preserving(
                &raw,
                "notifications.min_working_ms",
                &config.notifications.min_working_ms.to_string(),
            )?,
            // set_repos_root persists with empty keys → whole-document path.
            _ => raw,
        };
    }
    write_atomic(path, &raw)
}

/// Renders a string as a TOML basic string (Rust `Debug` escaping is
/// TOML-compatible for the identifiers and paths this config carries).
fn toml_string(value: &str) -> String {
    format!("{value:?}")
}
