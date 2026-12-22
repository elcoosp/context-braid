//! The M98 global-shortcut model (`docs/milestones/M98.md`): the action
//! vocabulary, the accelerator grammar and the duplicate-binding scan the
//! `[shortcuts]` config section rides.
//!
//! > **T1.** Register hotkeys via Carbon `RegisterEventHotKey`/modern API
//! > wrapper; actions: open cockpit, palette, cycle project, jump alert,
//! > toggle mute, pause.
//! > **T2.** Recorder UI, conflict detection with system and common apps,
//! > per-action enable.
//! > **T3.** Export to config; expose equivalent Raycast hotkey
//! > instructions.
//!
//! The config stores bindings as plain text (`[shortcuts.global]` maps an
//! action id to an accelerator string), so the grammar is the contract
//! between the three sides that touch it: the user editing the TOML by
//! hand, the daemon validating the document (the layered `validate()`
//! pass and `shortcuts.set`'s coded rejections), and the app recording
//! key events and formatting the canonical form back. This module is
//! pure domain: no Tokio, no Apple frameworks, no I/O (the crate
//! boundary from `docs/milestones/M1.md`). The canonical text form is
//! `Ctrl+Alt+Shift+Cmd+<Key>` — modifiers in the fixed ⌃⌥⇧⌘ order
//! whatever order the input used, the key as a letter, digit, F-key or
//! named key — and at least one modifier is required, because a global
//! hotkey without one would fire on every ordinary keypress of that key.

use std::collections::BTreeMap;
use std::fmt;

use crate::config_v2::ShortcutsV2;

/// The action vocabulary the `[shortcuts.global]` map accepts — exactly
/// the six main actions the plan's T1 lists. The ids are stable config
/// keys (the user document spells them out), so renaming one would break
/// user files: they are frozen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HotKeyAction {
    /// Open the cockpit window (M93).
    OpenCockpit,
    /// Open the command palette window (M94).
    OpenPalette,
    /// Cycle the active project's windows (the `cycle-project` Raycast
    /// verb's app-side twin).
    CycleProject,
    /// Jump to the next agent alert (the `jump-alert` Raycast verb's
    /// app-side twin).
    JumpAlert,
    /// Toggle the active workspace's notification mute.
    ToggleMute,
    /// Toggle the "Pause `ContextBraid`" gate (M91).
    Pause,
}

impl HotKeyAction {
    /// Every action, in catalogue (and wire) order.
    pub const ALL: &'static [Self] = &[
        Self::OpenCockpit,
        Self::OpenPalette,
        Self::CycleProject,
        Self::JumpAlert,
        Self::ToggleMute,
        Self::Pause,
    ];

    /// The stable config/wire id.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenCockpit => "open_cockpit",
            Self::OpenPalette => "open_palette",
            Self::CycleProject => "cycle_project",
            Self::JumpAlert => "jump_alert",
            Self::ToggleMute => "toggle_mute",
            Self::Pause => "pause",
        }
    }

    /// Parses a config-map key into the action; `None` for anything the
    /// vocabulary does not carry (the caller reports the valid set —
    /// never a guessed action, INV-15).
    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.as_str() == id)
    }
}

/// One global-hotkey key choice: a letter or digit, an F-key (`F1`–
/// `F19`, the hardware row Carbon reports distinct key codes for) or a
/// named key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotKeyKey {
    /// A single ASCII letter or digit, stored uppercase.
    Char(char),
    /// A function key, `1`–`19`.
    Function(u8),
    /// A named key (space, tab, return, …).
    Named(NamedKey),
}

impl fmt::Display for HotKeyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(ch) => write!(f, "{ch}"),
            Self::Function(n) => write!(f, "F{n}"),
            Self::Named(key) => write!(f, "{key}"),
        }
    }
}

/// The named keys the grammar accepts (the ones a global hotkey is
/// plausibly built from; everything else rides the letter/digit/F-key
/// forms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedKey {
    /// Space bar.
    Space,
    /// Tab.
    Tab,
    /// Return/Enter.
    Return,
    /// Escape.
    Escape,
    /// Forward delete.
    Delete,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
}

impl fmt::Display for NamedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Space => "Space",
            Self::Tab => "Tab",
            Self::Return => "Return",
            Self::Escape => "Escape",
            Self::Delete => "Delete",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Up => "Up",
            Self::Down => "Down",
        };
        f.write_str(name)
    }
}

/// One parsed accelerator: the modifier set plus the key. Parsing
/// normalizes — the canonical display form is the order-fixed
/// `Ctrl+Alt+Shift+Cmd+<Key>` text the config stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accelerator {
    /// ⌃ Control.
    pub ctrl: bool,
    /// ⌥ Option/Alt.
    pub alt: bool,
    /// ⇧ Shift.
    pub shift: bool,
    /// ⌘ Command.
    pub cmd: bool,
    /// The key the modifiers act on.
    pub key: HotKeyKey,
}

impl fmt::Display for Accelerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.cmd {
            f.write_str("Cmd+")?;
        }
        write!(f, "{}", self.key)
    }
}

impl Accelerator {
    /// Parses the grammar's text form. Case-insensitive on modifier and
    /// named-key tokens (the user edits the TOML by hand); the canonical
    /// form comes back out of [`Accelerator::to_string`].
    ///
    /// # Errors
    ///
    /// A human-readable reason string for: empty input, an unknown or
    /// duplicated modifier, a missing or malformed key, a bare key with
    /// no modifier at all, or an out-of-range F-key.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut acc = Self {
            ctrl: false,
            alt: false,
            shift: false,
            cmd: false,
            key: HotKeyKey::Char(' '),
        };
        let mut key_token: Option<&str> = None;
        for token in text.split('+') {
            let token = token.trim();
            if token.is_empty() {
                return Err("empty modifier or key segment".to_string());
            }
            let lower = token.to_ascii_lowercase();
            let flag = match lower.as_str() {
                "ctrl" | "control" => Some((&mut acc.ctrl, "Ctrl")),
                "alt" | "opt" | "option" => Some((&mut acc.alt, "Alt")),
                "shift" => Some((&mut acc.shift, "Shift")),
                "cmd" | "command" => Some((&mut acc.cmd, "Cmd")),
                _ => None,
            };
            if let Some((flag, name)) = flag {
                if *flag {
                    return Err(format!("duplicate modifier {name}"));
                }
                *flag = true;
                continue;
            }
            if key_token.is_some() {
                return Err(format!(
                    "more than one key segment ({key_token:?} and {token:?})"
                ));
            }
            key_token = Some(token);
        }
        let key_token =
            key_token.ok_or_else(|| "no key segment after the modifiers".to_string())?;
        if (!acc.ctrl) && (!acc.alt) && (!acc.shift) && (!acc.cmd) {
            return Err(
                "at least one modifier is required for a global hotkey (a bare key would \
                 fire on every ordinary keypress)"
                    .to_string(),
            );
        }
        acc.key = parse_key(key_token)?;
        Ok(acc)
    }

    /// The Carbon key-code seam's own check: the modifiers the recorder
    /// must hold and the key, in one value the service maps to
    /// `RegisterEventHotKey`'s modifier flags and virtual key code.
    #[must_use]
    pub fn parts(self) -> (bool, bool, bool, bool, HotKeyKey) {
        (self.ctrl, self.alt, self.shift, self.cmd, self.key)
    }
}

/// Parses one key token (post-modifier).
fn parse_key(token: &str) -> Result<HotKeyKey, String> {
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 {
        let mut chars = upper.chars();
        let ch = chars.next().unwrap_or_default();
        if ch.is_ascii_alphanumeric() {
            return Ok(HotKeyKey::Char(ch));
        }
        return Err(format!(
            "unknown key {token:?} (valid: a letter or digit, F1-F19, or one of Space, Tab, \
             Return, Escape, Delete, Home, End, PageUp, PageDown, Left, Right, Up, Down)"
        ));
    }
    if let Some(rest) = upper.strip_prefix('F')
        && let Ok(n) = rest.parse::<u8>()
    {
        if (1..=19).contains(&n) {
            return Ok(HotKeyKey::Function(n));
        }
        return Err(format!("F-key out of range {token:?} (valid: F1-F19)"));
    }
    let named = match upper.as_str() {
        "SPACE" => NamedKey::Space,
        "TAB" => NamedKey::Tab,
        "RETURN" | "ENTER" => NamedKey::Return,
        "ESCAPE" | "ESC" => NamedKey::Escape,
        "DELETE" | "DEL" => NamedKey::Delete,
        "HOME" => NamedKey::Home,
        "END" => NamedKey::End,
        "PAGEUP" => NamedKey::PageUp,
        "PAGEDOWN" => NamedKey::PageDown,
        "LEFT" => NamedKey::Left,
        "RIGHT" => NamedKey::Right,
        "UP" => NamedKey::Up,
        "DOWN" => NamedKey::Down,
        _ => {
            return Err(format!(
                "unknown key {token:?} (valid: a letter or digit, F1-F19, or one of Space, \
                 Tab, Return, Escape, Delete, Home, End, PageUp, PageDown, Left, Right, Up, \
                 Down)"
            ));
        }
    };
    Ok(HotKeyKey::Named(named))
}

/// The first pair of actions bound to the same accelerator (the map is
/// iterated in key order, so the pair is deterministic). Bindings that do
/// not parse are skipped here — their grammar problem is reported by the
/// layered validation, and a non-parsing binding cannot collide with a
/// canonical one.
#[must_use]
pub fn find_duplicate_bindings(
    bindings: &BTreeMap<String, String>,
) -> Option<(HotKeyAction, HotKeyAction)> {
    let mut canonical: BTreeMap<String, HotKeyAction> = BTreeMap::new();
    for (id, text) in bindings {
        let Some(action) = HotKeyAction::parse(id) else {
            continue;
        };
        let Ok(acc) = Accelerator::parse(text) else {
            continue;
        };
        let key = acc.to_string();
        // `insert` answers the previous value: `Some` means this canonical
        // form was already bound to another action — the conflict pair.
        if let Some(first) = canonical.insert(key, action) {
            return Some((first, action));
        }
    }
    None
}

/// The `[shortcuts]` section's layered-validation problems for one
/// effective view: unknown action ids, grammar violations and duplicate
/// bindings, each problem naming the offending key so the settings pane
/// shows exactly what to fix (the M96 describe convention).
#[must_use]
pub fn validate_section(shortcuts: &ShortcutsV2) -> Vec<String> {
    let mut problems = Vec::new();
    for (id, text) in &shortcuts.global {
        if HotKeyAction::parse(id).is_none() {
            problems.push(format!(
                "shortcuts.global.{id}: unknown action (valid: {})",
                HotKeyAction::ALL
                    .iter()
                    .map(|action| action.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        }
        if let Err(reason) = Accelerator::parse(text) {
            problems.push(format!("shortcuts.global.{id}: {reason}"));
        }
    }
    if let Some((first, second)) = find_duplicate_bindings(&shortcuts.global) {
        problems.push(format!(
            "shortcuts.global.{}: duplicate binding — the accelerator is also bound to {}",
            second.as_str(),
            first.as_str()
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::{Accelerator, HotKeyAction, NamedKey};

    #[test]
    fn display_is_canonical() {
        let acc = Accelerator {
            ctrl: true,
            alt: true,
            shift: false,
            cmd: true,
            key: super::HotKeyKey::Named(NamedKey::Space),
        };
        assert_eq!(acc.to_string(), "Ctrl+Alt+Cmd+Space");
    }

    #[test]
    fn every_action_id_is_unique() {
        let ids: Vec<&str> = HotKeyAction::ALL
            .iter()
            .map(|action| action.as_str())
            .collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(ids.len(), sorted.len(), "ids are unique: {ids:?}");
    }
}
