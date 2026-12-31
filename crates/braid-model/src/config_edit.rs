//! Configuration edit/IO half (M14 T2, `docs/milestones/M14.md`): atomic
//! writes, comment-preserving `toml_edit` edits, the v1→v2 migration with
//! backup and the layered loader. The schema/layering half lives in
//! `config_v2.rs`; this module is split out to honor the M1 A3 <600-line
//! budget. The public surface is re-exported from `config_v2`.

use crate::config::BraidConfig;
use crate::config_v2::{
    CONFIG_SCHEMA_VERSION, ConfigError, ConfigV2, LoadOutcome, LoadReport, RuntimeOverrides,
};
use crate::shortcuts::{Accelerator, HotKeyAction};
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
    // M100 (`docs/milestones/M100.md`): the Spotlight gate migrates with
    // the same T4 home — a v1 file's top-level flag never reverts on load.
    doc["privacy"]["spotlight_indexing"] = toml_edit::value(v1.spotlight_indexing);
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

/// Upserts or removes one `[shortcuts.global]` binding (M98 T3, `docs/
/// milestones/M98.md`: "Export to config") — the pure edit the daemon's
/// `shortcuts.set` rides. Comment-preserving like the per-key edits
/// above; a removal takes the key (and its now-empty parents) out so the
/// default inherits through the layering, an upsert lands the canonical
/// `Ctrl+Alt+Shift+Cmd+<Key>` form the accelerator grammar formats.
///
/// Rejections are coded before anything is written (A2: "Conflicts are
/// flagged before saving"): an unknown action id or a malformed
/// accelerator is the `E3004` params rejection listing the valid
/// vocabulary, a binding that collides with another action's accelerator
/// is the `E3004` conflict naming the colliding action, and a document
/// that cannot parse is the `E3003` the import path answers.
///
/// An empty document gains the `schema_version = 2` stamp before the
/// section edit (the `config.reset` convention — the written file must
/// never parse as a broken v1 attempt); removing from an empty document
/// is the honest no-op (`""` — nothing to write).
///
/// # Errors
///
/// The coded `E3004`/`E3003` messages described above.
pub fn set_shortcut_binding(
    raw: &str,
    action_id: &str,
    accelerator: Option<&str>,
) -> Result<String> {
    let Some(action) = HotKeyAction::parse(action_id) else {
        return Err(anyhow::anyhow!(
            "E3004: unknown shortcut action {action_id:?} (valid: {})",
            HotKeyAction::ALL
                .iter()
                .map(|candidate| candidate.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    let Some(text) = accelerator else {
        // Removal: an empty document has nothing to remove — the honest
        // no-op (no file write, the binding was already at its default).
        if raw.trim().is_empty() {
            return Ok(String::new());
        }
        let mut doc = raw
            .parse::<toml_edit::DocumentMut>()
            .map_err(|err| anyhow::anyhow!("E3003: parsing config document: {err}"))?;
        let global = doc
            .get_mut("shortcuts")
            .and_then(toml_edit::Item::as_table_like_mut)
            .and_then(|shortcuts| shortcuts.get_mut("global"))
            .and_then(toml_edit::Item::as_table_like_mut);
        if let Some(global) = global {
            global.remove(action.as_str());
        }
        // Prune the tables the removal emptied, so the section does not
        // linger as an empty header (defaults inherit either way — this
        // keeps the file honest about carrying nothing).
        let shortcuts = doc
            .get_mut("shortcuts")
            .and_then(toml_edit::Item::as_table_like_mut);
        if let Some(shortcuts) = shortcuts
            && shortcuts
                .get("global")
                .and_then(toml_edit::Item::as_table_like)
                .is_some_and(toml_edit::TableLike::is_empty)
        {
            shortcuts.remove("global");
        }
        if doc
            .get("shortcuts")
            .and_then(toml_edit::Item::as_table_like)
            .is_some_and(toml_edit::TableLike::is_empty)
        {
            doc.as_table_mut().remove("shortcuts");
        }
        return Ok(doc.to_string());
    };
    let canonical = Accelerator::parse(text).map_err(|reason| {
        anyhow::anyhow!(
            "E3004: invalid accelerator {text:?} for {action_id}: {reason} (valid: \
             Ctrl+Alt+Shift+Cmd+<key>, keys A-Z, 0-9, F1-F19, Space, Tab, Return, Escape, \
             Delete, Home, End, PageUp, PageDown, Left, Right, Up, Down)"
        )
    })?;
    // An empty document gains the v2 stamp first, so the written file
    // never parses as a broken v1 attempt.
    let base = if raw.trim().is_empty() {
        format!("schema_version = {CONFIG_SCHEMA_VERSION}\n")
    } else {
        raw.to_string()
    };
    let edited = set_value_preserving(
        &base,
        &format!("shortcuts.global.{}", action.as_str()),
        // The TOML basic string of the canonical form (the `toml_string`
        // idiom above: Rust `Debug` escaping is TOML-compatible for the
        // ASCII the grammar produces).
        &format!("{:?}", canonical.to_string()),
    )?;
    // A2's daemon half: the conflict scan runs on the edited document —
    // the second action bound to an accelerator another action already
    // holds is rejected before the file moves.
    let outcome = LoadOutcome::from_raw("shortcuts-edit", &edited, true);
    if let Some(error) = &outcome.error {
        return Err(anyhow::anyhow!(
            "E3003: the edited document is not a valid config: {} (line {:?})",
            error.message,
            error.line
        ));
    }
    let config = outcome
        .config
        .ok_or_else(|| anyhow::anyhow!("E3003: the edited document carried no configuration"))?;
    if let Some(other) = crate::shortcuts::find_duplicate_bindings(&config.shortcuts.global) {
        // The duplicate pair involves the action just written (the base
        // document was validate()-clean before the edit — any pre-existing
        // duplicate is the layered validation's report, not this write's).
        return Err(anyhow::anyhow!(
            "E3004: accelerator {canonical} is already bound to {} (valid: pick a \
             combination no other action holds)",
            other.0.as_str()
        ));
    }
    Ok(edited)
}

/// Atomic write (T2): temp file in the same directory, `fsync`, rename.
///
/// # Errors
///
/// Returns an error when the parent directory or the file cannot be written.
pub fn write_atomic(path: &Path, body: &str) -> Result<()> {
    // Unique temp name: the CLI and the daemon can persist the config at
    // the same moment, and a shared `config.toml.tmp` let one rename win and
    // the other fail with ENOENT.
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating config directory {}", parent.display()))?;
    }
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file_name = path.file_name().map_or_else(
        || "config.toml".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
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
            // M100 T3: the Spotlight gate persists with the same
            // comment-preserving edit as its `[privacy]` neighbour.
            "spotlight_indexing" => set_value_preserving(
                &raw,
                "privacy.spotlight_indexing",
                if config.spotlight_indexing {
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

/// The v2 sections `config.reset` restores to their defaults (M96 slice 3,
/// `docs/milestones/M96.md` T4: "Import/export settings; reset." — the
/// restore-defaults deferred from slice 1 into "one coherent write seam
/// with restore-defaults"). The `[daemon]` transport section is
/// deliberately absent: it carries over unchanged because the daemon
/// cannot start without it (M14's carry-over rule), so restore-defaults
/// never touches it.
pub const RESETTABLE_SECTIONS: &[&str] = &[
    "repos",
    "editors",
    "terminals",
    "notifications",
    "privacy",
    "adapters",
    "drop",
    "shortcuts",
    "forge",
    "remote",
    "logs",
    "issue_links",
    "matching",
    "mcp",
    "review",
    "cli_capture",
    // M156 T1: the retention/cleanup policies reset to their defaults
    // (janitor on, the 30-day settled-artifact horizon).
    "storage",
];

/// Parses one config document for `config.import` (M96 slice 3): the same
/// loader semantics as the daemon's boot read — a v2 document (the
/// explicit `schema_version = 2` stamp) parses as-is, a v1 document rides
/// the loader's migration, and everything else is the coded `E3003`
/// rejection with the loader's exact finding. Returns the effective
/// [`ConfigV2`] plus the document to persist: a v2 document verbatim (the
/// file keeps its shape and comments), a v1 document in its migrated v2
/// form (the daemon's canonical format — never a v1 regression).
///
/// # Errors
///
/// The coded `E3003` message carrying the loader's exact parse finding
/// (A1) or the joined `ConfigV2::validate()` problems — the settings
/// pane's inline error (M96 A2).
pub fn parse_config_document(raw: &str) -> Result<(ConfigV2, String)> {
    let outcome = LoadOutcome::from_raw("import", raw, true);
    if let Some(error) = &outcome.error {
        return Err(anyhow::anyhow!(
            "E3003: the document is not a valid config: {} (line {:?})",
            error.message,
            error.line
        ));
    }
    let config = outcome
        .config
        .ok_or_else(|| anyhow::anyhow!("E3003: the document carried no configuration"))?;
    let problems = config.validate();
    if !problems.is_empty() {
        return Err(anyhow::anyhow!("E3003: {}", problems.join("; ")));
    }
    let document = if outcome.migrated {
        config.to_toml().map_err(|err| {
            anyhow::anyhow!("E3003: serializing the migrated document failed: {err:#}")
        })?
    } else {
        raw.to_string()
    };
    Ok((config, document))
}

/// Builds the document `config.reset` persists (M96 slice 3): removes the
/// named v2 sections from the raw document so their defaults inherit
/// through the layering (the M14 rule — an absent section is its
/// default), comment-preserving for everything left. An empty `sections`
/// list means the whole settings document (every [`RESETTABLE_SECTIONS`]
/// entry); an absent file (`""`) resets to the empty document — defaults
/// already inherit, there is nothing to remove.
///
/// # Errors
///
/// The coded `E3004` params rejection naming the offending section and
/// the valid set; the coded `E3003` when the raw document is not a
/// parseable config (a malformed file is never silently reset).
pub fn reset_sections_document(raw: &str, sections: &[&str]) -> Result<String> {
    let requested: &[&str] = if sections.is_empty() {
        RESETTABLE_SECTIONS
    } else {
        sections
    };
    for section in requested {
        if !RESETTABLE_SECTIONS.contains(section) {
            return Err(anyhow::anyhow!(
                "E3004: unknown or non-resettable config section {:?} (resettable: {})",
                section,
                RESETTABLE_SECTIONS.join(", ")
            ));
        }
    }
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    let mut doc = raw
        .parse::<toml_edit::DocumentMut>()
        .map_err(|err| anyhow::anyhow!("E3003: parsing config document: {err}"))?;
    for section in requested {
        doc.as_table_mut().remove(section);
    }
    Ok(doc.to_string())
}

/// The live changed-keys diff the `config.import` / `config.reset`
/// answers carry (M96 slice 3): the same "keys that actually changed"
/// idiom `config.set` and `config.root_options.set` answer, computed
/// across the whole `BraidConfig` the daemon runs — so a no-op import
/// answers an empty list and no pane ever shows a phantom edit. Sorted,
/// so the pane's answer is stable.
#[must_use]
pub fn config_changed_keys(before: &BraidConfig, after: &BraidConfig) -> Vec<String> {
    let mut changed = Vec::new();
    if before.repos.root_dir != after.repos.root_dir {
        changed.push("repos.root_dir".to_string());
    }
    if before.repos.roots != after.repos.roots {
        changed.push("repos.roots".to_string());
    }
    if before.repos.pinned != after.repos.pinned {
        changed.push("repos.pinned".to_string());
    }
    if before.repos.root_options != after.repos.root_options {
        changed.push("repos.root_options".to_string());
    }
    if before.repos.ignore != after.repos.ignore {
        changed.push("repos.ignore".to_string());
    }
    if before.daemon != after.daemon {
        changed.push("daemon".to_string());
    }
    if before.editor.favorite != after.editor.favorite {
        changed.push("favorite_editor".to_string());
    }
    if before.editor.custom != after.editor.custom {
        changed.push("editors.custom".to_string());
    }
    if before.terminals.default != after.terminals.default {
        changed.push("terminals.default".to_string());
    }
    if before.auto_download_zip != after.auto_download_zip {
        changed.push("auto_download_zip".to_string());
    }
    // M100 T3: the Spotlight gate is a named changed key, so the write
    // seams answer it and the app's indexer re-syncs on the flip.
    if before.spotlight_indexing != after.spotlight_indexing {
        changed.push("spotlight_indexing".to_string());
    }
    if before.notifications != after.notifications {
        changed.push("notifications".to_string());
    }
    changed.sort();
    changed
}
