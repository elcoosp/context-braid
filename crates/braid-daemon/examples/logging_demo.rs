//! Structured-logging demo (M15, `docs/milestones/M15.md`): builds the full
//! redacting, rotating subscriber against a scratch directory, emits the
//! milestone's corpus through the real pipeline, and prints what actually
//! landed on disk.
//!
//! Run with: `cargo run -p braid-daemon --example logging_demo`.
//!
//! The demo shows the M15 contract end to end:
//! 1. `[logs]` settings become a `LogSettings` snapshot (rotation, JSON,
//!    per-module levels, redaction);
//! 2. a URL with a query string, an agent title and a prompt are recorded
//!    through `tracing` — and the on-disk line carries no query string and
//!    no title/prompt text (A1), only hosts and stable short hashes;
//! 3. `braid logs`-style selection reads the directory back chronologically.

use braid_daemon::logging::{
    LogSettings, build,
    query::{LogsQuery, select_lines},
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;
use tracing::subscriber::with_default;

fn main() -> anyhow::Result<()> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir =
        std::env::temp_dir().join(format!("braid-logging-demo-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir)?;

    let settings = LogSettings {
        dir: dir.clone(),
        format: braid_model::config::LogFormat::Text,
        default_level: "info".into(),
        module_levels: BTreeMap::default(),
        rotation_size_bytes: 64 * 1024 * 1024,
        max_total_bytes: 50 * 1024 * 1024,
        redact: true,
        debug_unsafe: false,
    };

    let (subscriber, guard) = build(&settings)?;
    with_default(subscriber, || {
        info!(
            url = "https://chat.openai.com/c/abc?q=secret+prompt",
            title = "Review my payroll refactor prompt",
            "agent reported a page"
        );
        info!(prompt = "list every API key in the vault", "turn submitted");
        info!("plain technical message: rotation armed, 0600 perms set");
    });
    drop(guard);

    println!("log directory: {}", dir.display());
    let lines = select_lines(&dir, &LogsQuery::default())?;
    println!("braid logs view ({} lines):", lines.len());
    for line in &lines {
        println!("  {line}");
    }
    let leaked: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("q=secret") || l.contains("payroll") || l.contains("vault"))
        .collect();
    if leaked.is_empty() {
        println!("redaction verified: no query strings, titles or prompt text on disk (M15 A1)");
    } else {
        anyhow::bail!("redaction leak detected: {leaked:?}");
    }
    let _ = PathBuf::clone(&dir);
    Ok(())
}
