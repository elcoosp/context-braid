//! The Claude Code integration via hooks (M55, `docs/milestones/M55.md`,
//! `docs/asp.md` §8): map Claude Code's hook events onto ASP reports and
//! install/uninstall the hook entries in the user's `~/.claude/settings.json`
//! with backup, diff preview and byte-for-byte restore.
//!
//! Design points the milestone pins:
//! - **T1** `braid integrate claude-code` merges hook entries into the
//!   user's settings — backup (`<settings>.contextbraid.bak`), diff preview
//!   (`preview_settings`) and uninstall (`uninstall_settings`, A2 byte-for-
//!   byte restore). The hook command pins the absolute `braid` binary path
//!   at install time (T4: hooks run arbitrary commands — the pinned path is
//!   the signed binary, never a PATH lookup).
//! - **T2** the event → state mapping covers sub-agents (`SubagentStop`
//!   never ends the parent's turn) and concurrent sessions (each hook
//!   payload carries its own `session_id`; the daemon tracks them
//!   separately). The `cwd` travels as the ASP location hint so the daemon
//!   resolves the repository through the git root.
//! - **T3** notification events surface the localized "needs permission"
//!   template with a truncated, redacted command preview
//!   ([`redact_preview`]) — the cockpit title is user-facing (INV-07).
//! - **T4** hooks run arbitrary commands, so the mapper **never fails its
//!   caller**: every failure path collapses into a silent skip and exit 0
//!   ([`HookOutcome::Skipped`]), and the mapping tests run on recorded
//!   payload fixtures (`tests/fixtures/claude-code/`).

use crate::query::{self, DaemonClient};
use anyhow::{Context, Result};
use braid_proto::v2::{AspReportParams, AspReportResult, AspState};
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The hook events the integration registers (T2). Session/turn work maps
/// to `working`; permission prompts to `needs_attention`; turn end to
/// `completed`; session end to `idle`; sub-agent stops keep the parent
/// session `working`.
pub const HOOK_EVENTS: [&str; 8] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SubagentStop",
    "SessionEnd",
];

/// The agent id the integration reports under (`docs/asp.md` §3).
pub const CLAUDE_CODE_AGENT: &str = "claude-code";

/// The suffix of the backup file `install_settings` writes before the first
/// merge (`<settings>.contextbraid.bak`).
const BACKUP_SUFFIX: &str = ".contextbraid.bak";

/// Bound of the redacted notification preview (M55 T3).
const PREVIEW_MAX_CHARS: usize = 80;

/// One mapped ASP report (M55 T2): exactly the fields `asp.report` carries,
/// parsed from one hook payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReport {
    pub state: AspState,
    pub agent: String,
    pub session_id: String,
    pub repo: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub progress: Option<braid_proto::v2::AspProgress>,
    pub url: Option<String>,
}

impl HookReport {
    /// Builds the wire params for the `asp.report` method.
    #[must_use]
    pub fn to_params(&self) -> AspReportParams {
        AspReportParams {
            state: self.state,
            agent: self.agent.clone(),
            session_id: self.session_id.clone(),
            repo: self.repo.clone(),
            cwd: self.cwd.clone(),
            title: self.title.clone(),
            progress: self.progress.clone(),
            url: self.url.clone(),
            branch: None,
            focused: None,
        }
    }

    /// Delivers the report over the daemon socket. A hook must never fail
    /// its caller: an unreachable or refusing daemon is a clean
    /// [`HookOutcome::Skipped`], never an error (M55 T4).
    #[must_use]
    pub fn deliver(socket: &Path, report: &HookReport) -> HookOutcome {
        let Ok(mut client) = DaemonClient::connect(socket) else {
            return HookOutcome::Skipped; // daemon absent: silent no-op.
        };
        let delivered = client
            .request::<AspReportParams, AspReportResult>("asp.report", &report.to_params())
            .is_ok();
        if delivered {
            HookOutcome::Delivered
        } else {
            HookOutcome::Skipped
        }
    }
}

/// The outcome of one hook delivery (M55 T4): delivered, or a clean skip —
/// hooks must never block Claude Code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookOutcome {
    /// The daemon accepted the report.
    Delivered,
    /// The daemon is absent or refused the report: the hook is a no-op.
    Skipped,
}

impl HookOutcome {
    /// Whether the report reached the daemon.
    #[must_use]
    pub fn delivered(&self) -> bool {
        matches!(self, Self::Delivered)
    }
}

/// Truncates and redacts a notification message for the cockpit title
/// (M55 T3): control characters collapse, credential-shaped assignments
/// (`token=`, `password=`, …) lose their values, and the result is bounded.
#[must_use]
pub fn redact_preview(message: &str) -> String {
    const CREDENTIAL_PREFIXES: [&str; 6] = [
        "token=",
        "password=",
        "secret=",
        "apikey=",
        "api_key=",
        "bearer=",
    ];
    let mut words = Vec::new();
    for word in message.split_whitespace() {
        let lower = word.to_lowercase();
        if CREDENTIAL_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            words.push("<redacted>");
        } else {
            words.push(word);
        }
    }
    let joined = words.join(" ");
    let truncated: String = joined.chars().take(PREVIEW_MAX_CHARS).collect();
    if joined.chars().count() > PREVIEW_MAX_CHARS {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// The localized attention title (M55 T3): "Claude Code needs permission to
/// run …" with the truncated, redacted preview — one of the user-facing
/// strings the integration owns (INV-07).
#[must_use]
fn attention_title(preview: &str) -> String {
    let locale = hook_locale();
    rust_i18n::t!("agent.hook.attention", locale = locale, message = preview).to_string()
}

/// The hook's locale (the same resolution the CLI help uses, INV-07).
fn hook_locale() -> String {
    std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string())
}

/// Maps one hook payload (JSON on stdin, M55 T4) onto an ASP report.
///
/// # Errors
///
/// Returns an error for malformed JSON — the entry point turns every error
/// into a silent skip; callers that need the distinction (the conformance
/// kit) can observe it here.
pub fn map_hook_payload(payload: &str) -> Result<Option<HookReport>> {
    let value: serde_json::Value =
        serde_json::from_str(payload).context("parsing the hook payload")?;
    // The session id is the ASP session identity; without it there is
    // nothing to report (M55 T2).
    let Some(session_id) = value
        .get("session_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 64)
    else {
        return Ok(None);
    };
    let event = value
        .get("hook_event_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let state = match event {
        "SessionStart" | "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "SubagentStop" => {
            AspState::Working
        }
        "Notification" => AspState::NeedsAttention,
        "Stop" => AspState::Completed,
        "SessionEnd" => AspState::Idle,
        _ => return Ok(None), // unknown event: nothing to claim about state.
    };
    let cwd = value
        .get("cwd")
        .and_then(serde_json::Value::as_str)
        .filter(|cwd| !cwd.is_empty() && cwd.len() <= 4_096)
        .map(str::to_string);
    let title = if state == AspState::NeedsAttention {
        let message = value
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        Some(attention_title(&redact_preview(message)))
    } else {
        None
    };
    Ok(Some(HookReport {
        state,
        agent: CLAUDE_CODE_AGENT.to_string(),
        session_id: session_id.to_string(),
        repo: None, // the cwd hint resolves the repo through the git root.
        cwd,
        title,
        progress: None,
        url: None,
    }))
}

/// The report of one `braid integrate claude-code install` (M55 T1).
#[derive(Debug, Clone)]
pub struct SettingsReport {
    /// The events our hook entry was added for (empty when already present).
    pub installed_events: Vec<String>,
    /// The backup file holding the pre-install settings, when one was
    /// written (the first install only — the original is never overwritten).
    pub backup: Option<PathBuf>,
}

/// The report of one `braid integrate claude-code uninstall` (M55 A2).
#[derive(Debug, Clone)]
pub struct UninstallReport {
    /// `true` when the backup restored the original file byte-for-byte;
    /// `false` when our entries were stripped in place (no backup existed).
    pub restored: bool,
}

/// The hook command installed into the settings (the pinned, absolute
/// `braid` path — T4's security posture).
#[must_use]
pub fn hook_command(braid_bin: &Path) -> String {
    format!("{} agent hook {CLAUDE_CODE_AGENT}", braid_bin.display())
}

/// The backup path for a settings file.
fn backup_for(settings: &Path) -> PathBuf {
    let mut name = settings.file_name().map_or_else(
        || "settings.json".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.push_str(BACKUP_SUFFIX);
    settings.parent().unwrap_or(Path::new(".")).join(name)
}

/// Whether the hook entry for `event` is already ours.
fn event_is_installed(value: &serde_json::Value, event: &str, command: &str) -> bool {
    value["hooks"][event].as_array().is_some_and(|entries| {
        entries.iter().any(|entry| {
            entry["hooks"].as_array().is_some_and(|hooks| {
                hooks
                    .iter()
                    .any(|hook| hook["command"].as_str() == Some(command))
            })
        })
    })
}

/// Parses the settings file (or an empty object for a fresh install).
///
/// # Errors
///
/// Returns an error when the file exists but is not a JSON object.
fn load_settings(settings: &Path) -> Result<serde_json::Value> {
    match std::fs::read(settings) {
        Ok(bytes) => {
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .with_context(|| format!("parsing {}", settings.display()))?;
            anyhow::ensure!(
                value.is_object(),
                "{} must be a JSON object",
                settings.display()
            );
            Ok(value)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(err) => Err(err).with_context(|| format!("reading {}", settings.display())),
    }
}

/// M55 T1 — merges the hook entries into the user's settings: backs up the
/// original once, adds one entry per [`HOOK_EVENTS`] (preserving every
/// pre-existing key and hook), and is idempotent (a second call adds
/// nothing and never overwrites the backup).
///
/// # Errors
///
/// Returns an error when the settings file exists but is unparseable or the
/// write fails — install is the only step allowed to fail (the hook runtime
/// never does, T4).
pub fn install_settings(settings: &Path, braid_bin: &Path) -> Result<SettingsReport> {
    let command = hook_command(braid_bin);
    let mut value = load_settings(settings)?;
    let mut installed_events = Vec::new();
    for event in HOOK_EVENTS {
        if event_is_installed(&value, event, &command) {
            continue;
        }
        let entries = value["hooks"][event]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut entries = entries;
        entries.push(serde_json::json!({
            "matcher": "",
            "hooks": [{ "type": "command", "command": command }],
        }));
        value["hooks"][event] = serde_json::Value::Array(entries);
        installed_events.push(event.to_string());
    }
    if installed_events.is_empty() {
        return Ok(SettingsReport {
            installed_events,
            backup: None, // nothing changed; the original backup stays as-is.
        });
    }
    let backup_path = backup_for(settings);
    let backup = if backup_path.exists() {
        backup_path
    } else {
        let original = std::fs::read(settings).unwrap_or_default();
        std::fs::write(&backup_path, &original)
            .with_context(|| format!("writing the backup {}", backup_path.display()))?;
        backup_path
    };
    let merged = serde_json::to_string_pretty(&value).context("serializing the merged settings")?;
    std::fs::write(settings, format!("{merged}\n"))
        .with_context(|| format!("writing {}", settings.display()))?;
    Ok(SettingsReport {
        installed_events,
        backup: Some(backup),
    })
}

/// M55 T1/A2 — removes the integration: restores the backup byte-for-byte
/// when it exists (A2), otherwise strips our entries in place (the user's
/// own hooks always survive).
///
/// # Errors
///
/// Returns an error when the backup or the settings write fails.
pub fn uninstall_settings(settings: &Path) -> Result<UninstallReport> {
    let backup_path = backup_for(settings);
    if backup_path.exists() {
        let original = std::fs::read(&backup_path)
            .with_context(|| format!("reading {}", backup_path.display()))?;
        std::fs::write(settings, &original)
            .with_context(|| format!("restoring {}", settings.display()))?;
        return Ok(UninstallReport { restored: true });
    }
    // No backup (installed before this scheme or partially removed): strip
    // our entries in place.
    if !settings.exists() {
        return Ok(UninstallReport { restored: false });
    }
    let mut value = load_settings(settings)?;
    let command_marker = format!(" agent hook {CLAUDE_CODE_AGENT}");
    for event in HOOK_EVENTS {
        let Some(entries) = value["hooks"][event].as_array().cloned() else {
            continue;
        };
        let kept: Vec<serde_json::Value> = entries
            .into_iter()
            .filter(|entry| {
                let is_ours = entry["hooks"].as_array().is_some_and(|hooks| {
                    hooks.iter().any(|hook| {
                        hook["command"]
                            .as_str()
                            .is_some_and(|cmd| cmd.contains(&command_marker))
                    })
                });
                !is_ours
            })
            .collect();
        value["hooks"][event] = serde_json::Value::Array(kept);
    }
    let stripped =
        serde_json::to_string_pretty(&value).context("serializing the stripped settings")?;
    std::fs::write(settings, format!("{stripped}\n"))
        .with_context(|| format!("writing {}", settings.display()))?;
    Ok(UninstallReport { restored: false })
}

/// M55 T1 — the diff preview: the entries install would add, one line per
/// event; empty when the integration is already in place.
///
/// # Errors
///
/// Returns an error when the settings file exists but is unparseable.
pub fn preview_settings(settings: &Path, braid_bin: &Path) -> Result<String> {
    let command = hook_command(braid_bin);
    let value = load_settings(settings)?;
    let missing: Vec<&str> = HOOK_EVENTS
        .iter()
        .copied()
        .filter(|event| !event_is_installed(&value, event, &command))
        .collect();
    if missing.is_empty() {
        return Ok(String::new());
    }
    Ok(missing
        .iter()
        .map(|event| format!("+ hooks.{event}: {command}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The default settings path (`~/.claude/settings.json`).
///
/// # Errors
///
/// Returns an error when the home directory cannot be resolved.
pub fn default_settings_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("resolving the home directory")?;
    Ok(home.join(".claude").join("settings.json"))
}

/// The `braid agent hook claude-code` entry point (M55 T1/T4): reads the
/// hook payload from stdin, maps it and delivers one ASP report. **Always
/// succeeds** — every failure path is a silent skip so the hook never
/// blocks Claude Code, and a daemon-absent machine is a clean no-op
/// (M54 T2's helper contract).
pub fn run_hook_command() {
    let mut payload = String::new();
    let _ = std::io::stdin().read_to_string(&mut payload); // best-effort: a hook with closed stdin still exits 0 (M55 T4).
    let Ok(Some(report)) = map_hook_payload(&payload) else {
        return; // malformed or session-less payload: nothing to report.
    };
    let Ok(socket) = query::configured_socket_path() else {
        return; // no readable configuration: the helper stays a no-op.
    };
    let _outcome = HookReport::deliver(&socket, &report);
}

/// The `braid integrate claude-code` CLI arm (M55 T1): localized output for
/// install/preview/uninstall, the settings path defaulting to
/// `~/.claude/settings.json`, and the hook command pinning the running
/// binary's path (T4).
///
/// # Errors
///
/// Install/uninstall propagate their I/O and parse errors (the one step
/// allowed to fail — the hook runtime never does).
pub fn run_integrate_command(
    action: crate::cli::IntegrateAction,
    settings: Option<&Path>,
) -> Result<()> {
    let settings = settings.map_or_else(default_settings_path, |path| Ok(path.to_path_buf()))?;
    let locale = hook_locale();
    // The pinned binary path is the running executable — the signed,
    // installed `braid` (T4: hooks run arbitrary commands, the path is
    // absolute at install time).
    let braid_bin = std::env::current_exe().context("resolving the braid binary path")?;
    match action {
        crate::cli::IntegrateAction::Install => {
            let report = install_settings(&settings, &braid_bin)?;
            if report.installed_events.is_empty() {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = settings.display().to_string()
                    )
                );
            } else {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.installed",
                        locale = locale,
                        path = settings.display().to_string(),
                        events = report.installed_events.join(", ")
                    )
                );
                if let Some(backup) = &report.backup {
                    println!("backup: {}", backup.display());
                }
            }
        }
        crate::cli::IntegrateAction::Preview => {
            let preview = preview_settings(&settings, &braid_bin)?;
            if preview.is_empty() {
                println!(
                    "{}",
                    rust_i18n::t!(
                        "cli.integrate.nothing",
                        locale = locale,
                        path = settings.display().to_string()
                    )
                );
            } else {
                println!("{preview}");
            }
        }
        crate::cli::IntegrateAction::Uninstall => {
            let report = uninstall_settings(&settings)?;
            println!(
                "{}",
                rust_i18n::t!(
                    "cli.integrate.uninstalled",
                    locale = locale,
                    path = settings.display().to_string(),
                    restored = if report.restored { "1" } else { "0" }
                )
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{HOOK_EVENTS, attention_title, hook_command, redact_preview};
    use std::path::Path;

    /// M55 T2 — the registered event set is exactly the mapped catalogue.
    #[test]
    fn hook_event_catalogue_is_complete() {
        assert_eq!(HOOK_EVENTS.len(), 8);
        for event in HOOK_EVENTS {
            assert_ne!(event, "", "hook events are named");
        }
    }

    /// M55 T4 — the pinned hook command shape (no PATH lookups).
    #[test]
    fn hook_command_pins_the_binary_path() {
        assert_eq!(
            hook_command(Path::new("/usr/local/bin/braid")),
            "/usr/local/bin/braid agent hook claude-code"
        );
    }

    /// M55 T3 — the attention template carries the preview (INV-07: the
    /// English catalog key exists).
    #[test]
    fn attention_template_carries_the_preview() {
        let title = attention_title("use Bash");
        assert!(title.contains("needs permission"), "got '{title}'");
        assert!(title.contains("use Bash"));
        assert!(redact_preview("token=abc").contains("<redacted>"));
    }
}
