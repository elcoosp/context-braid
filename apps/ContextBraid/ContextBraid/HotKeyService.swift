// `HotKeyService.swift` — the app's global-hotkey registration seam (M98
// T1, `docs/milestones/M98.md`: "Register hotkeys via Carbon
// `RegisterEventHotKey`/modern API wrapper").
//
// This is the real macOS seam: every binding the daemon's
// `shortcuts.describe` answers is registered through Carbon's
// `RegisterEventHotKey` — the system-global registration that fires while
// ContextBraid is in the background (A1: "Hotkeys work with the app in
// the background"; the events arrive through the application event target
// regardless of which app is frontmost). The service owns the whole
// lifecycle: unregister-then-register on every apply (config changes swap
// the live set without a restart), `UnregisterEventHotKey` on removal.
//
// The accelerator grammar comes from `BraidUI.Accelerator` (the mirror of
// `braid_model::shortcuts`); this file owns the Carbon half of that
// contract — the virtual-key-code table and the modifier-flag mapping —
// plus the reverse table the recorder uses to format captured `NSEvent`
// key downs into the canonical text the config stores.

import AppKit
import BraidClient
import BraidUI
import Carbon.HIToolbox
import Foundation

/// The actions a hotkey can trigger (T1's six, the daemon catalogue's
/// order). The raw values are stable registration ids — they are the
/// `EventHotKeyID.id` the Carbon handler routes on, so they must never be
/// reordered.
enum HotKeyActionId: UInt32, CaseIterable {
    case openCockpit = 1
    case openPalette = 2
    case cycleProject = 3
    case jumpAlert = 4
    case toggleMute = 5
    case pause = 6

    /// The action id string the daemon's catalogue (and the
    /// `[shortcuts.global]` map) spells.
    var wireId: String {
        switch self {
        case .openCockpit: "open_cockpit"
        case .openPalette: "open_palette"
        case .cycleProject: "cycle_project"
        case .jumpAlert: "jump_alert"
        case .toggleMute: "toggle_mute"
        case .pause: "pause"
        }
    }

    /// Parses the wire id; `nil` for anything the catalogue does not
    /// carry (never a guessed action, INV-15).
    static func parse(_ wireId: String) -> HotKeyActionId? {
        allCases.first(where: { $0.wireId == wireId })
    }
}

/// One registration request: the action and the parsed accelerator.
struct HotKeyBinding: Sendable {
    let action: HotKeyActionId
    let accelerator: Accelerator
}

/// The global hotkey center: registers the configured bindings with
/// Carbon and routes the fired events to the app's dispatch closures.
final class HotKeyService {
    /// The registration signature (FourCC 'CBRD' — ContextBraid's
    /// hotkey-space tag, distinct from other Carbon registrants).
    private static let signature: OSType = 0x43_42_52_44 // 'C','B','R','D'

    /// The window-opener the app sets at install time (the `openWindow`
    /// environment action is view-scoped, so the app injects it here).
    var openWindowHandler: ((String) -> Void)?

    /// The app's own client for the two daemon-side actions the hotkeys
    /// trigger (the cycle-project / jump-alert v1 lines — the exact
    /// messages the Raycast verbs send).
    let actionClient: BraidClient

    /// The menu bar model the gate actions toggle through (set at
    /// install time; `nil` until the app wires it — the gate actions are
    /// honest no-ops without it rather than guesses, INV-15).
    weak var menuBar: MenuBarViewModel?

    /// The live registrations keyed by action id — the apply cycle
    /// unregisters these before registering the new set.
    private var liveRefs: [UInt32: EventHotKeyRef] = [:]

    /// The registration failures of the last apply, one honest line per
    /// failed `RegisterEventHotKey` (status code included) — surfaced
    /// instead of silently swallowed (INV-15). Empty after a clean apply.
    private(set) var lastApplyFailures: [String] = []

    /// The one instance the Carbon handler routes through (the C callback
    /// carries no context, so the handler resolves the shared center).
    static var shared: HotKeyService?

    init(actionClient: BraidClient) {
        self.actionClient = actionClient
        installEventHandler()
    }

    /// Routes one fired event to the app-side dispatch (the Carbon
    /// handler resolves the shared center and calls this on the main
    /// event loop).
    fileprivate func fire(_ action: HotKeyActionId) {
        ContextBraidApp.perform(action, service: self, menuBar: menuBar)
    }

    deinit {
        for (_, ref) in liveRefs {
            UnregisterEventHotKey(ref)
        }
        liveRefs.removeAll()
        uninstallEventHandler()
    }

    /// Applies one binding set: unregisters everything live, registers
    /// each binding, and records the honest per-binding outcome. A failed
    /// registration (an F-key another app grabbed, a reserved combo) does
    /// not abort the rest — the remaining bindings still land, and the
    /// failure is reported for the pane to surface.
    func apply(_ bindings: [HotKeyBinding]) {
        var failures: [String] = []
        for (_, ref) in liveRefs {
            UnregisterEventHotKey(ref)
        }
        liveRefs.removeAll()
        for binding in bindings {
            let id = binding.action.rawValue
            var ref: EventHotKeyRef?
            let status = RegisterEventHotKey(
                Self.virtualKeyCode(for: binding.accelerator.key),
                Self.modifierOptions(for: binding.accelerator),
                EventHotKeyID(signature: Self.signature, id: id),
                GetApplicationEventTarget(),
                0,
                &ref
            )
            if status == noErr, let ref {
                liveRefs[id] = ref
            } else {
                failures.append(
                    "\(binding.action.wireId): RegisterEventHotKey failed (OSStatus \(status))"
                )
            }
        }
        lastApplyFailures = failures
    }

    /// The Carbon modifier mask for one accelerator (the mirror's 4-bit
    /// encoding → `RegisterEventHotKey`'s option bits).
    static func modifierOptions(for accelerator: Accelerator) -> UInt32 {
        var options: UInt32 = 0
        if accelerator.cmd { options |= UInt32(cmdKey) }
        if accelerator.shift { options |= UInt32(shiftKey) }
        if accelerator.alt { options |= UInt32(optionKey) }
        if accelerator.ctrl { options |= UInt32(controlKey) }
        return options
    }

    /// The Carbon virtual key code for one grammar key. The constants are
    /// the documented Apple `kVK_*` values (stable across macOS releases
    /// — the table is data, like the daemon's catalogue).
    static func virtualKeyCode(for key: HotKeyKey) -> UInt32 {
        switch key {
        case let .char(ch):
            return virtualKeyCode(forName: String(ch)) ?? 0
        case let .function(n):
            return FUNCTION_KEYS[Int(n) - 1]
        case let .named(name):
            return virtualKeyCode(forName: name) ?? 0
        }
    }

    /// The grammar key name for one captured virtual key code (the
    /// recorder's reverse mapping); `nil` for codes the grammar does not
    /// carry — the recorder reports them, never guesses (INV-15).
    static func keyName(forVirtualCode code: UInt32) -> String? {
        NAME_TABLE.first(where: { $0.value == code })?.key
    }

    // MARK: - Key-code tables (the documented `kVK_*` values)

    /// F1–F19 in grammar order (index = F-number − 1).
    private static let FUNCTION_KEYS: [UInt32] = [
        0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D,
        0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A, 0x40, 0x4F, 0x50,
    ]

    /// name → code for the letters, digits and named keys the grammar
    /// accepts (the documented `kVK_ANSI_*`/`kVK_*` values).
    private static let NAME_TABLE: [String: UInt32] = [
        "A": 0x00, "S": 0x01, "D": 0x02, "F": 0x03, "H": 0x04, "G": 0x05,
        "Z": 0x06, "X": 0x07, "C": 0x08, "V": 0x09, "B": 0x0B, "Q": 0x0C,
        "W": 0x0D, "E": 0x0E, "R": 0x0F, "Y": 0x10, "T": 0x11,
        "1": 0x12, "2": 0x13, "3": 0x14, "4": 0x15, "5": 0x17, "6": 0x18,
        "7": 0x19, "8": 0x1A, "9": 0x1B, "0": 0x1D,
        "O": 0x1F, "U": 0x20, "I": 0x22, "P": 0x23, "L": 0x25, "J": 0x26,
        "K": 0x28, "N": 0x2D, "M": 0x2E,
        "Space": 0x31, "Tab": 0x30, "Return": 0x24, "Escape": 0x35,
        "Delete": 0x75, "Home": 0x73, "End": 0x77, "PageUp": 0x74,
        "PageDown": 0x79, "Left": 0x7B, "Right": 0x7C, "Up": 0x7E,
        "Down": 0x7D,
    ]

    private static func virtualKeyCode(forName name: String) -> UInt32? {
        NAME_TABLE[name] ?? NAME_TABLE[name.uppercased()]
    }

    // MARK: - The Carbon handler (T1: the events arrive app-globally)

    /// The installed handler ref (the uninstall partner).
    private var handlerRef: EventHandlerRef?

    /// Installs the application-target handler for `kEventHotKeyPressed`.
    /// The C callback cannot capture context, so it routes through
    /// [`shared`] — the app runs one hotkey center per process.
    private func installEventHandler() {
        var eventType = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        Self.shared = self
        InstallEventHandler(
            GetApplicationEventTarget(),
            { _, event, _ -> OSStatus in
                guard let event else { return noErr }
                var hotKey = EventHotKeyID()
                let status = GetEventParameter(
                    event,
                    EventParamName(kEventParamDirectObject),
                    EventParamType(typeEventHotKeyID),
                    nil,
                    MemoryLayout<EventHotKeyID>.size,
                    nil,
                    &hotKey
                )
                guard status == noErr else { return status }
                guard hotKey.signature == HotKeyService.signature,
                      let action = HotKeyActionId(rawValue: hotKey.id)
                else { return noErr }
                HotKeyService.shared?.fire(action)
                return noErr
            },
            1,
            &eventType,
            nil,
            &handlerRef
        )
    }

    private func uninstallEventHandler() {
        if let handlerRef {
            RemoveEventHandler(handlerRef)
        }
        handlerRef = nil
        if Self.shared === self {
            Self.shared = nil
        }
    }
}
