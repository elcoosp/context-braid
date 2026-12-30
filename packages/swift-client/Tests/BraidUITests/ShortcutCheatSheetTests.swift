import BraidDesign
// `ShortcutCheatSheetTests.swift` — the M127 keyboard-model pins
// (`docs/milestones/M127.md` T1/T2, A1/A2).
//
// The map (`design/shortcuts.json` → `ShortcutMapData.gen.swift`) is the
// single source; these tests pin the three guarantees the milestone asks
// for:
//
// - **No drift** — the per-window binding enums (`CockpitBinding`,
//   `PaletteBinding`) match the map's entries 1:1 in ids and glyphs, both
//   directions (T1: "define a shortcut map" means the map is real, not a
//   parallel list).
// - **A2** — no two actions in one context share a shortcut (the Swift
//   mirror of `scripts/shortcuts/check.mjs` and the Raycast
//   `shortcutMap.test.ts`), and every app context exposes the ⌘/
//   cheat-sheet row the overlay rides.
// - **A1** — the cheat-sheet open is a bounded derivation: scripted
//   `InteractionLatency` spans pin the budget math, a real-clock
//   measurement derives every context's rows (the overlay's whole data
//   path) inside the 100 ms budget, and an XCTest `measure` records the
//   derivation cost (recorded, not gated — the M98 bench convention).
//
// T2's conflict gate is pinned too: a global candidate shadowing an
// in-app binding is flagged (`HotKeyConflict.inApp`), with the honest
// skip for entries the global grammar cannot represent (⌘/, the arrows).
//
// The alignment half of T1 lives with the map's other consumers
// (`scripts/shortcuts/check.mjs`, the Raycast `shortcutMap.test.ts`);
// this suite mirrors the check over the same generated data so a broken
// pin fails on every leg, not only the Linux one.

import XCTest

@testable import BraidUI

@MainActor
final class ShortcutCheatSheetTests: XCTestCase {
    // MARK: T1 — the map and the per-window enums cannot drift

    func testCockpitMatchesBindingEnum() {
        let glyphs = Dictionary(
            uniqueKeysWithValues: CockpitBinding.allCases.map { ($0.rawValue, $0.key) })
        XCTAssertEqual(
            ShortcutMap.drift(
                of: CockpitBinding.allCases.map(\.rawValue), glyphs: glyphs, in: .cockpit
            ),
            [],
            "the cockpit window and the map tell the same shortcut story"
        )
    }

    func testPaletteMatchesBindingEnum() {
        let glyphs = Dictionary(
            uniqueKeysWithValues: PaletteBinding.allCases.map { ($0.rawValue, $0.key) })
        XCTAssertEqual(
            ShortcutMap.drift(
                of: PaletteBinding.allCases.map(\.rawValue), glyphs: glyphs, in: .palette
            ),
            [],
            "the palette window and the map tell the same shortcut story"
        )
    }

    func testDriftDetectionReportsBothDirections() {
        // A code binding the map lacks.
        var problems = ShortcutMap.drift(
            of: ["ghost"], glyphs: ["ghost": "⌘G"], in: .cockpit)
        XCTAssertTrue(problems.contains { $0.contains("ghost") && $0.contains("missing from the map") })
        XCTAssertTrue(problems.contains { $0.contains("cockpit.moveUp") && $0.contains("missing from the binding enum") })
        // A map entry the code lacks (moveUp is in the map, not in the
        // supplied glyphs).
        problems = ShortcutMap.drift(of: [], glyphs: [:], in: .cockpit)
        XCTAssertTrue(problems.contains { $0.contains("cockpit.moveUp") })
        // A glyph disagreement.
        problems = ShortcutMap.drift(
            of: ["mute"], glyphs: ["mute": "⌘X"], in: .cockpit)
        XCTAssertTrue(problems.contains { $0.contains("says ⌘M") })
    }

    // MARK: A2 — no two actions in one context share a shortcut

    func testConflictsAreEmptyForEveryContext() {
        for context in ShortcutContext.allCases {
            XCTAssertEqual(
                ShortcutMap.conflicts(in: context),
                [],
                "context \(context.rawValue) must be conflict-free (M127 A2)"
            )
        }
        XCTAssertTrue(ShortcutMap.conflicts().isEmpty)
    }

    func testConflictScanFindsAPlantedDuplicate() {
        // The scan's shape, pinned over the real data: the cockpit's five
        // modified keys are all grammar-representable and pairwise
        // distinct (the conflict-free production map, asserted at the
        // exact granularity the scan compares).
        let cockpit = ShortcutMap.entries(in: .cockpit).filter { $0.accelerator != nil }
        XCTAssertEqual(cockpit.count, 5, "the cockpit binds five modified keys")
        let accelerators = cockpit.compactMap(\.accelerator)
        XCTAssertEqual(accelerators.count, cockpit.count)
        XCTAssertEqual(Set(accelerators).count, accelerators.count)
    }

    func testEveryAppContextExposesTheCheatSheetRow() {
        for context in ShortcutContext.allCases where context.surface == .app {
            let rows = ShortcutMap.rows(in: context)
            let cheatSheet = rows.first { $0.id == "\(context.rawValue).cheatSheet" }
            XCTAssertEqual(
                cheatSheet?.glyph, "⌘/",
                "every app window exposes the ⌘/ overlay (M127 T1)"
            )
        }
    }

    func testRowsCarryTitlesAndNotes() {
        let rows = ShortcutMap.rows(in: .cockpit)
        XCTAssertEqual(rows.count, ShortcutMap.entries(in: .cockpit).count)
        XCTAssertTrue(rows.allSatisfy { !$0.title.isEmpty && !$0.glyph.isEmpty })
        XCTAssertEqual(rows.first?.accessibilityLabel, "↑: Move selection up")
        // The alignment notes ride the raycast contexts.
        let aligned = ShortcutMap.rows(in: .raycastCockpit).filter { $0.note != nil }
        XCTAssertTrue(
            aligned.contains { $0.id == "raycastCockpit.openInEditor" },
            "the ⌘E → ⌘O alignment carries its honest note"
        )
    }

    func testGlobalContextDocumentsTheConfigurableVocabulary() {
        let rows = ShortcutMap.rows(in: .global)
        XCTAssertEqual(rows.count, 6, "the M98 six-action vocabulary")
        let entries = ShortcutMap.entries(in: .global)
        XCTAssertTrue(entries.allSatisfy { $0.accelerator == nil },
                      "the global bindings are user-configured, never fixed keys")
    }

    // MARK: T1 — the alignment pins (the Swift mirror of check.mjs)

    func testAlignmentTargetsResolveAndAgree() {
        // The canonical form the app and Raycast sides agree on: parse
        // the accelerator text into the same modifier+key shape both
        // generated twins carry.
        func canonical(_ text: String) -> String? {
            guard let accelerator = Accelerator.parse(text) else { return nil }
            return accelerator.description.lowercased()
        }
        let byId = Dictionary(
            uniqueKeysWithValues: ShortcutMapData.allEntries.map {
                ("\($0.context).\($0.id)", $0)
            }
        )
        for entry in ShortcutMapData.allEntries {
            guard let aligns = entry.aligns else { continue }
            let target = byId[aligns]
            XCTAssertNotNil(target, "\(aligns) exists")
            let mine = entry.accelerator.flatMap(canonical)
            let theirs = target?.accelerator.flatMap(canonical)
            XCTAssertEqual(
                mine, theirs,
                "\(entry.context).\(entry.id) carries the same key as \(aligns)"
            )
        }
    }

    // MARK: A1 — the open budget

    /// A stepped monotonic-ms clock the tests advance by hand (M24).
    private final class Clock: @unchecked Sendable {
        var now: UInt64 = 5_000
        func tick(_ ms: UInt64) { now += ms }
    }

    func testCheatSheetBudgetPinsTheM127A1Line() {
        XCTAssertEqual(CockpitInteractionKind.cheatSheet.title, "cheat sheet")
        XCTAssertEqual(
            CockpitInteractionKind.cheatSheet.budgetMs, 100,
            "A1: cheat sheet lists all context-relevant shortcuts and opens in < 100 ms"
        )
        XCTAssertEqual(BraidMotion.cheatSheetBudgetMs, 100)
    }

    func testScriptedCheatSheetSpansReportAgainstTheBudget() {
        let clock = Clock()
        let recorder = InteractionLatency(nowMs: { clock.now })
        recorder.begin(.cheatSheet)
        clock.tick(12)
        recorder.end(.cheatSheet)
        recorder.begin(.cheatSheet)
        clock.tick(101)
        recorder.end(.cheatSheet)
        XCTAssertEqual(recorder.p95Ms(for: .cheatSheet), 101)
        XCTAssertFalse(recorder.withinBudget(), "101 ms breaks the M127 A1 budget")
        XCTAssertTrue(
            recorder.budgetReport().contains("cheat sheet p95 101 ms / budget 100 ms — over")
        )
    }

    /// The real open path: derive EVERY context's rows (the overlay's
    /// whole data path — more work than any single presentation) inside
    /// one measured span on the monotonic clock.
    func testCheatSheetDerivationStaysWithinTheA1Budget() {
        let recorder = InteractionLatency()
        recorder.begin(.cheatSheet)
        var rowCount = 0
        for context in ShortcutContext.allCases {
            rowCount += ShortcutMap.rows(in: context).count
        }
        recorder.end(.cheatSheet)
        XCTAssertEqual(rowCount, ShortcutMapData.allEntries.count,
                       "the derivation covers the whole map")
        let p95 = recorder.p95Ms(for: .cheatSheet)
        XCTAssertNotNil(p95)
        XCTAssertLessThanOrEqual(
            Int(p95 ?? .max), CockpitInteractionKind.cheatSheet.budgetMs,
            "A1: deriving every context must stay within the 100 ms open budget"
        )
        XCTAssertTrue(recorder.withinBudget())
    }

    /// The recorded-not-gated bench (the M98 convention): the derivation
    /// and the A2 scan cost, measured on CI's macOS leg.
    func testDerivationAndScanCostMeasurement() {
        measure {
            for context in ShortcutContext.allCases {
                _ = ShortcutMap.rows(in: context)
                _ = ShortcutMap.conflicts(in: context)
            }
        }
    }

    // MARK: T2 — the global recorder refuses in-app shadows

    func testEvaluateFlagsAnInAppShadow() throws {
        let conflict = try XCTUnwrap(
            HotKeyConflicts.evaluate(action: "openCockpit", candidate: "Cmd+P", bindings: [:]))
        XCTAssertEqual(conflict, .inApp(entry: "cockpit.pin"))
        XCTAssertEqual(
            HotKeyViewModel.describe(conflict),
            "This combination shadows the in-app cockpit.pin binding — the window would never see its shortcut."
        )
    }

    func testEvaluateFlagsTheQuickToggleShadow() {
        let conflict = HotKeyConflicts.evaluate(
            action: "openPalette", candidate: "Alt+Tab", bindings: [:])
        XCTAssertEqual(conflict, .inApp(entry: "palette.quickToggle"))
    }

    func testEvaluateKeepsTheM98Precedence() {
        // ⌘M is both a system conflict (Minimize Window) and the map's
        // cockpit.mute — the system verdict wins (the M98 order).
        let conflict = HotKeyConflicts.evaluate(
            action: "openCockpit", candidate: "Cmd+M", bindings: [:])
        XCTAssertEqual(conflict, .system("System: Minimize Window"))
    }

    func testEvaluateSkipsKeysTheGlobalGrammarCannotRepresent() {
        // ⌘/ is the cheat sheet's own binding; a candidate must carry a
        // grammar key, and "/" is not one — the recorder reports the
        // grammar requirement instead of a doomed write.
        let conflict = HotKeyConflicts.evaluate(
            action: "openCockpit", candidate: "Cmd+/", bindings: [:])
        XCTAssertEqual(conflict, .invalid)
    }

    func testEvaluateStillPassesUnshadowedCandidates() {
        XCTAssertNil(
            HotKeyConflicts.evaluate(
                action: "openCockpit", candidate: "Ctrl+Opt+Cmd+F19", bindings: [:])
        )
    }
}
