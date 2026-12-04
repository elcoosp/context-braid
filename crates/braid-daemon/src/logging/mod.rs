//! Structured logging (M15, `docs/milestones/M15.md`): the daemon's
//! subscriber stack replaces ad-hoc `/tmp` logs with private, rotated,
//! redacted files under `~/Library/Logs/ContextBraid`.
//!
//! Public seams:
//! - [`LogSettings`] / [`build`] / [`init`] — construction and installation
//!   of the subscriber (`build` returns a scoped subscriber for tests; `init`
//!   installs the process-wide default for the daemon).
//! - [`RotatingWriter`] / [`enforce_total_budget`] — the size+age rotation
//!   and the A2 footprint cap.
//! - [`Redactor`] / [`hash8`] — the A1 redaction contract.
//! - [`query`] — the `braid logs` reading surface (T4).
//!
//! `ROADMAP.md` §9 pins the milestone:
//! > [M15](docs/milestones/M15.md) — Structured logging and log hygiene
//! > (`OBS`, M)

pub mod format;
pub mod query;
pub mod redact;
pub mod timeutil;
pub mod writer;

pub use braid_model::config::LogFormat;
use braid_model::config::LogsConfig;
pub use format::FormatLayer;
pub use query::LogsQuery;
pub use redact::{Redactor, hash8, is_sensitive_field};
pub use timeutil::now_ms;
pub use writer::{ACTIVE_LOG_NAME, RotatingWriter, enforce_total_budget, ensure_private_dir};

use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::EnvFilter;
use tracing_subscriber::layer::SubscriberExt as _;

/// The subscriber produced by [`build`]: registry → env filter → redacting
/// formatter over the non-blocking rotating writer, boxed so tests can
/// install it with `with_default` without naming the layered types.
pub type BuiltSubscriber = Box<dyn tracing::Subscriber + Send + Sync>;

/// Fully resolved logging settings for one daemon run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSettings {
    /// Log directory (private, 0700).
    pub dir: PathBuf,
    /// Text or JSON lines (M15 T1).
    pub format: braid_model::config::LogFormat,
    /// Default minimum level for modules without an override.
    pub default_level: String,
    /// Per-target level overrides (M15 T1 "per-module levels via config").
    pub module_levels: BTreeMap<String, String>,
    /// Per-file rotation threshold in bytes.
    pub rotation_size_bytes: u64,
    /// A2: total footprint cap in bytes (default 50 MB).
    pub max_total_bytes: u64,
    /// A1: redact URLs, titles and prompts.
    pub redact: bool,
    /// M15 T2: the persisted `--debug-unsafe` bypass.
    pub debug_unsafe: bool,
}

impl LogSettings {
    /// Builds settings from the `[logs]` config section plus the CLI-side
    /// `--debug-unsafe` flag (the flag ORs with the persisted value).
    #[must_use]
    pub fn from_config(config: &LogsConfig, debug_unsafe_flag: bool) -> Self {
        let dir = config
            .dir
            .as_ref()
            .map_or_else(default_log_dir, PathBuf::from);
        Self {
            dir,
            format: config.format,
            default_level: config.default_level.clone(),
            module_levels: config.module_levels.clone(),
            rotation_size_bytes: u64::from(config.rotation_size_mb) * 1024 * 1024,
            max_total_bytes: u64::from(config.max_total_mb) * 1024 * 1024,
            redact: config.redact,
            debug_unsafe: config.debug_unsafe || debug_unsafe_flag,
        }
    }
}

/// The default log directory: `CONTEXT_BRAID_LOG_DIR` (tests and advanced
/// setups) wins, otherwise `~/Library/Logs/ContextBraid` (the documented,
/// private location — never the world-readable `/tmp` the M0 audit found).
#[must_use]
pub fn default_log_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("CONTEXT_BRAID_LOG_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library")
        .join("Logs")
        .join("ContextBraid")
}

/// Builds the `EnvFilter` for one settings snapshot: `RUST_LOG` wins when
/// set (M15 T1 "via config/`RUST_LOG`"), otherwise the config default level
/// plus per-module overrides. Invalid directives are dropped silently — the
/// config layer already reports them via `[logs]` validation.
#[must_use]
fn build_env_filter(settings: &LogSettings) -> EnvFilter {
    if let Ok(raw) = std::env::var("RUST_LOG")
        && !raw.trim().is_empty()
    {
        return EnvFilter::new(raw);
    }
    let mut directives = vec![settings.default_level.clone()];
    for (target, level) in &settings.module_levels {
        directives.push(format!("{target}={level}"));
    }
    EnvFilter::new(directives.join(","))
}

/// Builds (but does not install) the full logging stack for one settings
/// snapshot: rotating writer → non-blocking worker → env filter → redacting
/// formatter. The [`WorkerGuard`] must be dropped only when the process is
/// shutting down (it flushes the worker queue).
///
/// # Errors
///
/// Returns an error when the log directory or the active file cannot be
/// prepared (the daemon refuses to start rather than losing logs).
pub fn build(settings: &LogSettings) -> Result<(BuiltSubscriber, WorkerGuard)> {
    let rotating = RotatingWriter::new(
        &settings.dir,
        settings.rotation_size_bytes,
        settings.max_total_bytes,
    )?;
    let (non_blocking, guard) = tracing_appender::non_blocking(rotating);
    let format_layer = FormatLayer::new(
        non_blocking,
        settings.format == braid_model::config::LogFormat::Json,
        Redactor::new(settings.redact, settings.debug_unsafe),
    );
    let filter = build_env_filter(settings);
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(format_layer);
    Ok((Box::new(subscriber) as BuiltSubscriber, guard))
}

/// Installs the process-wide subscriber for the daemon and enforces the
/// budget up front. Returns the worker guard (keep it alive for the whole
/// process) — `None` when a global subscriber already exists (double init in
/// one process keeps the first one, by design).
///
/// # Errors
///
/// Returns an error when the log directory cannot be prepared.
pub fn init(settings: &LogSettings) -> Result<Option<WorkerGuard>> {
    let (subscriber, guard) = build(settings)?;
    match tracing::subscriber::set_global_default(subscriber) {
        Ok(()) => Ok(Some(guard)),
        Err(_) => Ok(None),
    }
}

/// Renders one JSON log line into the redacted compact form — used by the
/// doctor bundle (M16 T3) to carry "last N log lines (redacted)" through the
/// same A1 contract as the pipeline itself.
#[must_use]
pub fn redact_log_line(line: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return line.trim().to_string();
    };
    let redactor = Redactor::new(true, false);
    let Value::Object(mut object) = value else {
        return line.trim().to_string();
    };
    if let Some(fields) = object.get_mut("fields")
        && let Some(map) = fields.as_object_mut()
    {
        for (name, value) in map.iter_mut() {
            if let Some(raw) = value.as_str() {
                *value = Value::from(redactor.redact_field(name, raw));
            }
        }
    }
    Value::Object(object).to_string()
}

/// The last `count` redacted log lines of the directory, oldest first
/// (M16 T3 bundle input; M15 supplies the redaction contract).
///
/// # Errors
///
/// Returns an error when the directory exists but cannot be read.
pub fn last_redacted_lines(dir: &Path, count: usize) -> Result<Vec<String>> {
    let all = query::select_lines(dir, &LogsQuery::default())
        .context("reading logs for the doctor bundle")?;
    Ok(all.into_iter().rev().take(count).rev().collect())
}
