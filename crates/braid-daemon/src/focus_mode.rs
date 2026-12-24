//! M117 (`docs/milestones/M117.md`): the Focus-mode policy-preset switch —
//! the daemon half of the "Badges, Focus filters and Control Center
//! controls" milestone. The macOS `SetFocusFilterIntent` performs
//! `notifications.focus` against this seam: an engaged mode applies its
//! mapped preset as a live overlay on the notification config (A1: the
//! switch is one actor message, not a reload — the plan's 1 s bound is the
//! intent's round trip), an exited mode clears it.
//!
//! The overlay itself is [`braid_model::config_notify::ActiveFocus`] on
//! [`braid_model::config_notify::NotificationsConfig`], applied at the one
//! computation point every decision path shares
//! (`NotificationsConfig::effective_policies`): the state-backed gate, the
//! per-pass assembly snapshot, the delivery tail and the settings preview
//! all see the identical set (INV-15).

use crate::state::DaemonState;
use anyhow::Result;
use braid_proto::v2::NotificationsFocusResult;

/// Applies (or reverts) the Focus overlay for `mode` — the handler behind
/// the `notifications.focus` method (Act scope, the delivery switch).
///
/// - `active == false` (the intent's `deactivate(doNotRevert:)`): clears
///   the overlay; the base set stands again (A1 revert).
/// - `active == true` with a mapped mode: engages the preset (A1 apply).
/// - `active == true` with an unmapped mode: the honest no-op — nothing
///   engages, the base set stands, the result says so (A2: an unmapped
///   mode is never a fabricated state, INV-15).
///
/// # Errors
///
/// A mapped mode whose preset is not defined is the coded `E3003` (the
/// write-seam honesty the M114 sound keys ride): the map is broken, the
/// daemon refuses instead of guessing, and no overlay is left behind.
pub fn apply(st: &mut DaemonState, mode: &str, active: bool) -> Result<NotificationsFocusResult> {
    let trimmed = mode.trim().to_string();
    if !active {
        st.config.notifications.active_focus = None;
        return Ok(result_for(st, &trimmed, false, None));
    }
    let mapped = st
        .config
        .notifications
        .focus
        .preset_for_mode(&trimmed)
        .map(str::to_string);
    let Some(preset) = mapped else {
        // Unmapped: the honest no-op (A2) — clear any stale overlay so the
        // set matches the answer.
        st.config.notifications.active_focus = None;
        return Ok(result_for(st, &trimmed, false, None));
    };
    if !st.config.notifications.focus.presets.contains_key(&preset) {
        // The leading `E3003:` prefix is the M0 convention the actor's
        // string reply carries (the `InboxSnooze` arm's `E3004:` twin):
        // `V2Error::from` lifts the code back out for the wire answer.
        return Err(anyhow::anyhow!(
            "E3003: notifications.focus.map.{trimmed}: unknown preset {preset:?} (the map must \
             name a preset defined under [notifications.focus.presets])"
        ));
    }
    st.config.notifications.active_focus = Some(braid_model::config_notify::ActiveFocus {
        mode: trimmed.clone(),
        preset: preset.clone(),
    });
    Ok(result_for(st, &trimmed, true, Some(preset)))
}

/// The honest outcome view: the effective set is computed *now*, so the
/// answer and the next delivery decision can never disagree (INV-15).
fn result_for(
    st: &DaemonState,
    mode: &str,
    active: bool,
    preset: Option<String>,
) -> NotificationsFocusResult {
    let set = st.config.notifications.effective_policies();
    NotificationsFocusResult {
        mode: mode.to_string(),
        active,
        preset,
        quiet: set.is_empty(),
        enabled_policies: u32::try_from(set.len().min(u32::MAX as usize)).unwrap_or(u32::MAX),
    }
}
