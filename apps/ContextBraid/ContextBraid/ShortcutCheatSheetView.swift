// `ShortcutCheatSheetView.swift` — the app-wide ⌘/ cheat-sheet overlay
// (M127, `docs/milestones/M127.md` T1/A1: "implement a ⌘/ cheat-sheet
// overlay … lists all context-relevant shortcuts and opens in < 100 ms").
//
// One view, every window: the cockpit, palette, session detail and
// settings windows all present this sheet with their own
// `ShortcutContext`, and the rows render from the generated map
// (`BraidUI/ShortcutMapData.gen.swift`, `design/shortcuts.json`) — never
// from a per-view list that can drift. The data is an in-memory constant,
// so the open path has no I/O and no decode; the A1 budget is the
// derivation the `InteractionLatency` `.cheatSheet` kind measures (the
// cockpit's model records it, `ShortcutCheatSheetTests` pins it).
//
// The global hotkeys are intentionally NOT listed as fixed keys — they
// are user-configured (M98), so the footer points at Settings → Shortcuts
// instead of guessing keys the config may have moved (INV-15: honest
// state).

import BraidDesign
import BraidUI
import SwiftUI

/// The ⌘/ overlay: the presenting context's shortcut map.
struct ShortcutCheatSheetView: View {
    /// The surface whose shortcuts the sheet lists.
    let context: ShortcutContext
    /// The dismiss action (the presenting window's sheet binding).
    let close: () -> Void

    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    /// The rows are a pure derivation over the generated constants —
    /// computed once per presentation, no I/O on the open path (A1).
    private var rows: [CheatSheetRow] { ShortcutMap.rows(in: context) }

    var body: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing) {
            Text("Keyboard shortcuts")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Color.white)
            ForEach(rows) { row in
                HStack(alignment: .top, spacing: BraidDesign.spacing / 2) {
                    Text(row.glyph)
                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                        .frame(width: 44, alignment: .leading)
                        .foregroundStyle(BraidDesign.accentColor(increasedContrast: increasedContrast))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(row.title)
                            .font(.system(size: 12))
                            .foregroundStyle(Color.white)
                        if let note = row.note {
                            Text(note)
                                .font(.system(size: 10))
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel(row.accessibilityLabel)
            }
            if context.surface == .app {
                Text(
                    "System-wide hotkeys are customized in Settings → Shortcuts."
                )
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
            }
            HStack {
                Spacer(minLength: 0)
                Button("Done", action: close)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(BraidDesign.spacing * 2)
        .frame(width: 360)
        .background(BraidDesign.background)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Keyboard shortcuts for \(context.rawValue)")
    }
}
