//! The `shortcuts.*` wire types (M98, `docs/milestones/M98.md`: "Global
//! hotkeys and shortcut customization"): the shortcuts pane's honest read
//! and its per-binding write seam. The describe serves the T1 action
//! catalogue (the six main actions with their locale keys, help sentences
//! and the T3 Raycast instructions) plus the effective `[shortcuts]`
//! bindings the layered loader reports; the set lands one binding through
//! the same document seam `config.import` persists through. Additive to
//! the catalogue (an older daemon answers `E3002` and the pane degrades
//! to instructions-only, M23's drift discipline).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `shortcuts.describe` params: the whole pane read is one call, no knobs
/// — a partial catalogue answer would be a guess about what the app can
/// bind (INV-15).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsDescribeParams {}

/// One row of the `shortcuts.describe` action catalogue (M98 T1): the
/// stable action id, its locale key (A1's localized help text — the key
/// resolves in every supported locale catalogue, the INV-07 discipline),
/// the English help sentence the pane renders verbatim and the T3
/// Raycast instruction for actions with a Raycast equivalent (an honest
/// "no equivalent" sentence for the app-only ones).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsActionEntry {
    /// The stable action id (the `[shortcuts.global]` map key).
    pub id: String,
    /// The locale key (`shortcuts.action.<id>`) — localized in every
    /// supported catalogue (A1).
    pub label_key: String,
    /// What the action does, one sentence the pane renders.
    pub help: String,
    /// How to set the equivalent hotkey in Raycast (T3), or the honest
    /// note that no Raycast command covers this action.
    pub raycast_hint: String,
}

/// One effective binding of the `[shortcuts]` section (the layered
/// loader's answer, sorted by action id — a stable list the pane walks).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsBinding {
    /// The bound action id.
    pub action: String,
    /// The canonical accelerator text (`Ctrl+Alt+Shift+Cmd+<Key>`).
    pub accelerator: String,
}

/// `shortcuts.describe` result: the action catalogue, the effective
/// bindings and the section's validation problems. The bindings are the
/// layered view (defaults < user < runtime) — what the app's hotkey
/// service registers, never a guess from a stale file (INV-15).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsDescribeResult {
    /// The action catalogue (T1's six, declaration order).
    pub actions: Vec<ShortcutsActionEntry>,
    /// The effective bindings, sorted by action id; empty when nothing is
    /// bound (no default bindings are invented).
    pub bindings: Vec<ShortcutsBinding>,
    /// The section's validation problems (unknown actions, grammar
    /// violations, duplicate bindings) — the pane's live-validation
    /// surface; empty when the section is clean.
    pub problems: Vec<String>,
}

/// `shortcuts.set` params (M98 T2/T3, `docs/milestones/M98.md`:
/// "Recorder UI, conflict detection …, per-action enable" + "Export to
/// config"): upserts ONE action's binding. `accelerator: None` removes
/// the binding (the per-action enable-off is the unbound state — an
/// unregistered hotkey never fires). The write re-validates through the
/// same loader the daemon boots with and rejects unknown actions,
/// grammar violations and duplicate bindings with the coded `E3004`
/// before anything moves (A2).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsSetParams {
    /// The action to bind (the `[shortcuts.global]` map key).
    pub action: String,
    /// The accelerator text in the grammar's form (`Cmd+Alt+K` — any
    /// modifier order; the canonical form is stored); `None` removes the
    /// binding so defaults inherit through the layering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accelerator: Option<String>,
}

/// `shortcuts.set` result: the binding as it now reads back (the
/// canonical form, or `null` after a removal) — the pane never trusts a
/// local flip (INV-15).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ShortcutsSetResult {
    /// The effective binding after the write; `None` when unbound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
}
