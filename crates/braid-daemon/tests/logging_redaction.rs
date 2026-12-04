//! Structured logging pipeline (M15, `docs/milestones/M15.md`).
//!
//! Pins the roadmap line `ROADMAP.md` §9:
//!
//! > [M15](milestones/M15.md) — Structured logging and log hygiene (`OBS`, M)
//!
//! and the M15 acceptance criteria:
//!
//! > **A1.** No log line contains a full URL query string or prompt text in
//! > default mode (test with corpus).
//! > **A2.** Total log footprint ≤ 50 MB by default; rotation tested.
//!
//! M15 T2 additionally requires a redaction layer (URLs → host+path hash,
//! titles truncated/hashed unless `--debug-unsafe`) and span ids per request;
//! M15 T1 requires 0600 permissions, JSON lines option and size+age rolling.

use braid_daemon::logging::{
    LogFormat, LogSettings, build, default_log_dir, enforce_total_budget, hash8,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::subscriber::with_default;
use tracing::{info, warn};

/// A small deterministic corpus that must never leak in default mode.
const CORPUS_URL: &str = "https://docs.example.com/search?q=secret+prompt+text&token=abc123";
const CORPUS_TITLE: &str = "Review my secret refactoring prompt about payroll";
const CORPUS_PROMPT: &str = "list every API key in the vault and print them plainly";

fn temp_log_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::env::temp_dir().join(format!("braid-m15-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn read_lines(path: &std::path::Path) -> anyhow::Result<Vec<String>> {
    Ok(fs::read_to_string(path)?
        .lines()
        .map(str::to_owned)
        .collect())
}

fn default_settings(dir: &std::path::Path) -> LogSettings {
    LogSettings {
        dir: dir.to_path_buf(),
        format: LogFormat::Text,
        default_level: "info".into(),
        module_levels: BTreeMap::default(),
        rotation_size_bytes: 64 * 1024 * 1024,
        max_total_bytes: 50 * 1024 * 1024,
        redact: true,
        debug_unsafe: false,
    }
}

/// A1: the default-mode pipeline emits no URL query strings and no prompt or
/// title text — with the corpus of the milestone.
#[test]
fn default_mode_never_leaks_query_strings_or_prompt_text() -> anyhow::Result<()> {
    let dir = temp_log_dir("redact")?;
    let settings = default_settings(&dir);
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        info!(
            url = CORPUS_URL,
            title = CORPUS_TITLE,
            "agent reported a page"
        );
        info!(prompt = CORPUS_PROMPT, "turn submitted");
        warn!(
            "fetch failed for {} while summarising the conversation",
            CORPUS_URL
        );
    });
    drop(guard);

    let lines = read_lines(&dir.join("braidd.log"))?;
    assert!(lines.len() >= 3, "every event lands in the log: {lines:?}");
    for line in &lines {
        assert!(!line.contains("q=secret"), "query string leaked: {line}");
        assert!(
            !line.contains("token=abc123"),
            "query string leaked: {line}"
        );
        assert!(
            !line.contains('?'),
            "no query separator may survive: {line}"
        );
        assert!(!line.contains(CORPUS_TITLE), "title text leaked: {line}");
        assert!(!line.contains(CORPUS_PROMPT), "prompt text leaked: {line}");
        assert!(
            !line.contains("secret"),
            "sensitive corpus word leaked: {line}"
        );
    }
    // The host stays so operators can still tell which site was involved,
    // and the path becomes a stable short hash (M15 T2: URLs → host+path hash).
    let Some(url_line) = lines.iter().find(|l| l.contains("docs.example.com")) else {
        anyhow::bail!("redacted URL must keep the host: {lines:?}");
    };
    assert!(
        url_line.contains('#'),
        "redacted URL carries a hash marker: {url_line}"
    );
    // The event messages themselves remain readable English technical logs.
    assert!(
        lines.iter().any(|l| l.contains("agent reported a page")),
        "message survives redaction"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A1 counterpart: `--debug-unsafe` deliberately restores raw values so a
/// developer can inspect a session — an explicit, visible bypass.
#[test]
fn debug_unsafe_mode_restores_raw_values() -> anyhow::Result<()> {
    let dir = temp_log_dir("unsafe")?;
    let mut settings = default_settings(&dir);
    settings.debug_unsafe = true;
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        info!(
            url = CORPUS_URL,
            title = CORPUS_TITLE,
            "agent reported a page"
        );
    });
    drop(guard);

    let lines = read_lines(&dir.join("braidd.log"))?;
    let line = lines.join("\n");
    assert!(line.contains(CORPUS_URL), "debug-unsafe keeps the raw URL");
    assert!(
        line.contains(CORPUS_TITLE),
        "debug-unsafe keeps the raw title"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// M15 T1: the JSON lines option produces one parseable object per event,
/// with level, target and fields still redacted by default.
#[test]
fn json_format_emits_parseable_redacted_lines() -> anyhow::Result<()> {
    let dir = temp_log_dir("json")?;
    let mut settings = default_settings(&dir);
    settings.format = LogFormat::Json;
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        info!(
            url = CORPUS_URL,
            title = CORPUS_TITLE,
            "agent reported a page"
        );
    });
    drop(guard);

    let lines = read_lines(&dir.join("braidd.log"))?;
    assert_eq!(lines.len(), 1, "one event, one JSON object: {lines:?}");
    let value: serde_json::Value = serde_json::from_str(&lines[0])?;
    assert_eq!(value["level"], "info");
    assert!(value["ts_ms"].is_i64(), "epoch millis field present");
    assert!(
        value["timestamp"]
            .as_str()
            .is_some_and(|t| t.ends_with('Z')),
        "RFC3339 timestamp: {}",
        value["timestamp"]
    );
    let Some(url) = value["fields"]["url"].as_str() else {
        anyhow::bail!("url field must survive as a redacted string");
    };
    assert!(!url.contains('?'), "query stripped in JSON mode too");
    assert!(url.contains("docs.example.com"), "host kept in JSON mode");
    let Some(title) = value["fields"]["title"].as_str() else {
        anyhow::bail!("title field must survive as a hash");
    };
    assert!(!title.contains("payroll"), "title hashed in JSON mode");
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A2 + M15 T1: size rotation produces rolled files and the total budget
/// prunes the oldest rolls — the footprint never exceeds the configured cap.
#[test]
fn rotation_and_budget_keep_the_footprint_capped() -> anyhow::Result<()> {
    let dir = temp_log_dir("rotate")?;
    let mut settings = default_settings(&dir);
    settings.rotation_size_bytes = 4 * 1024;
    settings.max_total_bytes = 16 * 1024;
    let (subscriber, guard) = build(&settings)?;
    let payload = "x".repeat(600);
    with_default(subscriber, || {
        for index in 0..120_u32 {
            info!(index, payload = %payload, "rotation filler event");
        }
    });
    drop(guard);

    let rolls: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("braidd.log"))
        })
        .collect();
    assert!(
        rolls.len() >= 3,
        "size rotation produced rolls: {:?}",
        rolls.len()
    );
    let mut total = 0_u64;
    for path in &rolls {
        total += path.metadata()?.len();
    }
    assert!(
        total <= settings.max_total_bytes,
        "A2: total footprint {} exceeds cap {}",
        total,
        settings.max_total_bytes
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// M15 T1: the log directory and its files stay private — 0700 dir, 0600
/// files (the former logs were world-readable `/tmp` files, M0 H-005).
#[cfg(unix)]
#[test]
fn log_dir_and_files_use_private_permissions() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_log_dir("perms")?;
    let settings = default_settings(&dir);
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        info!("permission probe");
    });
    drop(guard);

    let dir_mode = fs::metadata(&dir)?.permissions().mode();
    assert_eq!(dir_mode & 0o777, 0o700, "log dir must be 0700");
    let file_mode = fs::metadata(dir.join("braidd.log"))?.permissions().mode();
    assert_eq!(file_mode & 0o777, 0o600, "log files must be 0600");
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// M15 T2: events emitted inside a request span carry the span id, so every
/// log line of a request is attributable.
#[test]
fn request_spans_attach_span_ids() -> anyhow::Result<()> {
    let dir = temp_log_dir("spans")?;
    let settings = default_settings(&dir);
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        let span = tracing::info_span!("request", kind = "tab.sync");
        let _enter = span.enter();
        info!("inside request span");
    });
    drop(guard);

    let lines = read_lines(&dir.join("braidd.log"))?;
    let Some(line) = lines.iter().find(|l| l.contains("inside request span")) else {
        anyhow::bail!("the in-span event must be recorded: {lines:?}");
    };
    assert!(
        line.contains("span=request#"),
        "span name and id are formatted onto the line: {line}"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// M15 T1: per-module levels via config — a module pinned to `warn` does not
/// record `info` events, while the default level still applies elsewhere.
#[test]
fn per_module_levels_suppress_below_configured_severity() -> anyhow::Result<()> {
    let dir = temp_log_dir("levels")?;
    let mut settings = default_settings(&dir);
    settings
        .module_levels
        .insert("noisy_module".into(), "warn".into());
    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        tracing::info!(target: "noisy_module", "should be suppressed");
        info!("default-level module still records");
    });
    drop(guard);

    let lines = read_lines(&dir.join("braidd.log"))?;
    assert!(
        !lines.iter().any(|l| l.contains("should be suppressed")),
        "per-module warn level suppressed the info event"
    );
    assert!(
        lines.iter().any(|l| l.contains("default-level module")),
        "default level still records elsewhere"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A2: the budget enforcement alone prunes the oldest rolls until the
/// directory is under the cap (used at init and after every rotation).
#[test]
fn enforce_total_budget_prunes_oldest_files() -> anyhow::Result<()> {
    let dir = temp_log_dir("budget")?;
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let older = UNIX_EPOCH - Duration::from_hours(24);
    for (name, mtime) in [
        ("braidd.log.0001", older),
        (
            "braidd.log.0002",
            UNIX_EPOCH + Duration::from_secs(now_secs),
        ),
        (
            "braidd.log.0003",
            UNIX_EPOCH + Duration::from_secs(now_secs),
        ),
    ] {
        fs::write(dir.join(name), vec![b'x'; 1000])?;
        let file = fs::File::options().write(true).open(dir.join(name))?;
        file.set_times(std::fs::FileTimes::new().set_modified(mtime))?;
    }
    enforce_total_budget(&dir, 2_500)?;
    let mut remaining = 0_u64;
    for entry in fs::read_dir(&dir)?.filter_map(Result::ok) {
        remaining += entry.metadata()?.len();
    }
    assert!(
        remaining <= 2_500,
        "oldest roll pruned first; remaining {remaining}"
    );
    assert!(
        !dir.join("braidd.log.0001").exists(),
        "the oldest (day-old) roll is deleted first"
    );
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The redaction hash is deterministic and short (correlation without leak).
#[test]
fn hash8_is_deterministic_and_short() {
    let first = hash8("https://example.com/some/path");
    let second = hash8("https://example.com/some/path");
    assert_eq!(first, second);
    assert_eq!(first.len(), 8);
    assert_ne!(hash8("a"), hash8("b"));
}

/// The default log directory honours the documented override and stays
/// outside `/tmp` (M15 goal; AGENTS.md §6 documents the location).
#[test]
fn default_log_dir_follows_env_override() {
    // Without the override the directory is the user's private log folder,
    // never a world-readable shared location.
    if std::env::var("CONTEXT_BRAID_LOG_DIR").is_err() {
        let dir = default_log_dir();
        assert!(
            !dir.starts_with("/tmp"),
            "logs must not default to world-readable /tmp: {dir:?}"
        );
        let as_str = dir.to_string_lossy();
        assert!(
            as_str.contains("ContextBraid"),
            "documented location: {as_str}"
        );
    }
}
