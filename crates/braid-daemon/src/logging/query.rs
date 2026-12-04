//! `braid logs [--follow --level --since --json]` (M15 T4,
//! `docs/milestones/M15.md`): reads the rotating log directory, filters it
//! deterministically and renders human text or raw JSON lines.
//!
//! The reading surface is a pure function over the directory so tests run
//! against seeded fixtures; `run_logs_command` is the CLI shell around it.

use super::timeutil::{now_ms, parse_rfc3339_ms};
use super::writer::{ACTIVE_LOG_NAME, LOG_FILE_PREFIX};
use anyhow::{Context, Result, anyhow};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// One `braid logs` invocation's filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogsQuery {
    /// Minimum severity (`error|warn|info|debug|trace`); `None` = all.
    pub level_min: Option<String>,
    /// `--since` spec: `10m`, `2h`, `1d` or an RFC3339 UTC timestamp.
    pub since: Option<String>,
    /// `--json`: pass the raw JSON lines through instead of rendering text.
    pub json: bool,
}

/// Severity rank (higher = more severe); unknown levels fail loudly.
fn level_rank(level: &str) -> Option<u8> {
    match level.to_ascii_lowercase().as_str() {
        "trace" => Some(0),
        "debug" => Some(1),
        "info" => Some(2),
        "warn" => Some(3),
        "error" => Some(4),
        _ => None,
    }
}

/// Parses a `--since` spec into the exclusive lower bound in epoch millis.
///
/// # Errors
///
/// Returns an error for unknown specs so the CLI can surface them.
pub fn parse_since_bound(spec: &str, reference_ms: i64) -> Result<i64> {
    let spec = spec.trim();
    if let Some(value) = parse_rfc3339_ms(spec) {
        return Ok(value);
    }
    let (digits, unit) = spec.split_at(spec.len().saturating_sub(1));
    let amount: i64 = digits
        .parse()
        .map_err(|_| anyhow!("unknown --since spec {spec:?} (try 10m, 2h, 1d or RFC3339)"))?;
    let millis = match unit {
        "m" => amount * 60_000,
        "h" => amount * 3_600_000,
        "d" => amount * 86_400_000,
        _ => {
            return Err(anyhow!(
                "unknown --since spec {spec:?} (try 10m, 2h, 1d or RFC3339)"
            ));
        }
    };
    Ok(reference_ms - millis)
}

/// One event extracted from a log line (JSON shape first, text fallback).
struct LogEvent {
    /// Severity rank (`None` when the line carries no parseable level).
    level: Option<u8>,
    /// The level token as written (`error` in JSON, `ERROR` in text lines).
    level_label: String,
    ts_ms: Option<i64>,
    target: Option<String>,
    message: Option<String>,
    raw: String,
    is_json: bool,
}

fn extract_event(line: &str) -> Option<LogEvent> {
    let trimmed = line.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let message = value
            .get("fields")
            .and_then(|f| f.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let target = value
            .get("target")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let level_label = value
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string();
        let level = level_rank(&level_label);
        let ts_ms = value.get("ts_ms").and_then(Value::as_i64).or_else(|| {
            value
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_ms)
        });
        return Some(LogEvent {
            level,
            level_label,
            ts_ms,
            target,
            message,
            raw: trimmed.to_string(),
            is_json: true,
        });
    }
    // Text shape: `[ts] LEVEL target: message…`
    let body = trimmed.strip_prefix('[')?;
    let ts_end = body.find(']')?;
    let ts_ms = parse_rfc3339_ms(&body[..ts_end]);
    let rest = &body[ts_end + 1..];
    let rest = rest.trim_start();
    let (level_raw, target_message) = rest.split_once(' ')?;
    let level = level_rank(level_raw);
    let (target, message) = target_message.split_once(": ").map_or_else(
        || (target_message.trim_end_matches(':'), None),
        |(t, m)| (t, Some(m.to_string())),
    );
    Some(LogEvent {
        level,
        level_label: level_raw.to_string(),
        ts_ms,
        target: Some(target.to_string()),
        message,
        raw: trimmed.to_string(),
        is_json: false,
    })
}

/// Log files in reading order: rolled files sorted by name (== time), then
/// the active file.
fn log_files_in_order(dir: &Path) -> Vec<PathBuf> {
    let mut rolled: Vec<PathBuf> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.starts_with(LOG_FILE_PREFIX) && n != ACTIVE_LOG_NAME
                    })
                })
                .collect()
        },
    );
    rolled.sort();
    let active = dir.join(ACTIVE_LOG_NAME);
    if active.exists() {
        rolled.push(active);
    }
    rolled
}

/// Renders one event in the compact human format (`LEVEL target: message`).
fn render_text(event: &LogEvent) -> String {
    let rendered_level = if event.is_json {
        event.level_label.to_ascii_uppercase()
    } else {
        event.level_label.clone()
    };
    let target = event.target.clone().unwrap_or_else(|| "?".into());
    let message = event.message.clone().unwrap_or_default();
    format!("{rendered_level} {target}: {message}")
}

/// Applies the query filters to one directory of logs and returns the lines
/// to print, oldest first.
///
/// # Errors
///
/// Returns an error for an unreadable directory or an unknown `--since`.
pub fn select_lines(dir: &Path, query: &LogsQuery) -> Result<Vec<String>> {
    let since_bound = query
        .since
        .as_deref()
        .map(|spec| parse_since_bound(spec, now_ms()))
        .transpose()?;
    let level_floor = query.level_min.as_deref().map(|l| {
        level_rank(l)
            .ok_or_else(|| anyhow!("unknown --level {l:?} (try error, warn, info, debug, trace)"))
    });
    let level_floor = level_floor.transpose()?;
    let mut out = Vec::new();
    for path in log_files_in_order(dir) {
        let content =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        for line in content.lines() {
            let Some(event) = extract_event(line) else {
                continue;
            };
            if let Some(floor) = level_floor
                && event.level.is_none_or(|rank| rank < floor)
            {
                continue;
            }
            if let Some(bound) = since_bound
                && event.ts_ms.is_none_or(|ts| ts < bound)
            {
                continue;
            }
            if query.json {
                if event.is_json {
                    out.push(event.raw);
                } else {
                    out.push(render_text(&event));
                }
            } else {
                out.push(render_text(&event));
            }
        }
    }
    Ok(out)
}

/// Follows the active log file, returning the newly emitted (filtered) lines
/// until `stop` is signalled. Polling interval `poll_ms` keeps the test and
/// CLI behaviour identical.
///
/// # Errors
///
/// Returns an error when the log directory becomes unreadable.
pub fn select_lines_following(
    dir: &Path,
    query: &LogsQuery,
    stop: &AtomicBool,
    poll_ms: u64,
) -> Result<Vec<String>> {
    let mut seen = select_lines(dir, query)?;
    let mut emitted = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(poll_ms));
        let fresh = select_lines(dir, query)?;
        let new_lines: Vec<String> = fresh
            .into_iter()
            .skip_while(|line| seen.contains(line))
            .collect();
        emitted.extend(new_lines);
        seen = select_lines(dir, query)?;
    }
    Ok(emitted)
}

/// Runs one `braid logs …` command against the default log directory.
///
/// # Errors
///
/// Returns an error for unknown flags, unknown filter values and IO failures.
pub fn run_logs_command(args: &[String]) -> Result<()> {
    let dir = super::default_log_dir();
    run_logs_command_for_dir(args, &dir)
}

/// Runs one `braid logs …` command against an explicit directory (CLI entry
/// and tests).
///
/// # Errors
///
/// Returns an error for unknown flags, unknown filter values and IO failures.
pub fn run_logs_command_for_dir(args: &[String], dir: &Path) -> Result<()> {
    use std::io::Write as _;
    let mut query = LogsQuery::default();
    let mut follow = false;
    let mut dir_override: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--follow" => follow = true,
            "--json" => query.json = true,
            "--level" => {
                let value = iter.next().ok_or_else(|| {
                    anyhow!("--level requires a value (error|warn|info|debug|trace)")
                })?;
                query.level_min = Some(value.clone());
            }
            "--since" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow!("--since requires a value (10m, 2h, 1d, RFC3339)"))?;
                query.since = Some(value.clone());
            }
            "--dir" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow!("--dir requires a path"))?;
                dir_override = Some(PathBuf::from(value));
            }
            other => {
                return Err(anyhow!(
                    "unknown flag {other:?} (usage: braid logs [--follow] [--level L] [--since 10m] [--json] [--dir PATH])"
                ));
            }
        }
    }
    let target = dir_override.unwrap_or_else(|| dir.to_path_buf());
    let stop = AtomicBool::new(false);
    let lines = if follow {
        select_lines_following(&target, &query, &stop, 400)?
    } else {
        select_lines(&target, &query)?
    };
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    for line in &lines {
        writeln!(lock, "{line}").context("writing log lines to stdout")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LogsQuery, parse_since_bound, run_logs_command_for_dir, select_lines};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "braid-query-cmd-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn unknown_flags_and_levels_error_clearly() -> anyhow::Result<()> {
        let dir = temp_dir("errors")?;
        let unknown = run_logs_command_for_dir(&["--bogus".to_string()], &dir);
        assert!(unknown.is_err());
        let bad_level =
            run_logs_command_for_dir(&["--level".to_string(), "loud".to_string()], &dir);
        assert!(bad_level.is_err());
        let missing_value = run_logs_command_for_dir(&["--level".to_string()], &dir);
        assert!(missing_value.is_err());
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn since_bound_rejects_garbage() {
        let now = super::super::timeutil::now_ms();
        assert!(parse_since_bound("bogus", now).is_err());
        assert!(parse_since_bound("10x", now).is_err());
        assert_eq!(
            parse_since_bound("30m", now).map(|v| now - v).ok(),
            Some(1_800_000)
        );
    }

    #[test]
    fn empty_directory_yields_no_lines() -> anyhow::Result<()> {
        let dir = temp_dir("empty")?;
        let lines = select_lines(&dir, &LogsQuery::default())?;
        assert!(lines.is_empty(), "no lines from an empty directory");
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn text_fallback_is_used_when_json_requested_over_text_lines() -> anyhow::Result<()> {
        let dir = temp_dir("mixed")?;
        fs::write(
            dir.join(super::super::writer::ACTIVE_LOG_NAME),
            "[2026-12-04T08:00:00.000Z] ERROR braid_daemon::server: store open failed\n",
        )?;
        let query = LogsQuery {
            json: true,
            ..LogsQuery::default()
        };
        let lines = select_lines(&dir, &query)?;
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("ERROR"),
            "text falls back to rendered form"
        );
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
