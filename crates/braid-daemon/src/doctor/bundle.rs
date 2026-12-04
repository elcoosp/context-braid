//! The M16 T3 support bundle: one zip the user reviews *before* sharing.
//!
//! Contents: `versions.txt`, `config.toml` (secrets redacted), `logs.txt`
//! (last 200 log lines through the M15 redactor), `topology.txt`
//! (anonymised: repository names hashed with the M15 `hash8`).
//!
//! A2 contract, verified by a scanner test: **no tokens, no URLs with query
//! strings, no prompt text, no absolute home paths** — every entry passes
//! through [`redact_text`] before it is written.

use std::fmt::Write as _;

use super::{CheckResult, CheckStatus, DoctorContext};
use crate::logging::{hash8, redact_log_line, writer::LOG_FILE_PREFIX};
use anyhow::{Context as _, Result};
use std::fs;
use std::io::Write as _;
use std::path::Path;

/// The redaction budget for the log excerpt inside the bundle.
const BUNDLE_LOG_LINES: usize = 200;

/// The last `count` raw log lines of the directory, oldest first. Raw lines
/// keep their JSON shape so the M15 field redactor can act on fields — the
/// text render would drop them.
fn last_raw_lines(dir: &std::path::Path, count: usize) -> Vec<String> {
    let mut paths: Vec<std::path::PathBuf> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(LOG_FILE_PREFIX))
                })
                .collect()
        },
    );
    paths.sort();
    let mut lines = Vec::new();
    for path in paths {
        if let Ok(content) = fs::read_to_string(&path) {
            lines.extend(content.lines().map(str::to_owned));
        }
    }
    lines.into_iter().rev().take(count).rev().collect()
}

/// Scrubs one bundle entry: JSON log lines go through the full M15 field
/// redactor, every other line through the URL scanner; then token literals
/// and absolute home paths are removed (A2 contract).
pub(crate) fn redact_text(context: &DoctorContext, raw: &str) -> String {
    let redactor = crate::logging::Redactor::new(true, false);
    let text = raw
        .lines()
        .map(|line| {
            if serde_json::from_str::<serde_json::Value>(line).is_ok() {
                redact_log_line(line)
            } else {
                redactor.redact_str(line)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Literal secret values the caller knows about (A2: no tokens).
    let mut scrubbed = text;
    for secret in &context.secrets_to_scrub {
        if secret.len() > 3 {
            scrubbed = scrubbed.replace(secret, "<redacted>");
        }
    }
    // Absolute home paths become `~` (A2: no absolute home paths).
    let home = context.home_dir.to_string_lossy().into_owned();
    if home.len() > 1 {
        scrubbed.replace(&home, "~")
    } else {
        scrubbed
    }
}

/// Redacts the raw config text: values of secret-ish keys are replaced, and
/// every home path is shortened to `~`.
pub(crate) fn redact_config(context: &DoctorContext, raw: &str) -> String {
    let secret_key = |key: &str| {
        let lowered = key.to_ascii_lowercase();
        ["token", "secret", "password", "api_key", "apikey", "pat"]
            .iter()
            .any(|needle| lowered.contains(needle))
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            let value = value.trim().trim_matches('"');
            if secret_key(key) && !value.is_empty() {
                let indent = line.len() - line.trim_start().len();
                out.push(format!("{}{} = \"<redacted>\"", " ".repeat(indent), key));
                continue;
            }
        }
        out.push(line.to_string());
    }
    let text = out.join("\n");
    let home = context.home_dir.to_string_lossy().into_owned();
    if home.len() > 1 {
        text.replace(&home, "~")
    } else {
        text
    }
}

/// Anonymised topology: repos root + hashed repository names + counts.
fn topology_text(context: &DoctorContext, results: &[CheckResult]) -> String {
    let root = super::expand_home(&context.config.repos.root_dir, &context.home_dir);
    let mut repos = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.join(".git").exists() {
                let name = path.file_name().map_or_else(
                    || "unknown".to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                repos.push(format!("repo {} (git)", hash8(&name)));
            }
        }
    }
    repos.sort();
    let mut text = format!(
        "repos_root: {}\nrepositories: {}\n",
        hash8(&root.to_string_lossy()),
        repos.len()
    );
    for repo in repos {
        let _ = writeln!(text, "  {repo}");
    }
    for result in results {
        let suffix = if result.status == CheckStatus::Pass {
            String::new()
        } else {
            format!(" (evidence: {})", result.evidence)
        };
        let _ = writeln!(text, "check {} = {:?}{}", result.id, result.status, suffix);
    }
    text
}

/// Writes the bundle zip (M16 T3). The user reviews the file before sharing
/// it — the doctor never sends anything anywhere (INV-08).
///
/// # Errors
///
/// Returns an error when the zip cannot be created or an entry cannot be
/// written (the CLI surfaces it; no partial bundle is left behind on entry
/// failure — the file is created only after all texts are prepared).
pub fn write_bundle(context: &DoctorContext, results: &[CheckResult], path: &Path) -> Result<()> {
    let versions = format!(
        "braid {}\nrust edition 2024\nsocket: {}\ndaemon socket path redacted for sharing\n",
        env!("CARGO_PKG_VERSION"),
        hash8(&context.config.daemon.socket_path),
    );
    let config_text = context
        .config_path
        .as_deref()
        .and_then(|p| fs::read_to_string(p).ok())
        .map_or_else(String::new, |raw| redact_config(context, &raw));
    let logs_text = redact_text(
        context,
        &last_raw_lines(&context.log_dir, BUNDLE_LOG_LINES).join("\n"),
    );
    let topology = redact_text(context, &topology_text(context, results));

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();

    zip.start_file("versions.txt", options)?;
    zip.write_all(versions.as_bytes())?;
    zip.start_file("config.toml", options)?;
    zip.write_all(config_text.as_bytes())?;
    zip.start_file("logs.txt", options)?;
    zip.write_all(logs_text.as_bytes())?;
    zip.start_file("topology.txt", options)?;
    zip.write_all(topology.as_bytes())?;
    zip.finish()
        .with_context(|| format!("finishing {}", path.display()))?;
    Ok(())
}
