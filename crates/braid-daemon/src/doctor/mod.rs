//! `braid doctor` (M16, `docs/milestones/M16.md`): one command that checks
//! the whole installation and produces a redacted support bundle.
//!
//! > **A1.** Every failure class listed above has at least one test and one
//! > human-readable remedy in 7 locales.
//! > **A2.** Bundle contains no tokens, URLs with queries, prompt text, or
//! > absolute home paths (verified by scanner test).
//! > **A3.** `doctor --fix` is idempotent.
//!
//! Every check returns the M16 T2 shape `{id, status, evidence, remedy_id}`;
//! remedies are executable (`--fix`) only where they are safe (filesystem
//! permission repair), otherwise they name the manual step in the user's
//! locale. Platform-limited classes answer an honest `Skipped` (INV-15: the
//! UI never guesses silently) instead of pretending a result.

pub mod bundle;
pub mod checks;
pub mod drop_transports_check;
pub mod fix;
// M97 T2: the stale-grant check (the mechanical source-budget split).
pub mod permissions_stale_check;

use anyhow::Result;
use braid_model::BraidConfig;
use braid_platform::PlatformHandles;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The outcome of one doctor check (M16 T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// Healthy.
    Pass,
    /// Working, but degraded or at risk.
    Warn,
    /// Broken and in need of the remedy.
    Fail,
    /// Honestly unanswerable on this platform/installation (INV-15).
    Skipped,
}

/// One check's result: `{id, status, evidence, remedy_id}` (M16 T2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub status: CheckStatus,
    /// Concrete, non-sensitive evidence (paths relative where possible).
    pub evidence: String,
    /// Remedy key into the localized catalogue; `None` for full health.
    pub remedy_id: Option<String>,
}

/// Everything a doctor run inspects, pinned to explicit inputs so tests and
/// the CLI agree (no process-environment reads inside the checks).
#[derive(Clone)]
pub struct DoctorContext {
    /// The effective configuration (socket path, repos root).
    pub config: BraidConfig,
    /// Platform capability handles (Accessibility probe, clock).
    pub handles: PlatformHandles,
    /// The rotating-log directory (M15).
    pub log_dir: PathBuf,
    /// The user's home directory (launch agents, browser manifests).
    pub home_dir: PathBuf,
    /// `PATH`-style search path for external tools (`git`, `gh`, `codesign`).
    pub search_path: String,
    /// Wall-clock now (epoch millis) — injected so skew tests are
    /// deterministic.
    pub now_ms: i64,
    /// The config file to carry (redacted) into the bundle.
    pub config_path: Option<PathBuf>,
    /// Extra literal secret values to scrub from the bundle (drop inbox
    /// tokens etc. are not part of `config.toml`).
    pub secrets_to_scrub: Vec<String>,
    /// The `drop.json` path the M74 credential audit reads (M74 A1); `None`
    /// when the data directory is unavailable.
    pub drop_config_path: Option<PathBuf>,
    /// The secret store the M74 audit consults (Keychain-backed on macOS,
    /// session-only elsewhere).
    pub secret_store: Option<std::sync::Arc<dyn braid_platform::secrets::SecretStore>>,
}

/// One `braid doctor` invocation's flags.
#[derive(Debug, Clone, Default)]
pub struct DoctorOptions {
    /// `--fix`: apply the safe executable remedies (A3: idempotent).
    pub fix: bool,
    /// `--bundle`: write the redacted support bundle (T3).
    pub bundle: bool,
    /// Where to write the bundle (default: a timestamped path in the cwd).
    pub bundle_path: Option<PathBuf>,
    /// `--json`: machine-readable output.
    pub json: bool,
}

/// Runs the whole check suite (M16 T1) — see [`checks::run_all`].
///
/// # Errors
///
/// Returns an error only when the fix phase or the bundle writer fails; the
/// checks themselves are total (every class yields a `CheckResult`).
pub fn run_doctor(context: &DoctorContext, options: &DoctorOptions) -> Result<Vec<CheckResult>> {
    run_doctor_with_repairs(context, options).map(|(results, _)| results)
}

/// [`run_doctor`] that also returns the auto-repairs `--fix` applied (M165
/// T2 "with user-visible logs": the CLI prints each one).
///
/// # Errors
///
/// Returns an error only when the fix phase or the bundle writer fails; the
/// checks themselves are total (every class yields a `CheckResult`).
pub fn run_doctor_with_repairs(
    context: &DoctorContext,
    options: &DoctorOptions,
) -> Result<(Vec<CheckResult>, Vec<fix::Repair>)> {
    let mut results = checks::run_all(context);
    let mut repairs = Vec::new();
    if options.fix {
        repairs = fix::apply(context, &results)?;
        // A3: re-run so the reported state reflects the fixed installation.
        let fixed = checks::run_all(context);
        for result in fixed {
            if let Some(existing) = results.iter_mut().find(|r| r.id == result.id)
                && existing.status != result.status
            {
                *existing = result;
            }
        }
    }
    if options.bundle {
        let bundle_path = bundle_path_for(context, options);
        bundle::write_bundle(context, results.as_slice(), &bundle_path)?;
    }
    Ok((results, repairs))
}

/// Runs one `braid doctor …` command against the real installation: the
/// effective config, the platform handles and the M15 log directory.
///
/// # Errors
///
/// Returns an error for unknown flags and for bundle write failures.
pub fn run_cli_command(args: &[String]) -> Result<()> {
    let mut options = DoctorOptions::default();
    let mut out_path: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--fix" => options.fix = true,
            "--bundle" => options.bundle = true,
            "--json" => options.json = true,
            "--out" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--out requires a path"))?;
                out_path = Some(PathBuf::from(value));
            }
            other => {
                return Err(anyhow::anyhow!(
                    "unknown flag {other:?} (usage: braid doctor [--fix] [--bundle [--out PATH]] [--json])"
                ));
            }
        }
    }
    options.bundle_path = out_path;
    let context = cli_context()?;
    let (results, repairs) = run_doctor_with_repairs(&context, &options)?;
    // M165 T2: every auto-repair is logged for the user (stdout and the
    // rotating log) — a silent fix is indistinguishable from a no-op.
    for repair in &repairs {
        let line = format!("repaired {} — {}", repair.check_id, repair.detail);
        println!("{line}");
        tracing::info!(target: "doctor", "{line}");
    }
    if options.json {
        use std::io::Write as _;
        let stdout = std::io::stdout();
        let mut lock = stdout.lock();
        writeln!(lock, "{}", serde_json::to_string_pretty(&results)?)?;
    } else {
        for result in &results {
            let status = match result.status {
                CheckStatus::Pass => "ok",
                CheckStatus::Warn => "warn",
                CheckStatus::Fail => "fail",
                CheckStatus::Skipped => "skip",
            };
            let remedy = result.remedy_id.as_deref().map_or(String::new(), |id| {
                format!(" — {}", remedy_text(id, &current_locale()))
            });
            println!("[{status}] {} — {}{remedy}", result.id, result.evidence);
        }
    }
    if options.bundle {
        if let Some(path) = &options.bundle_path {
            println!("bundle written to {}", path.display());
        } else {
            println!(
                "bundle written to {}",
                bundle_path_for(&context, &options).display()
            );
        }
    }
    Ok(())
}

/// The doctor's view of the live installation.
fn cli_context() -> Result<DoctorContext> {
    let config_path = BraidConfig::config_path()?;
    let config = BraidConfig::load_from(&config_path)?;
    Ok(DoctorContext {
        config,
        handles: braid_platform::default_handles(),
        log_dir: crate::logging::default_log_dir(),
        home_dir: dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")),
        search_path: std::env::var("PATH").unwrap_or_default(),
        now_ms: crate::logging::now_ms(),
        config_path: Some(config_path),
        secrets_to_scrub: Vec::new(),
        drop_config_path: crate::drop_inbox::drop_config_path(),
        secret_store: Some(braid_platform::secrets::default_secret_store()),
    })
}

/// The effective UI locale (fall back to English).
fn current_locale() -> String {
    std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "en".to_string())
}

/// The bundle output path: explicit `--out`, else a timestamped default.
fn bundle_path_for(context: &DoctorContext, options: &DoctorOptions) -> PathBuf {
    if let Some(path) = &options.bundle_path {
        return path.clone();
    }
    let stamp = context.now_ms;
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(format!("contextbraid-doctor-{stamp}.zip"))
}

/// The localized, human-readable remedy for one remedy id.
#[must_use]
pub fn remedy_text(remedy_id: &str, locale: &str) -> String {
    crate::_rust_i18n_translate(locale, remedy_id).to_string()
}

/// Whether the remedy is executable by `--fix` (M16 T2: "where safe";
/// M47 adds the manifest regeneration, byte-deterministic → idempotent).
#[must_use]
pub fn remedy_is_fixable(remedy_id: &str) -> bool {
    matches!(
        remedy_id,
        "remedy.perms.run_dir" | "remedy.perms.logs" | "remedy.manifests.missing"
    )
}

/// The remedy id for a check id (the checks' single source of truth).
#[must_use]
pub fn remedy_for(check_id: &str) -> Option<&'static str> {
    match check_id {
        "daemon.alive" => Some("remedy.daemon.not_running"),
        "run.permissions" => Some("remedy.perms.run_dir"),
        "logs.permissions" => Some("remedy.perms.logs"),
        "launch.agent" => Some("remedy.launch.agent"),
        "binary.signature" => Some("remedy.signature.invalid"),
        "update.selfcheck" => Some("remedy.update.rollback"),
        "host.manifests" => Some("remedy.manifests.missing"),
        "tcc.accessibility" => Some("remedy.tcc.accessibility"),
        "tcc.screen_capture" => Some("remedy.tcc.screen_capture"),
        // M97 T2: the stale-grant check guides re-grant after an update.
        "tcc.stale" => Some("remedy.tcc.stale"),
        // M111 T3: the notification-authorization grant guidance.
        "notifications.authorization" => Some("remedy.notifications.auth"),
        "forge.credentials" => Some("remedy.forge.credentials"),
        "repos.root" => Some("remedy.repos.root"),
        "tools.git" => Some("remedy.tools.git"),
        "tools.gh" => Some("remedy.tools.gh"),
        "disk.space" => Some("remedy.disk.space"),
        // M156 T3: the low-disk remedy names the cleanup (14 locales).
        "storage.low_disk" => Some("remedy.storage.low_disk"),
        "clock.skew" => Some("remedy.clock.skew"),
        "crash.loop" => Some("remedy.crash.safe_mode"),
        "drop.transports" => Some("remedy.drop.transport"),
        "drop.sessions" => Some("remedy.drop.sessions"),
        "drop.rotation" => Some("remedy.drop.rotation"),
        _ => None,
    }
}

pub use checks::find_program;

/// Expands a leading `~` against `home` (the config stores `~/Documents/…`).
pub(crate) fn expand_home(raw: &str, home: &std::path::Path) -> PathBuf {
    if let Some(stripped) = raw.strip_prefix("~/") {
        return home.join(stripped);
    }
    PathBuf::from(raw)
}
