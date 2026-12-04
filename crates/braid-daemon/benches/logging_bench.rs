//! Logging subsystem benchmark (M15, `docs/milestones/M15.md`): the redactor
//! over a realistic URL/title corpus, the format layer's event throughput and
//! the `braid logs` selection path over a seeded directory. Runs with
//! `cargo test -p braid-daemon --benches`.

use braid_daemon::logging::{
    LogFormat, LogSettings, Redactor, build,
    query::{LogsQuery, select_lines},
};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tracing::info;
use tracing::subscriber::with_default;

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "braid-logging-bench-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A realistic log corpus: tab URLs, agent titles and plain messages.
fn corpus_line(index: usize) -> (&'static str, String, String) {
    let urls = [
        "https://chat.openai.com/c/abc123?q=cargo+bench",
        "https://claude.ai/chats/9f2e?prompt=refactor",
        "https://gemini.google.com/app?hl=en&query=x",
        "https://github.com/elcoosp/context-braid/pull/42",
    ];
    let titles = [
        "Review the failing bench before merge",
        "Refactor the actor supervision loop",
        "Summarise the roadmap milestone index",
        "Fix the socket permission regression",
    ];
    let url = urls[index % urls.len()];
    let title = titles[index % titles.len()];
    (
        url,
        title.to_string(),
        format!("agent reported status {index}"),
    )
}

fn bench_redactor(rounds: u32) -> std::time::Duration {
    let redactor = Redactor::new(true, false);
    let start = Instant::now();
    for index in 0..rounds {
        let (url, title, message) = corpus_line(index as usize);
        black_box(redactor.redact_field("url", url));
        black_box(redactor.redact_field("title", &title));
        black_box(redactor.redact_str(&message));
    }
    start.elapsed()
}

fn bench_event_throughput(
    settings: &LogSettings,
    events: u32,
) -> anyhow::Result<std::time::Duration> {
    let (subscriber, guard) = build(settings)?;
    let start = Instant::now();
    with_default(subscriber, || {
        for index in 0..events {
            let (url, title, message) = corpus_line(index as usize);
            info!(url, title, "bench event: {message}");
        }
    });
    let elapsed = start.elapsed();
    drop(guard);
    Ok(elapsed)
}

fn bench_select_lines(dir: &std::path::Path, lines: usize) -> anyhow::Result<std::time::Duration> {
    let mut body = String::new();
    for index in 0..lines {
        let (_, title, message) = corpus_line(index);
        let redacted_url = format!("https://host.example#u{index:08x}");
        let _ = writeln!(
            body,
            "{{\"timestamp\":\"2026-12-04T10:00:00.000000Z\",\"ts_ms\":{index},\"level\":\"info\",\"target\":\"bench\",\"fields\":{{\"message\":\"{message}\",\"url\":\"{redacted_url}\",\"title\":\"{title}\"}}}}"
        );
    }
    fs::write(dir.join("braidd.log"), body)?;
    let start = Instant::now();
    let query = LogsQuery {
        level_min: Some("info".into()),
        ..LogsQuery::default()
    };
    let selected = select_lines(dir, &query)?;
    black_box(selected.len());
    Ok(start.elapsed())
}

/// Nanoseconds per operation: division first, so the intermediate fits an
/// `f64` exactly for realistic bench totals (no `u128 → f64` cast).
fn ns_per(total_ns: u128, operations: u64) -> f64 {
    let per_op = total_ns / u128::from(operations);
    let per_op_u64 = u64::try_from(per_op).unwrap_or(u64::MAX);
    f64::from(u32::try_from(per_op_u64).unwrap_or(u32::MAX))
}

fn main() -> anyhow::Result<()> {
    println!("== braid logging bench (M15) ==");
    let redact_ns = bench_redactor(10_000).as_nanos();
    println!(
        "redactor: {redact_ns} ns for 10k field rewrites ({:.0} ns/field)",
        ns_per(redact_ns, 10_000)
    );

    let dir = temp_dir("throughput")?;
    let settings = LogSettings {
        dir: dir.clone(),
        format: LogFormat::Json,
        default_level: "info".into(),
        module_levels: BTreeMap::default(),
        rotation_size_bytes: 64 * 1024 * 1024,
        max_total_bytes: 256 * 1024 * 1024,
        redact: true,
        debug_unsafe: false,
    };
    let emit_ns = bench_event_throughput(&settings, 10_000)?.as_nanos();
    println!(
        "event pipeline: {emit_ns} ns for 10k redacted+rotated events ({:.0} ns/event)",
        ns_per(emit_ns, 10_000)
    );

    let read_dir = temp_dir("read")?;
    let read_ns = bench_select_lines(&read_dir, 10_000)?.as_nanos();
    println!(
        "braid logs: {read_ns} ns to filter 10k JSON lines ({:.0} ns/line)",
        ns_per(read_ns, 10_000)
    );
    let _ = dir;
    let _ = read_dir;
    Ok(())
}
