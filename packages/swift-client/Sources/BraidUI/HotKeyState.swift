// `HotKeyState.swift` — the global-shortcut model (M98,
// `docs/milestones/M98.md`: "Global hotkeys and shortcut customization").
//
// The pure half the shortcuts pane and the app's hotkey service share:
//
// - [`Accelerator`] mirrors the daemon's grammar (`braid_model::shortcuts`)
//   so the recorder formats captured key events into the same canonical
//   `Ctrl+Alt+Shift+Cmd+<Key>` text the config stores and validates. The
//   daemon stays the acceptance authority (its `shortcuts.set` re-validates
//   and rejects coded `E3004`); this mirror exists so the recorder is
//   honest locally — what it formats is what the config will hold.
//
// - The conflict catalogue (T2: "conflict detection with system and common
//   apps") is macOS knowledge: the curated table of system-wide shortcuts
//   a global hotkey must not shadow. [`HotKeyConflicts.evaluate`] flags a
//   candidate BEFORE the write (A2: "Conflicts are flagged before saving")
//   — the view model refuses to send a conflicting binding, and the daemon
//   carries the same gate for anything that slips past a stale pane.
//
// - [`HotKeyRow`]/[`HotKeyState`] fold the `shortcuts.describe` answer
//   into the rows the pane renders: per-action enable (the binding is the
//   enable — an unbound action never registers), the conflict flags and
//   the honest problems banner.

import BraidClient
import Foundation

/// One global-hotkey key choice — the mirror of the daemon's
/// `HotKeyKey` (letters/digits, F1–F19, the named keys).
public enum HotKeyKey: Equatable, Sendable {
  /// A single letter or digit, canonical uppercase.
  case char(Character)
  /// A function key, 1–19.
  case function(UInt8)
  /// A named key.
  case named(String)

  /// The canonical text form.
  public var text: String {
    switch self {
    case let .char(ch): return String(ch)
    case let .function(n): return "F\(n)"
    case let .named(name): return name
    }
  }

  /// Parses one key token (post-modifiers); `nil` for anything the
  /// grammar rejects — the caller reports, never guesses (INV-15).
  public static func parse(_ token: String) -> HotKeyKey? {
    let upper = token.uppercased()
    if upper.count == 1, let ch = upper.first, ch.isLetter || ch.isNumber {
      return .char(ch)
    }
    if upper.hasPrefix("F"), upper.count > 1, let n = UInt8(upper.dropFirst()) {
      return (1...19).contains(n) ? .function(n) : nil
    }
    let named = [
      "SPACE", "TAB", "RETURN", "ENTER", "ESCAPE", "ESC", "DELETE", "DEL",
      "HOME", "END", "PAGEUP", "PAGEDOWN", "LEFT", "RIGHT", "UP", "DOWN",
    ]
    guard named.contains(upper) else { return nil }
    let canonical: [String: String] = [
      "SPACE": "Space", "TAB": "Tab", "RETURN": "Return", "ENTER": "Return",
      "ESCAPE": "Escape", "ESC": "Escape", "DELETE": "Delete", "DEL": "Delete",
      "HOME": "Home", "END": "End", "PAGEUP": "PageUp", "PAGEDOWN": "PageDown",
      "LEFT": "Left", "RIGHT": "Right", "UP": "Up", "DOWN": "Down",
    ]
    return .named(canonical[upper] ?? upper)
  }
}

/// One parsed accelerator — the mirror of the daemon's `Accelerator`.
/// Parsing normalizes to the canonical `Ctrl+Alt+Shift+Cmd+<Key>` order
/// whatever order the input used.
public struct Accelerator: Equatable, CustomStringConvertible, Sendable {
  /// ⌃ Control.
  public var ctrl: Bool
  /// ⌥ Option/Alt.
  public var alt: Bool
  /// ⇧ Shift.
  public var shift: Bool
  /// ⌘ Command.
  public var cmd: Bool
  /// The key the modifiers act on.
  public var key: HotKeyKey

  public init(ctrl: Bool, alt: Bool, shift: Bool, cmd: Bool, key: HotKeyKey) {
    self.ctrl = ctrl
    self.alt = alt
    self.shift = shift
    self.cmd = cmd
    self.key = key
  }

  /// The canonical text form (the config's stored shape).
  public var description: String {
    var text = ""
    if ctrl { text += "Ctrl+" }
    if alt { text += "Alt+" }
    if shift { text += "Shift+" }
    if cmd { text += "Cmd+" }
    text += key.text
    return text
  }

  /// Parses the grammar's text form; `nil` for anything invalid (empty
  /// input, an unknown or duplicated modifier, a malformed key, or a bare
  /// key with no modifier at all — a global hotkey without one would fire
  /// on every ordinary keypress of that key).
  public static func parse(_ text: String) -> Accelerator? {
    var acc = Accelerator(ctrl: false, alt: false, shift: false, cmd: false, key: .char(" "))
    var keyToken: String?
    for raw in text.split(separator: "+") {
      let token = raw.trimmingCharacters(in: .whitespaces)
      if token.isEmpty { return nil }
      switch token.lowercased() {
      case "ctrl", "control":
        if acc.ctrl { return nil }
        acc.ctrl = true
      case "alt", "opt", "option":
        if acc.alt { return nil }
        acc.alt = true
      case "shift":
        if acc.shift { return nil }
        acc.shift = true
      case "cmd", "command":
        if acc.cmd { return nil }
        acc.cmd = true
      default:
        if keyToken != nil { return nil }
        keyToken = token
      }
    }
    guard let token = keyToken else { return nil }
    if !(acc.ctrl || acc.alt || acc.shift || acc.cmd) { return nil }
    guard let key = HotKeyKey.parse(token) else { return nil }
    acc.key = key
    return acc
  }

  /// The Carbon modifier flag mask the hotkey service maps onto
  /// `RegisterEventHotKey`'s options (the app-only seam — the pure model
  /// stays framework-free, so this is the plain 4-bit encoding the
  /// service translates).
  public var modifierBits: UInt32 {
    (ctrl ? 1 : 0) | (alt ? 2 : 0) | (shift ? 4 : 0) | (cmd ? 8 : 0)
  }

  /// The Carbon virtual key code for the key, when the grammar's key
  /// maps to one (the app's service owns the table; the model carries
  /// the token).
  public var keyToken: String { key.text }
}

/// One entry of the conflict catalogue: the colliding combo and what it
/// belongs to (T2: "conflict detection with system and common apps").
public struct SystemConflict: Equatable, Sendable {
  /// Who owns the combo (e.g. "System: Spotlight").
  public let owner: String
  /// The combo, in canonical form.
  public let accelerator: Accelerator

  public init(owner: String, accelerator: Accelerator) {
    self.owner = owner
    self.accelerator = accelerator
  }
}

/// The curated macOS conflict catalogue (T2): the system-wide shortcuts a
/// global hotkey must not shadow. Deliberately the high-traffic set —
/// every entry here either breaks typing/navigation or is a destructive
/// system action; exotic app-specific combos stay out (the catalogue
/// flags, the user decides — A2 is a warn-before-save, not a ban list of
/// everything Apple ever bound).
public let SYSTEM_CONFLICTS: [SystemConflict] = {
  func acc(_ text: String) -> Accelerator? { Accelerator.parse(text) }
  var entries: [SystemConflict] = []
  let pairs: [(String, String)] = [
    ("System: Spotlight", "Cmd+Space"),
    ("System: Input Source Switch", "Ctrl+Space"),
    ("System: Emoji & Symbols Picker", "Ctrl+Cmd+Space"),
    ("System: App Switcher", "Cmd+Tab"),
    ("System: Window Switcher", "Cmd+Backquote"),
    ("System: Force Quit Applications", "Cmd+Opt+Escape"),
    ("System: Lock Screen", "Ctrl+Cmd+Q"),
    ("System: Log Out", "Ctrl+Shift+Cmd+Q"),
    ("System: Screenshot (Full Screen)", "Cmd+Shift+3"),
    ("System: Screenshot (Selection)", "Cmd+Shift+4"),
    ("System: Screenshot (Window)", "Cmd+Shift+5"),
    ("System: Spotlight Finder Search", "Cmd+Opt+Space"),
    ("System: Show Desktop", "Cmd+F3"),
    ("System: Mission Control", "Ctrl+Up"),
    ("System: Application Windows", "Ctrl+Down"),
    ("System: Move Space Left", "Ctrl+Left"),
    ("System: Move Space Right", "Ctrl+Right"),
    ("System: Hide Application", "Cmd+H"),
    ("System: Minimize Window", "Cmd+M"),
    ("System: Close Window", "Cmd+W"),
    ("System: Quit Application", "Cmd+Q"),
    ("System: Open Dialog", "Cmd+O"),
    ("System: Find", "Cmd+F"),
  ]
  for (owner, text) in pairs {
    if let accelerator = acc(text) {
      entries.append(SystemConflict(owner: owner, accelerator: accelerator))
    }
  }
  return entries
}()

/// The A2 evaluation result for one candidate binding.
public enum HotKeyConflict: Equatable, Sendable {
    /// The combo shadows a system shortcut (the owner names it).
    case system(String)
    /// The combo is already bound to another ContextBraid action (the
    /// other action's id).
    case duplicate(action: String)
    /// M127 T2: the combo shadows an in-app binding of the shortcut map
    /// (`<context>.<id>`) — a global registration swallows the combo the
    /// window would otherwise see, so the in-app action goes dead.
    case inApp(entry: String)
    /// The combo text does not parse — the recorder shows the grammar's
    /// requirement instead of sending a doomed write.
    case invalid
}

/// The conflict evaluation (A2) over one candidate binding against the
/// current bindings and the system catalogue.
public enum HotKeyConflicts {
    /// Evaluates one candidate for `action` against the other actions'
    /// bindings (a map action-id → canonical text), the system catalogue
    /// and — M127 T2 — the shortcut map's in-app bindings. `nil` = free
    /// to save.
    public static func evaluate(
        action: String,
        candidate: String,
        bindings: [String: String]
    ) -> HotKeyConflict? {
        guard let accelerator = Accelerator.parse(candidate) else { return .invalid }
        for conflict in SYSTEM_CONFLICTS where conflict.accelerator == accelerator {
            return .system(conflict.owner)
        }
        for (boundAction, text) in bindings.sorted(by: { $0.key < $1.key })
        where boundAction != action {
            if let other = Accelerator.parse(text), other == accelerator {
                return .duplicate(action: boundAction)
            }
        }
        // The M127 map: a candidate can only equal an in-app binding when
        // both are representable in the global grammar — entries whose
        // key the grammar rejects (⌘/, the arrows, the scope prefixes)
        // never parse, so the comparison honestly skips them. The
        // `global` context is the evaluated vocabulary itself, not a
        // shadow target.
        for entry in ShortcutMapData.allEntries
        where entry.accelerator != nil && entry.context != ShortcutContext.global.rawValue {
            guard let bound = entry.accelerator.flatMap(Accelerator.parse),
                bound == accelerator
            else { continue }
            return .inApp(entry: "\(entry.context).\(entry.id)")
        }
        return nil
    }
}

/// One row of the shortcuts pane: the action, its binding state (the
/// per-action enable — an unbound action never registers, so `bound` is
/// the enable), the conflict flag for its CURRENT binding and the T3
/// Raycast instruction.
public struct HotKeyRow: Equatable, Identifiable, Sendable {
  /// The stable action id (the config map key).
  public let id: String
  /// The locale key (`shortcuts.action.<id>`) — A1's localized help text.
  public let labelKey: String
  /// What the action does (the daemon's English prose; the app renders
  /// it verbatim — the M97 guidance-key precedent).
  public let help: String
  /// The T3 Raycast instruction (an honest note for app-only actions).
  public let raycastHint: String
  /// The canonical binding text; `nil` = unbound (= per-action off).
  public let binding: String?
  /// The system conflict this row's CURRENT binding carries, when the
  /// catalogue flags it (the pane shows the badge; the binding still
  /// registered — the daemon accepted it before the catalogue grew).
  public let conflictOwner: String?

  /// The per-action enable (T2): the binding presence.
  public var enabled: Bool { binding != nil }
}

/// The state the shortcuts pane renders (INV-15: honestly empty until a
/// describe answers).
public struct HotKeyState: Equatable, Sendable {
  /// One row per described action, catalogue order.
  public let rows: [HotKeyRow]
  /// The describe's section validation problems (the live-validation
  /// banner; empty when clean).
  public let problems: [String]

  /// The honest empty state (no describe answered yet).
  public static let empty = HotKeyState(rows: [], problems: [])

  /// True while no describe has answered.
  public var isEmpty: Bool { rows.isEmpty }

  /// Folds a describe answer into the rows: per-action binding lookup,
  /// the current-binding conflict flags from the system catalogue and —
  /// M127 T2 — the in-app map shadows a binding saved before the gate
  /// existed (the system verdict keeps precedence).
  public static func derive(from result: ShortcutsDescribeResult) -> HotKeyState {
    let bindings = Dictionary(
      uniqueKeysWithValues: result.bindings.map { ($0.action, $0.accelerator) })
    let rows = result.actions.map { entry -> HotKeyRow in
      let binding = bindings[entry.id]
      let conflictOwner: String?
      if let text = binding, let accelerator = Accelerator.parse(text) {
        let inAppOwner = ShortcutMapData.allEntries
          .first {
            $0.context != ShortcutContext.global.rawValue && $0.accelerator != nil
              && $0.accelerator.flatMap(Accelerator.parse) == accelerator
          }
          .map { "the in-app \($0.context).\($0.id) binding" }
        conflictOwner = SYSTEM_CONFLICTS.first(where: { $0.accelerator == accelerator })?
          .owner ?? inAppOwner
      } else {
        conflictOwner = nil
      }
      return HotKeyRow(
        id: entry.id,
        labelKey: entry.label_key,
        help: entry.help,
        raycastHint: entry.raycast_hint,
        binding: binding,
        conflictOwner: conflictOwner
      )
    }
    return HotKeyState(rows: rows, problems: result.problems)
  }
}
