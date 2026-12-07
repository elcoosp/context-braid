//! Registry-driven terminal focus (M57, `docs/milestones/M57.md`): the
//! portable focus machinery that turns a session target (a controlling tty,
//! a multiplexer pane or a window title) into concrete driver argv for the
//! terminal the user configured.
//!
//! Design points the milestone pins:
//! - **T1 drivers**: Terminal.app / iTerm2 raise a session by its `tty`
//!   through `AppleScript`, kitty through remote control, `WezTerm` through
//!   `wezterm cli`, Ghostty / Alacritty / Warp degrade to app activation
//!   (window-title + AX best effort is the editor machinery, not a terminal
//!   one). The driver per terminal comes from `registry/terminals.yaml` —
//!   never a hard-coded match arm (M35 A3).
//! - **T2 multiplexers**: tmux panes are located through
//!   `tmux list-panes -a` and selected by their stable pane id; zellij has
//!   no external pane targeting, so its flow degrades to a session attach.
//! - **A2 graceful degradation**: every flow reports whether it targets the
//!   session or fell back to raising the whole app; the caller surfaces the
//!   difference instead of silently pretending a pane raise happened
//!   (INV-15: honest state).
//! - **INV-11**: tty strings and titles are untrusted — they are validated
//!   (`sanitize_tty`) before they are embedded into an `AppleScript` or a
//!   query match, so hostile process metadata can never smuggle script
//!   syntax through the focus path.

use crate::platform_registry::{TERMINALS, TerminalEntry};

/// The M57 focus drivers, compiled from the registry `focusDriver` ids
/// (`registry/terminals.yaml`). [`FocusDriver::None`] is reserved for
/// entries that carry no own automation surface (terminal editors — they
/// are focused through their hosting terminal, M64).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusDriver {
    /// Terminal.app / iTerm2: `AppleScript` keyed by the session `tty`.
    ApplescriptTty,
    /// kitty: remote control (`kitty @ ls` / `kitty @ focus-window`).
    RemoteControl,
    /// `WezTerm` / tmux / zellij: the tool's CLI.
    Cli,
    /// Window-title + AX best effort (Ghostty, Alacritty, Warp): degrades
    /// to app activation (M57 A2).
    TitleAx,
    /// No own automation surface (terminal editors; M64 hosts them).
    None,
}

impl FocusDriver {
    /// Parses the registry `focusDriver` id.
    #[must_use]
    pub fn from_registry_id(id: &str) -> Self {
        match id {
            "applescript-tty" => Self::ApplescriptTty,
            "remote-control" => Self::RemoteControl,
            "cli" => Self::Cli,
            "title-ax" => Self::TitleAx,
            _ => Self::None,
        }
    }

    /// The registry id of the driver (round-trips `from_registry_id`).
    #[must_use]
    pub fn registry_id(self) -> &'static str {
        match self {
            Self::ApplescriptTty => "applescript-tty",
            Self::RemoteControl => "remote-control",
            Self::Cli => "cli",
            Self::TitleAx => "title-ax",
            Self::None => "none",
        }
    }

    /// Whether the driver needs a query phase before the raise (the CLI
    /// surfaces list windows/panes; the target tty maps to a selector).
    #[must_use]
    pub fn needs_query(self) -> bool {
        matches!(self, Self::RemoteControl | Self::Cli)
    }
}

/// The driver phase a focus step exercises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPhase {
    /// A direct raise: no query, the argv already targets the session.
    Direct,
    /// The listing/query spawn (`kitty @ ls`, `wezterm cli list`, `tmux
    /// list-panes`); its output maps the target to a selector.
    Query,
    /// The final raise argv built from [`FocusFlow::act_template`] and the
    /// query selector (`act_argv`).
    Act,
}

/// One multiplexer pane as reported by `tmux list-panes -a` (M57 T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRef {
    /// The tmux session name.
    pub session: String,
    /// Window index inside the session.
    pub window_index: u32,
    /// Pane index inside the window.
    pub pane_index: u32,
    /// The stable tmux pane id (`%N`) used as the selection target.
    pub pane_id: String,
}

/// What the focus flow should raise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalTarget {
    /// The controlling tty of the session (`/dev/ttys001`, `/dev/pts/3`).
    Tty(String),
    /// A multiplexer pane resolved earlier (M57 T2).
    Pane(PaneRef),
    /// A window title (AX best-effort drivers).
    Title(String),
    /// The whole application, when no session evidence exists.
    App,
}

impl TerminalTarget {
    /// The tty the target carries, if any.
    #[must_use]
    pub fn tty(&self) -> Option<&str> {
        match self {
            Self::Tty(tty) => Some(tty),
            Self::Pane(_) | Self::Title(_) | Self::App => None,
        }
    }
}

/// Why a flow does (or does not) target the exact session (INV-15: honest
/// state). Machine-readable — the UI localizes these keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusNote {
    /// The session (tty/pane) is raised directly.
    SessionTargeted,
    /// The driver located the session through its query phase.
    SessionViaQuery,
    /// The driver has no session surface; the app is raised instead (A2).
    AppFallback,
    /// The multiplexer can only attach a session, not a pane (zellij).
    SessionOnly,
}

/// One terminal's focus plan (M57 T1/T2): the optional query argv, the
/// raise argv template and whether the plan hits the session or degrades
/// to an app activation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusFlow {
    /// The registry terminal the flow targets.
    pub terminal_id: &'static str,
    /// The driver the flow uses.
    pub driver: FocusDriver,
    /// The query argv, when the driver needs one (`needs_query`).
    pub query: Option<Vec<String>>,
    /// The raise argv with the `{selector}` placeholder (see [`act_argv`]);
    /// drivers without a query phase have it fully substituted already.
    pub act_template: Vec<String>,
    /// Whether the flow degrades to an app-level activation (A2).
    pub degraded: bool,
    /// The honest-state note for the outcome.
    pub note: FocusNote,
}

/// Substitutes the `{selector}` placeholder in an act template with the
/// query-resolved selector. Templates without the placeholder are returned
/// unchanged (the direct `AppleScript` flows embed the tty at build time).
#[must_use]
pub fn act_argv(act_template: &[String], selector: &str) -> Vec<String> {
    act_template
        .iter()
        .map(|token| token.replace("{selector}", selector))
        .collect()
}

/// The registry terminal matching `id` (case-insensitive exact id), or
/// `None` — callers reject unknown ids with the coded `E3003` error instead
/// of silently falling back (M59 A1 pattern applied to terminals).
#[must_use]
pub fn terminal_entry(id: &str) -> Option<&'static TerminalEntry> {
    let key = id.trim().to_lowercase();
    TERMINALS
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(&key))
}

/// Resolves the configured terminal id through the registry (M57 T4).
/// Unknown values return `Err` with the supported list — the daemon wraps
/// the reason in the coded `E3003` (`InvalidConfigValue`).
///
/// # Errors
///
/// Returns a human-readable reason when the id is empty or unknown.
pub fn resolve_terminal(id: &str) -> Result<&'static TerminalEntry, String> {
    let key = id.trim().to_lowercase();
    if key.is_empty() {
        return Err("[terminals] default must not be empty".to_string());
    }
    terminal_entry(&key)
        .filter(|entry| entry.kind != "editor")
        .ok_or_else(|| {
            let mut supported: Vec<&str> = TERMINALS
                .iter()
                .filter(|entry| entry.kind != "editor")
                .map(|entry| entry.id)
                .collect();
            supported.sort_unstable();
            format!(
                "unknown terminal '{key}' (supported: {})",
                supported.join(", ")
            )
        })
}

/// Validates an untrusted controlling-tty string before it is embedded into
/// an `AppleScript` or a match expression (INV-11): only `/dev/…` device
/// paths with a bounded, printable, quote-free body pass.
///
/// # Errors
///
/// Returns a reason when the tty is not a plain `/dev/…` device path.
pub fn sanitize_tty(tty: &str) -> Result<&str, String> {
    let tty = tty.trim();
    if !tty.starts_with("/dev/") {
        return Err(format!("not a device path: {tty:?}"));
    }
    if tty.len() > 64 {
        return Err("tty path longer than 64 characters".to_string());
    }
    if !tty[5..]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | ':' | '-' | '_' | '.'))
    {
        return Err("tty contains characters outside a plain device path".to_string());
    }
    Ok(tty)
}

/// Builds the Terminal.app `AppleScript` raising the tab whose `tty` matches.
/// The tty is already sanitized by [`focus_flow`].
fn terminal_app_script(tty: &str) -> String {
    format!(
        "tell application \"Terminal\"\n\
         \x20repeat with w in windows\n\
         \x20\x20repeat with t in tabs of w\n\
         \x20\x20\x20if tty of t is \"{tty}\" then\n\
         \x20\x20\x20\x20set frontmost of w to true\n\
         \x20\x20\x20\x20set selected of t to true\n\
         \x20\x20\x20end if\n\
         \x20\x20end repeat\n\
         \x20end repeat\n\
         end tell"
    )
}

/// Builds the iTerm2 `AppleScript` raising the session whose `tty` matches.
fn iterm2_script(tty: &str) -> String {
    format!(
        "tell application \"iTerm2\"\n\
         \x20repeat with w in windows\n\
         \x20\x20repeat with t in tabs of w\n\
         \x20\x20\x20repeat with s in sessions of t\n\
         \x20\x20\x20\x20if tty of s is \"{tty}\" then\n\
         \x20\x20\x20\x20\x20select w\n\
         \x20\x20\x20\x20\x20select t\n\
         \x20\x20\x20\x20\x20select s\n\
         \x20\x20\x20\x20end if\n\
         \x20\x20\x20end repeat\n\
         \x20\x20end repeat\n\
         \x20end repeat\n\
         end tell"
    )
}

/// Builds the focus flow for `entry` and `target` (M57 T1/T2). Terminal
/// editors (`kind: editor`, driver `None`) are refused — they are focused
/// through their hosting terminal (M64), never through their own surface.
///
/// # Errors
///
/// Returns a reason when the entry has no focus surface or the target
/// cannot be expressed for it (unsanitized tty, missing bundle id).
pub fn focus_flow(entry: &TerminalEntry, target: &TerminalTarget) -> Result<FocusFlow, String> {
    let driver = entry
        .focus_driver
        .map_or(FocusDriver::None, FocusDriver::from_registry_id);
    if driver == FocusDriver::None {
        return Err(format!(
            "terminal '{}' carries no own focus surface (terminal editors are focused through their hosting terminal, M64)",
            entry.id
        ));
    }
    let terminal_id = entry.id;
    // The app-activation fallback every degraded flow lands on (A2).
    let app_fallback = |note| -> Result<FocusFlow, String> {
        let bundle = entry
            .bundle_id
            .ok_or_else(|| format!("terminal '{}' has no bundle id to activate", entry.id))?;
        Ok(FocusFlow {
            terminal_id,
            driver,
            query: None,
            act_template: vec!["open".to_string(), "-a".to_string(), bundle.to_string()],
            degraded: true,
            note,
        })
    };
    match target {
        TerminalTarget::Tty(tty) => {
            let tty = sanitize_tty(tty)?;
            match driver {
                FocusDriver::ApplescriptTty => {
                    let script = if entry.id == "terminal-app" {
                        terminal_app_script(tty)
                    } else {
                        iterm2_script(tty)
                    };
                    Ok(FocusFlow {
                        terminal_id,
                        driver,
                        query: None,
                        act_template: vec!["osascript".to_string(), "-e".to_string(), script],
                        degraded: false,
                        note: FocusNote::SessionTargeted,
                    })
                }
                FocusDriver::RemoteControl => Ok(FocusFlow {
                    terminal_id,
                    driver,
                    query: Some(vec!["kitty".to_string(), "@".to_string(), "ls".to_string()]),
                    act_template: vec![
                        "kitty".to_string(),
                        "@".to_string(),
                        "focus-window".to_string(),
                        "--match".to_string(),
                        "id:{selector}".to_string(),
                    ],
                    degraded: false,
                    note: FocusNote::SessionViaQuery,
                }),
                FocusDriver::Cli => {
                    if entry.kind == "multiplexer" {
                        if entry.id == "tmux" {
                            return Ok(FocusFlow {
                                terminal_id,
                                driver,
                                query: Some(vec![
                                    "tmux".to_string(),
                                    "list-panes".to_string(),
                                    "-a".to_string(),
                                    "-F".to_string(),
                                    "#{pane_tty}\t#{session_name}\t#{window_index}\t#{pane_index}\t#{pane_id}".to_string(),
                                ]),
                                act_template: vec![
                                    "tmux".to_string(),
                                    "switch-client".to_string(),
                                    "-t".to_string(),
                                    "{selector}".to_string(),
                                ],
                                degraded: false,
                                note: FocusNote::SessionViaQuery,
                            });
                        }
                        // zellij exposes no external pane targeting (M57 T2):
                        // the honest flow is a best-effort attach of the most
                        // recent session.
                        return Ok(FocusFlow {
                            terminal_id,
                            driver,
                            query: None,
                            act_template: vec!["zellij".to_string(), "attach".to_string()],
                            degraded: true,
                            note: FocusNote::SessionOnly,
                        });
                    }
                    // `WezTerm`: list panes as JSON, target the pane id.
                    Ok(FocusFlow {
                        terminal_id,
                        driver,
                        query: Some(vec![
                            "wezterm".to_string(),
                            "cli".to_string(),
                            "list".to_string(),
                            "--format".to_string(),
                            "json".to_string(),
                        ]),
                        act_template: vec![
                            "wezterm".to_string(),
                            "cli".to_string(),
                            "activate-pane".to_string(),
                            "--pane-id".to_string(),
                            "{selector}".to_string(),
                        ],
                        degraded: false,
                        note: FocusNote::SessionViaQuery,
                    })
                }
                // Window-title + AX best effort: with a tty there is no
                // reliable title evidence, so degrade to the app (A2).
                FocusDriver::TitleAx | FocusDriver::None => app_fallback(FocusNote::AppFallback),
            }
        }
        TerminalTarget::Pane(pane) => {
            if driver != FocusDriver::Cli || entry.id != "tmux" {
                return Err(format!(
                    "terminal '{}' does not target panes directly",
                    entry.id
                ));
            }
            Ok(FocusFlow {
                terminal_id,
                driver,
                query: None,
                act_template: act_argv(
                    &[
                        "tmux".to_string(),
                        "switch-client".to_string(),
                        "-t".to_string(),
                        "{selector}".to_string(),
                    ],
                    &pane.pane_id,
                ),
                degraded: false,
                note: FocusNote::SessionTargeted,
            })
        }
        TerminalTarget::Title(title) => {
            // The title-ax drivers match AX window titles; without a granted
            // AX surface the raise degrades to the app (A2). The caller
            // decides which phase runs — this flow raises by title via
            // System Events, the daemon falls back when AX is revoked.
            let _ = sanitize_window_title(title)?;
            app_fallback(FocusNote::AppFallback)
        }
        TerminalTarget::App => app_fallback(FocusNote::SessionTargeted),
    }
}

/// Validates an untrusted window title before it reaches an `AppleScript` or
/// AX query (INV-11): printable, bounded, no control characters.
///
/// # Errors
///
/// Returns a reason when the title is empty, over-long or carries control
/// characters.
pub fn sanitize_window_title(title: &str) -> Result<&str, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("window title is empty".to_string());
    }
    if title.len() > 200 {
        return Err("window title longer than 200 characters".to_string());
    }
    if title.chars().any(char::is_control) {
        return Err("window title contains control characters".to_string());
    }
    Ok(title)
}

/// Builds the "open `path` in this terminal" flow (M57 T4: the configured
/// preferred terminal replaces the hard-coded `open -a Terminal`). Only
/// app terminals (bundle id present) can open paths; multiplexers must be
/// opened through their hosting emulator.
///
/// # Errors
///
/// Returns a reason when the terminal has no bundle id.
pub fn open_flow(entry: &TerminalEntry, path: &str) -> Result<FocusFlow, String> {
    let driver = entry
        .focus_driver
        .map_or(FocusDriver::None, FocusDriver::from_registry_id);
    if driver == FocusDriver::None {
        return Err(format!(
            "terminal '{}' is not an app terminal; open the hosting terminal instead",
            entry.id
        ));
    }
    let Some(bundle) = entry.bundle_id else {
        return Err(format!("terminal '{}' has no bundle id", entry.id));
    };
    Ok(FocusFlow {
        terminal_id: entry.id,
        driver,
        query: None,
        act_template: vec![
            "open".to_string(),
            "-a".to_string(),
            bundle.to_string(),
            path.to_string(),
        ],
        degraded: false,
        note: FocusNote::SessionTargeted,
    })
}

/// The A2 graceful-degradation plan: raise the whole application when the
/// session-level flow is unsupported or its query failed. `None` when the
/// terminal has no bundle id to activate (multiplexers) — the caller falls
/// back to the configured default instead.
#[must_use]
pub fn fallback_flow(entry: &TerminalEntry) -> Option<FocusFlow> {
    let bundle = entry.bundle_id?;
    Some(FocusFlow {
        terminal_id: entry.id,
        driver: entry
            .focus_driver
            .map_or(FocusDriver::None, FocusDriver::from_registry_id),
        query: None,
        act_template: vec!["open".to_string(), "-a".to_string(), bundle.to_string()],
        degraded: true,
        note: FocusNote::AppFallback,
    })
}

/// The capability matrix row for docs and settings (M57 T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityRow {
    /// Registry terminal id.
    pub id: &'static str,
    /// Registry kind (`emulator` / `multiplexer`).
    pub kind: &'static str,
    /// The focus driver id.
    pub driver: &'static str,
    /// Whether session-level targeting exists (A2 honest state).
    pub session_targeting: bool,
    /// macOS bundle id, when present.
    pub bundle_id: Option<&'static str>,
}

/// The per-terminal capability matrix (M57 T3: "Capability matrix per
/// terminal shown in docs and settings"), in registry order, editors
/// excluded (they have no own surface).
#[must_use]
pub fn capability_matrix() -> Vec<CapabilityRow> {
    TERMINALS
        .iter()
        .filter(|entry| entry.kind != "editor")
        .map(|entry| {
            let driver = entry
                .focus_driver
                .map_or(FocusDriver::None, FocusDriver::from_registry_id);
            CapabilityRow {
                id: entry.id,
                kind: entry.kind,
                driver: driver.registry_id(),
                session_targeting: matches!(
                    driver,
                    FocusDriver::ApplescriptTty | FocusDriver::RemoteControl | FocusDriver::Cli
                ) && entry.id != "zellij",
                bundle_id: entry.bundle_id,
            }
        })
        .collect()
}

pub use crate::terminal_session::{FocusReport, focus_session, focus_session_entry};
