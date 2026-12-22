// `HotKeyStateTests.swift` — the M98 pure model over the shortcuts seam
// (`docs/milestones/M98.md`): the accelerator mirror's canonical forms,
// the A2 conflict evaluation (system catalogue + duplicate bindings,
// evaluated BEFORE the write) and the describe → row derivation with the
// per-action enable. The daemon stays the acceptance authority; these pin
// the mirror so the recorder formats exactly what the config will hold.

import BraidClient
import XCTest

@testable import BraidUI

final class HotKeyStateTests: XCTestCase {
    /// The grammar mirror normalizes modifier order to the canonical
    /// `Ctrl+Alt+Shift+Cmd+<Key>` form (the daemon's stored shape).
    func testAcceleratorMirrorNormalizesModifierOrder() {
        XCTAssertEqual(Accelerator.parse("Cmd+Alt+K")?.description, "Alt+Cmd+K")
        XCTAssertEqual(Accelerator.parse("Shift+Ctrl+F9")?.description, "Ctrl+Shift+F9")
        XCTAssertEqual(Accelerator.parse("cmd+alt+k")?.description, "Alt+Cmd+K")
        XCTAssertEqual(Accelerator.parse("Alt+Cmd+Space")?.description, "Alt+Cmd+Space")
    }

    /// A bare key (no modifier) is rejected — a global hotkey without one
    /// would fire on every ordinary keypress.
    func testAcceleratorMirrorRequiresAModifier() {
        XCTAssertNil(Accelerator.parse("K"))
        XCTAssertNil(Accelerator.parse(""))
        XCTAssertNil(Accelerator.parse("Cmd+"))
        XCTAssertNil(Accelerator.parse("Cmd+Meta+K"))
        XCTAssertNil(Accelerator.parse("Cmd+F20"))
        XCTAssertNil(Accelerator.parse("Cmd+Cmd+K"))
    }

    /// A2 ("Conflicts are flagged before saving"): a system-owned combo is
    /// flagged with its owner before anything is sent.
    func testConflictEvaluationFlagsSystemCombos() {
        let bindings = ["open_cockpit": "Alt+Cmd+C"]
        if case let .system(owner) = HotKeyConflicts.evaluate(
            action: "pause", candidate: "Cmd+Space", bindings: bindings)
        {
            XCTAssertTrue(owner.contains("Spotlight"), "the owner names the clash: \(owner)")
        } else {
            XCTFail("Cmd+Space is Spotlight's — the evaluation must flag it")
        }
    }

    /// A2: a combo another ContextBraid action already holds is flagged
    /// with that action — regardless of the text form it was stored in.
    func testConflictEvaluationFlagsDuplicatesAcrossActions() {
        let bindings = [
            "open_cockpit": "Alt+Cmd+C",
            "pause": "Alt+Cmd+P",
        ]
        if case let .duplicate(action) = HotKeyConflicts.evaluate(
            action: "cycle_project", candidate: "Cmd+Alt+P", bindings: bindings)
        {
            XCTAssertEqual(action, "pause", "the conflict names the colliding action")
        } else {
            XCTFail("the duplicate must be flagged")
        }
        XCTAssertNil(
            HotKeyConflicts.evaluate(
                action: "open_cockpit", candidate: "Alt+Cmd+C", bindings: bindings),
            "re-saving an action's own binding is not a conflict"
        )
        XCTAssertNil(
            HotKeyConflicts.evaluate(
                action: "cycle_project", candidate: "Alt+Cmd+J", bindings: bindings),
            "a free combo answers no conflict"
        )
    }

    /// An unparsable candidate is flagged invalid instead of being sent to
    /// the daemon's grammar gate.
    func testConflictEvaluationFlagsInvalidCandidates() {
        if case .invalid = HotKeyConflicts.evaluate(
            action: "pause", candidate: "bare", bindings: [:])
        {
            // flagged
        } else {
            XCTFail("a bare key is invalid")
        }
    }

    /// The describe → row derivation: per-action binding lookup, the
    /// per-action enable (the binding presence — an unbound action never
    /// registers) and the current-binding conflict badge.
    func testDerivationFoldsDescribeIntoRows() {
        let result = ShortcutsDescribeResult(
            actions: [
                ShortcutsActionEntry(
                    help: "Open the ContextBraid cockpit window.",
                    id: "open_cockpit",
                    label_key: "shortcuts.action.open_cockpit",
                    raycast_hint: "In Raycast, set a Hotkey for the “Open Project Cockpit” command (Settings → Extensions → ContextBraid)."
                ),
                ShortcutsActionEntry(
                    help: "Open the command palette.",
                    id: "open_palette",
                    label_key: "shortcuts.action.open_palette",
                    raycast_hint: "No Raycast command opens the palette (it is the app's own switcher); bind it here."
                ),
            ],
            bindings: [
                ShortcutsBinding(accelerator: "Alt+Cmd+C", action: "open_cockpit")
            ],
            problems: []
        )
        let state = HotKeyState.derive(from: result)
        XCTAssertEqual(state.rows.count, 2)
        XCTAssertEqual(state.rows[0].binding, "Alt+Cmd+C")
        XCTAssertTrue(state.rows[0].enabled, "the binding is the per-action enable")
        XCTAssertNil(state.rows[0].conflictOwner, "a free combo carries no badge")
        XCTAssertNil(state.rows[1].binding)
        XCTAssertFalse(state.rows[1].enabled, "unbound = per-action off")
        XCTAssertEqual(state.rows[0].labelKey, "shortcuts.action.open_cockpit")
        XCTAssertFalse(state.rows[0].raycastHint.isEmpty, "T3: the instruction rides the row")
    }

    /// A row whose current binding shadows a system combo shows the badge
    /// (the daemon accepted it before the catalogue grew — the pane is
    /// honest about the clash, INV-15).
    func testDerivationFlagsSystemConflictsOnCurrentBindings() {
        let result = ShortcutsDescribeResult(
            actions: [
                ShortcutsActionEntry(
                    help: "Open the command palette.",
                    id: "open_palette",
                    label_key: "shortcuts.action.open_palette",
                    raycast_hint: "bind it here"
                )
            ],
            bindings: [
                ShortcutsBinding(accelerator: "Cmd+Space", action: "open_palette")
            ],
            problems: []
        )
        let state = HotKeyState.derive(from: result)
        XCTAssertEqual(
            state.rows[0].conflictOwner.map { $0.contains("Spotlight") },
            Optional(true),
            "the pane badges the clash: \(String(describing: state.rows[0].conflictOwner))"
        )
    }
}
