//! The two-phase terminal-focus executor (M57 T1/T2,
//! `docs/milestones/M57.md`): runs the registry-built flow against the
//! platform seams — the optional query phase captures the tool's listing,
//! parses the session selector for the target tty and spawns the raise;
//! a query miss degrades to the honest app activation (A2, INV-15).

use crate::platform_registry::TerminalEntry;
use crate::terminal::{
    FocusDriver, FocusNote, PaneRef, TerminalTarget, act_argv, fallback_flow, focus_flow,
    terminal_entry,
};
use crate::traits::AppActivator;
use serde_json::Value as JsonValue;

/// Parses `tmux list-panes -a -F '#{pane_tty}\t#{session_name}\t…'` output
/// and returns the pane whose controlling tty matches `tty` (M57 T2).
#[must_use]
pub fn parse_tmux_panes(output: &str, tty: &str) -> Option<PaneRef> {
    for line in output.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 5 || fields[0] != tty {
            continue;
        }
        let session = fields[1];
        let window_index = fields[2].parse::<u32>().ok()?;
        let pane_index = fields[3].parse::<u32>().ok()?;
        let pane_id = fields[4];
        if session.is_empty() || pane_id.is_empty() {
            continue;
        }
        return Some(PaneRef {
            session: session.to_string(),
            window_index,
            pane_index,
            pane_id: pane_id.to_string(),
        });
    }
    None
}

/// Walks `kitty @ ls` JSON output and returns the window id of the window
/// whose foreground process carries `tty` (M57 T1, remote-control driver).
#[must_use]
pub fn parse_kitty_window_id(json: &str, tty: &str) -> Option<String> {
    let value: JsonValue = serde_json::from_str(json).ok()?;
    let tabs = value.get("tabs")?.as_array()?;
    for tab in tabs {
        let windows = tab.get("windows")?.as_array()?;
        for window in windows {
            let processes = window.get("foreground_processes")?.as_array()?;
            if processes
                .iter()
                .any(|process| process.get("tty").and_then(JsonValue::as_str) == Some(tty))
            {
                let id = window.get("id")?;
                return Some(match id {
                    JsonValue::Number(number) => number.to_string(),
                    JsonValue::String(text) => text.clone(),
                    _ => continue,
                });
            }
        }
    }
    None
}

/// Walks `wezterm cli list --format json` output and returns the pane id of
/// the pane whose `tty_name` matches `tty` (M57 T1, CLI driver).
#[must_use]
pub fn parse_wezterm_pane_id(json: &str, tty: &str) -> Option<String> {
    let value: JsonValue = serde_json::from_str(json).ok()?;
    let panes = value.as_array()?;
    for pane in panes {
        if pane.get("tty_name").and_then(JsonValue::as_str) == Some(tty) {
            let id = pane.get("pane_id")?;
            return Some(match id {
                JsonValue::Number(number) => number.to_string(),
                JsonValue::String(text) => text.clone(),
                _ => continue,
            });
        }
    }
    None
}

/// The outcome of one executed focus attempt (INV-15: callers surface this
/// instead of guessing whether the session or just the app moved).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FocusReport {
    /// The registry terminal the flow ran against.
    pub terminal_id: &'static str,
    /// The driver that executed.
    pub driver: FocusDriver,
    /// Whether the session itself was raised (false = app-level fallback).
    pub session_targeted: bool,
    /// The honest-state note for the outcome.
    pub note: FocusNote,
    /// The selector the query phase resolved (`kitty` window id, `wezterm`
    /// pane id, `tmux` pane id), when one was needed.
    pub selector: Option<String>,
}

/// Executes a terminal focus end to end against the platform seams (M57
/// T1/T2): builds the flow for `terminal_id`, runs the optional query phase
/// through [`AppActivator::capture_terminal_query`], parses the selector for
/// the target tty and spawns the raise through
/// [`AppActivator::focus_terminal_session`]. When the query fails or finds
/// nothing, the flow degrades to the app-activation fallback (A2) instead
/// of failing the whole action.
///
/// # Errors
///
/// Returns a reason when the terminal id is unknown, the tty is hostile
/// (INV-11), the driver has no session or fallback surface, or both the
/// session raise and the fallback fail.
pub fn focus_session(
    activator: &dyn AppActivator,
    terminal_id: &str,
    target: &TerminalTarget,
) -> Result<FocusReport, String> {
    let entry =
        terminal_entry(terminal_id).ok_or_else(|| format!("unknown terminal '{terminal_id}'"))?;
    focus_session_entry(activator, entry, target)
}

/// [`focus_session`] for an already-resolved registry entry.
///
/// # Errors
///
/// Same contract as [`focus_session`].
pub fn focus_session_entry(
    activator: &dyn AppActivator,
    entry: &TerminalEntry,
    target: &TerminalTarget,
) -> Result<FocusReport, String> {
    let flow = focus_flow(entry, target)?;
    let mut selector: Option<String> = None;
    let mut query_error: Option<String> = None;
    if let Some(query) = &flow.query {
        let tty = target
            .tty()
            .ok_or_else(|| "query flows need a tty target".to_string())?;
        match activator.capture_terminal_query(query) {
            Ok(output) => {
                selector = match entry.id {
                    "kitty" => parse_kitty_window_id(&output, tty),
                    "wezterm" => parse_wezterm_pane_id(&output, tty),
                    "tmux" => parse_tmux_panes(&output, tty).map(|pane| pane.pane_id),
                    _ => None,
                };
            }
            Err(err) => {
                // The tool could not answer (no socket, no server, …):
                // remember the reason and degrade below (M57 A2).
                query_error = Some(format!("terminal query for '{}' failed: {err:#}", entry.id));
            }
        }
        if selector.is_none() {
            // The tool answered but does not host the tty (or the query
            // failed outright): degrade honestly (M57 A2) — raise the app
            // when one exists, otherwise surface the miss.
            let fallback = fallback_flow(entry).ok_or_else(|| {
                query_error.unwrap_or_else(|| {
                    format!(
                        "terminal '{}' found no session for {tty} and has no app fallback",
                        entry.id
                    )
                })
            })?;
            let act = act_argv(&fallback.act_template, "");
            activator
                .focus_terminal_session(&act)
                .map_err(|err| format!("terminal fallback for '{}' failed: {err:#}", entry.id))?;
            return Ok(FocusReport {
                terminal_id: entry.id,
                driver: flow.driver,
                session_targeted: false,
                note: FocusNote::AppFallback,
                selector: None,
            });
        }
    }
    let act = act_argv(&flow.act_template, selector.as_deref().unwrap_or(""));
    activator
        .focus_terminal_session(&act)
        .map_err(|err| format!("terminal focus for '{}' failed: {err:#}", entry.id))?;
    Ok(FocusReport {
        terminal_id: entry.id,
        driver: flow.driver,
        session_targeted: !flow.degraded,
        note: flow.note,
        selector,
    })
}
