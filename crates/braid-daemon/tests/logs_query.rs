//! `braid logs` — the log reading surface (M15 T4, `docs/milestones/M15.md`).
//!
//! Pins the roadmap line `ROADMAP.md` §9:
//!
//! > [M15](milestones/M15.md) — Structured logging and log hygiene (`OBS`, M)
//!
//! and the M15 task:
//!
//! > **T4.** `braid logs [--follow --level --since --json]` and Raycast
//! > "Show Logs" action.

use braid_daemon::logging::query::{
    LogsQuery, parse_since_bound, select_lines, select_lines_following,
};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "braid-m15-query-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Seed one current and one rolled JSON-lines file with known events.
fn seed_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = temp_dir(tag)?;
    let now_ms = braid_daemon::logging::now_ms();
    let rolled = format!(
        "{{\"timestamp\":\"2026-12-04T08:00:00.000000Z\",\"ts_ms\":{},\"level\":\"error\",\"target\":\"braid_daemon::server\",\"fields\":{{\"message\":\"store open failed\"}}}}\n",
        now_ms - 3 * 60 * 60 * 1000
    );
    let current = format!(
        "{{\"timestamp\":\"2026-12-04T09:00:00.000000Z\",\"ts_ms\":{},\"level\":\"warn\",\"target\":\"braid_daemon::codec\",\"fields\":{{\"message\":\"line too long\"}}}}\n{{\"timestamp\":\"2026-12-04T09:00:01.000000Z\",\"ts_ms\":{},\"level\":\"info\",\"target\":\"braid_daemon::codec\",\"fields\":{{\"message\":\"accepted connection\"}}}}\n",
        now_ms - 60 * 1000,
        now_ms - 59 * 1000
    );
    fs::write(dir.join("braidd.log.20261204-080000"), rolled)?;
    fs::write(dir.join("braidd.log"), current)?;
    Ok(dir)
}

#[test]
fn select_lines_returns_all_lines_from_all_rolls_ordered() -> anyhow::Result<()> {
    let dir = seed_dir("all")?;
    let query = LogsQuery::default();
    let lines = select_lines(&dir, &query)?;
    assert_eq!(lines.len(), 3, "current file plus rolled file: {lines:?}");
    // Oldest roll first, then the current file — chronological output.
    assert!(lines[0].contains("store open failed"));
    assert!(lines[2].contains("accepted connection"));
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn level_filter_keeps_at_least_the_requested_severity() -> anyhow::Result<()> {
    let dir = seed_dir("level")?;
    let query = LogsQuery {
        level_min: Some("warn".into()),
        ..LogsQuery::default()
    };
    let lines = select_lines(&dir, &query)?;
    assert_eq!(
        lines.len(),
        2,
        "error and warn pass, info is filtered: {lines:?}"
    );
    assert!(lines.iter().all(|l| !l.contains("accepted connection")));
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn since_filter_drops_events_older_than_the_window() -> anyhow::Result<()> {
    let dir = seed_dir("since")?;
    let query = LogsQuery {
        since: Some("10m".into()),
        ..LogsQuery::default()
    };
    let lines = select_lines(&dir, &query)?;
    assert_eq!(
        lines.len(),
        2,
        "the 3h-old rolled error is excluded: {lines:?}"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn since_accepts_hours_minutes_and_iso_timestamps() {
    let now_ms = braid_daemon::logging::now_ms();
    assert_eq!(
        parse_since_bound("10m", now_ms).map(|ms| now_ms - ms).ok(),
        Some(10 * 60 * 1000),
        "minutes"
    );
    assert_eq!(
        parse_since_bound("2h", now_ms).map(|ms| now_ms - ms).ok(),
        Some(2 * 60 * 60 * 1000),
        "hours"
    );
    assert!(parse_since_bound("1d", now_ms).is_ok(), "days");
    assert!(
        parse_since_bound("bogus", now_ms).is_err(),
        "unknown spec rejected"
    );
    assert_eq!(
        parse_since_bound("2026-12-04T08:00:00Z", now_ms).ok(),
        Some(1_796_371_200_000),
        "ISO timestamp parses to epoch millis"
    );
}

#[test]
fn json_flag_returns_raw_json_lines() -> anyhow::Result<()> {
    let dir = seed_dir("jsonflag")?;
    let query = LogsQuery {
        json: true,
        ..LogsQuery::default()
    };
    let lines = select_lines(&dir, &query)?;
    for line in &lines {
        let value: serde_json::Value = serde_json::from_str(line)?;
        assert!(value["level"].is_string());
    }
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn text_mode_renders_compact_human_lines() -> anyhow::Result<()> {
    let dir = seed_dir("text")?;
    let query = LogsQuery::default();
    let lines = select_lines(&dir, &query)?;
    let joined = lines.join("\n");
    assert!(
        joined.contains("ERROR"),
        "level is rendered in caps: {joined}"
    );
    assert!(
        joined.contains("braid_daemon::server"),
        "target preserved: {joined}"
    );
    assert!(
        joined.contains("store open failed"),
        "message preserved: {joined}"
    );
    assert!(
        !joined.contains("ts_ms"),
        "internal field not leaked into text mode"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn follow_stops_when_asked_and_reports_new_bytes() -> anyhow::Result<()> {
    use std::sync::Arc;
    let dir = seed_dir("follow")?;
    let path = dir.join("braidd.log");
    let stop = Arc::new(AtomicBool::new(false));
    // Nothing appended yet, stop set after the first poll — returns cleanly.
    let stop_for_thread = Arc::clone(&stop);
    let handle = std::thread::spawn(move || -> anyhow::Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let existing = fs::read_to_string(&path)?;
        fs::write(
            &path,
            format!(
                "{existing}{{\"timestamp\":\"2026-12-04T09:00:02.000000Z\",\"ts_ms\":0,\"level\":\"info\",\"target\":\"t\",\"fields\":{{\"message\":\"appended event\"}}}}\n"
            ),
        )?;
        stop_for_thread.store(true, Ordering::SeqCst);
        Ok(())
    });
    let emitted = select_lines_following(&dir, &LogsQuery::default(), &stop, 20)?;
    handle
        .join()
        .map_err(|_| anyhow::anyhow!("appender thread panicked"))?
        .map_err(|e| anyhow::anyhow!("appender thread failed: {e}"))?;
    assert!(
        emitted.iter().any(|l| l.contains("appended event")),
        "follow streams appended events: {emitted:?}"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}
