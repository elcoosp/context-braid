// `PaletteView.swift` — the global command palette window (M94 T1–T4,
// `docs/milestones/M94.md`).
//
// A 1:1 projection of `PaletteState` (ADR 0020 §4): the T1 switcher —
// search field with the `>`/`@`/`#` scope grammar, the fuzzy+frecency
// ranked results with glyphs, subtitles and the T3 match explanations,
// per-result action menus — plus the keyboard map (⏎ runs, arrows move,
// esc clears, ⌥⇥ toggles to the previous workspace) and the honest
// empty states. INV-05: the row title is truncated by the derivation and
// the full text rides the tooltip and VoiceOver labels (A2).

import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The command palette window: fast, keyboard-first, honest.
struct PaletteView: View {
    @ObservedObject var model: PaletteViewModel
    @Environment(\.openSettings) private var openSettings
    @Environment(\.openWindow) private var openWindow
    /// M127 T1: the ⌘/ overlay's presentation state.
    @State private var cheatSheetPresented = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            searchField
            Divider()
            content
            Divider()
            footer
        }
        .frame(minWidth: 560, minHeight: 380)
        .background(BraidDesign.background)
        .background {
            shortcutMap
        }
        .sheet(isPresented: $cheatSheetPresented) {
            ShortcutCheatSheetView(context: .palette) { cheatSheetPresented = false }
        }
        .onChange(of: model.uiRoute) { _, route in
            guard let route else { return }
            routeCommand(route)
            model.clearUIRoute()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid palette")
    }

    // MARK: T1 — the search field and the results

    private var searchField: some View {
        TextField("Search repos, sessions, artifacts — > actions, @ sessions, # repos", text: $model.searchText)
            .textFieldStyle(.roundedBorder)
            .font(.system(size: 14))
            .padding(BraidDesign.spacing / 2)
            .accessibilityLabel("Search the palette")
            .accessibilityHint("Prefix > scopes actions, @ sessions, # repositories")
    }

    @ViewBuilder
    private var content: some View {
        switch model.state.emptyState {
        case .populated:
            resultList
        case let .disconnected(reason):
            PaletteEmptyStateView(
                glyph: "⌁",
                headline: "Disconnected",
                guidance: reason ?? "The daemon session is down.",
                detail: "Start the daemon (`braid daemon start`) and reopen the palette."
            )
        case .noData:
            PaletteEmptyStateView(
                glyph: "⌘",
                headline: "Nothing tracked yet",
                guidance: "ContextBraid has not discovered a workspace on this machine.",
                detail:
                    "Add one with `braid repo add <path>`, or browse a workspace with the browser extension installed."
            )
        case .noMatches:
            PaletteEmptyStateView(
                glyph: "⌕",
                headline: "No results match",
                guidance: "The query — and its scope prefix — matched nothing.",
                detail: "Shorten the query or drop the scope prefix."
            )
        }
    }

    /// T1: the ranked list over stable-id results; the selection binds by
    /// id, so background updates reorder rows without moving it.
    private var resultList: some View {
        List(selection: Binding(
            get: { model.state.selectionId },
            set: { model.select($0) }
        )) {
            ForEach(model.state.results) { result in
                PaletteResultRow(result: result) { actionId in
                    Task { await model.runAction(id: actionId) }
                }
                .tag(result.id)
            }
        }
        .listStyle(.inset)
        .scrollContentBackground(.hidden)
        .accessibilityLabel(model.state.accessibilityLabel)
    }

    // MARK: The footer — the keyboard catalogue and the toggle target

    private var footer: some View {
        HStack(spacing: 8) {
            ForEach(PaletteBinding.allCases, id: \.self) { binding in
                Text(binding.key)
                    .font(.system(size: 10, weight: .semibold, design: .monospaced))
                    .foregroundStyle(BraidDesign.cyan)
                    .help(binding.title)
                    .accessibilityLabel(binding.accessibilityLabel)
            }
            Spacer(minLength: 0)
            if let plan = model.state.quickToggle {
                Button("⌥⇥ → \(plan.repoName)") {
                    Task { await model.quickToggleLastTwo() }
                }
                .buttonStyle(.plain)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(BraidDesign.cyan)
                .help("Toggle to the previous workspace: editor, browser and terminal")
                .accessibilityLabel("Quick toggle to \(plan.repoName): editor, browser and terminal")
            }
        }
        .padding(BraidDesign.spacing / 2)
    }

    // MARK: The keyboard map (A2: full keyboard operability)

    /// The typeable keys (>, @, #) are taught by the footer and typed
    /// into the field; the map binds only the non-typeable ones so the
    /// search field keeps every keystroke. M127: ⌘/ opens the shared
    /// cheat sheet for this window's context.
    private var shortcutMap: some View {
        Group {
            shortcut("Run the selected result", key: .return, modifiers: []) {
                Task { await model.runDefaultAction() }
            }
            shortcut("Toggle to the previous workspace", key: .tab, modifiers: .option) {
                Task { await model.quickToggleLastTwo() }
            }
            shortcut("Move selection up", key: .upArrow, modifiers: []) {
                model.moveUp()
            }
            shortcut("Move selection down", key: .downArrow, modifiers: []) {
                model.moveDown()
            }
            shortcut("Clear the query", key: .escape, modifiers: []) {
                model.searchText = ""
            }
            shortcut("Show keyboard shortcuts", key: "/", modifiers: .command) {
                cheatSheetPresented = true
            }
        }
        .opacity(0)
        .frame(width: 0, height: 0)
        .accessibilityHidden(true)
    }

    /// The built-in commands route here: the window opens the target and
    /// acknowledges the route (`togglePause` never routes — the view
    /// model owns the shim + read-back).
    private func routeCommand(_ command: PaletteCommand) {
        switch command {
        case .openCockpit:
            openWindow(id: ContextBraidApp.cockpitWindowID)
        case .openSettings:
            openSettings()
        case .togglePause:
            break
        }
    }

    /// One keyboard shortcut bound to a hidden, focusable button.
    private func shortcut(
        _ title: String, key: KeyEquivalent, modifiers: EventModifiers,
        _ action: @escaping () -> Void
    ) -> some View {
        Button(title, action: action)
            .keyboardShortcut(key, modifiers: modifiers)
            .accessibilityLabel(title)
    }
}

/// One palette result row: glyph, title (INV-05 truncation + full-text
/// tooltip), subtitle, the T3 match explanation and the per-result
/// action menu (T1).
struct PaletteResultRow: View {
    let result: PaletteResult
    let run: (String) -> Void

    var body: some View {
        HStack(spacing: 8) {
            Text(result.glyph)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(result.isAlert ? BraidDesign.coral : glyphTint)
                .frame(width: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(result.title)
                    .font(.system(size: 12))
                    .foregroundStyle(Color.white)
                    .lineLimit(1)
                if let subtitle = result.subtitle {
                    Text(subtitle)
                        .font(.system(size: 10))
                        .foregroundStyle(BraidDesign.secondaryText)
                        .lineLimit(1)
                }
                if let explanation = result.explanation {
                    Text("why: \(explanation)")
                        .font(.system(size: 10))
                        .foregroundStyle(BraidDesign.cyan)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            if let defaultAction = result.defaultAction {
                Text(defaultAction.title)
                    .font(.system(size: 9))
                    .foregroundStyle(BraidDesign.secondaryText)
                    .accessibilityLabel("Default action: \(defaultAction.title)")
            }
            if result.actions.count > 1 {
                Menu {
                    ForEach(result.actions) { action in
                        Button(action.title) {
                            run(action.id)
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .foregroundStyle(BraidDesign.secondaryText)
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .frame(width: 18)
                .accessibilityLabel("Actions for \(result.fullTitle)")
            }
        }
        .padding(.vertical, 2)
        .help(result.fullTitle)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(result.accessibilityLabel)
    }

    private var glyphTint: Color {
        switch result.glyph {
        case "●", "▣": BraidDesign.cyan
        case "⚡", "✗", "⚠": BraidDesign.coral
        default: BraidDesign.secondaryText
        }
    }
}

/// One honest empty state (INV-15: no fake data).
struct PaletteEmptyStateView: View {
    let glyph: String
    let headline: String
    let guidance: String
    let detail: String
    // M125 T1: the primary remedy the state layer derives; every state
    // also links to the states-catalogue matrix (A1).
    var primaryTitle: String? = nil
    var primaryAction: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing) {
            Text(glyph)
                .font(.system(size: 34, weight: .light))
                .foregroundStyle(BraidDesign.secondaryText)
                .accessibilityHidden(true)
            Text(headline)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(Color.white)
            Text(guidance)
                .font(.system(size: 12))
                .foregroundStyle(Color.white)
            Text(detail)
                .font(.system(size: 11))
                .foregroundStyle(BraidDesign.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if let primaryTitle, let primaryAction {
                Button(primaryTitle, action: primaryAction)
            }
            Button("Open the states catalogue") {
                StatesCatalogue.open()
            }
        }
        .padding(BraidDesign.spacing)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(headline). \(guidance) \(detail)")
    }
}

#Preview {
    PaletteView(model: .preview())
}
