// `CockpitView.swift` — the native cockpit window (M93 T1–T4,
// `docs/milestones/M93.md`).
//
// A 1:1 projection of `CockpitState` (ADR 0020 §4): the T1 layout — search
// field, filter chips, the grouped repo → worktree → sessions outline
// with status glyphs, branch, dirty count, CI/PR badges and last activity
// — plus the T2 keyboard map (⏎/⌘O/⌘T/⌘M/⌘P/⌘/, arrows, type-to-filter)
// and the Quick Look-style detail pane. The list is a lazy `List` over
// stable-id rows (T3: SwiftUI diffing never re-renders unchanged rows),
// the selection rides the derivation's stable ids (A3), and every T4
// empty state renders its honest guidance. INV-05: the row title is
// truncated by the derivation and the full text rides the tooltip and
// VoiceOver labels (A2).

import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The cockpit window: keyboard-first, fast, honest.
struct CockpitView: View {
    @ObservedObject var model: CockpitViewModel
    @Environment(\.openWindow) private var openWindow
    @State private var cheatSheetPresented = false

    var body: some View {
        HStack(spacing: 0) {
            outlineColumn
                .frame(maxWidth: .infinity)
                .layoutPriority(1)
            Divider()
            if model.state.detail != nil {
                detailPane
                    .frame(width: 300)
            }
        }
        .frame(minWidth: 720, minHeight: 440)
        .background(BraidDesign.background)
        .sheet(isPresented: $cheatSheetPresented) {
            cheatSheet
        }
        // T2: the keyboard map. The buttons are the focusable shortcuts;
        // the ⌘/ binding opens the cheat sheet every binding renders from.
        .background {
            Group {
                shortcut("Focus selection", key: .return, modifiers: []) {
                    Task { await model.focusSelection() }
                }
                shortcut("Open in editor", key: "o", modifiers: .command) {
                    Task { await model.openInEditor() }
                }
                shortcut("Open in terminal", key: "t", modifiers: .command) {
                    Task { await model.openInTerminal() }
                }
                shortcut("Toggle mute", key: "m", modifiers: .command) {
                    Task { await model.toggleMuteSelection() }
                }
                shortcut("Pin session", key: "p", modifiers: .command) {
                    Task { await model.pinSelection() }
                }
                shortcut("Keyboard shortcuts", key: "/", modifiers: .command) {
                    cheatSheetPresented = true
                }
                shortcut("Move selection up", key: .upArrow, modifiers: []) {
                    model.moveSelection(.moveUp)
                }
                shortcut("Move selection down", key: .downArrow, modifiers: []) {
                    model.moveSelection(.moveDown)
                }
            }
            .opacity(0)
            .frame(width: 0, height: 0)
            .accessibilityHidden(true)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid cockpit")
    }

    // MARK: T1 — the outline column

    private var outlineColumn: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing / 2) {
            searchField
            filterChips
            Divider()
            switch model.state.emptyState {
            case .populated:
                outlineList
            case let .disconnected(reason):
                CockpitEmptyStateView(
                    glyph: "⌁",
                    headline: "Disconnected",
                    guidance: reason ?? "The daemon session is down.",
                    detail: "Start the daemon (`braid daemon start`) and reopen the cockpit."
                )
            case .noRepos:
                CockpitEmptyStateView(
                    glyph: "⌂",
                    headline: "No repositories yet",
                    guidance: "ContextBraid has not discovered any workspace on this machine.",
                    detail:
                        "Add one with `braid repo add <path>`, or browse a workspace with the browser extension installed."
                )
            case .noSessions:
                CockpitEmptyStateView(
                    glyph: "◌",
                    headline: "No agent sessions",
                    guidance:
                        "Repos are tracked, but no browser tab, editor companion or CLI agent is reporting.",
                    detail:
                        "Install or enable the browser extension, or run an agent inside a tracked repository."
                )
            case .adaptersBlind:
                CockpitEmptyStateView(
                    glyph: "⚠",
                    headline: "The extension cannot read the matched pages",
                    guidance:
                        "Every reporting tab is adapter-blind: the page matched, but its agent state is unreadable.",
                    detail:
                        "Reload the affected tabs, or check the extension's page permissions. This state is honest, never idle."
                )
            case .noMatches:
                CockpitEmptyStateView(
                    glyph: "⌕",
                    headline: "No rows match",
                    guidance: "The current search and filters hide every row.",
                    detail: "Clear the search field or toggle the filter chips off."
                )
            }
            if let lastError = model.lastError {
                Text(lastError)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("Last error: \(lastError)")
            }
        }
        .padding(BraidDesign.spacing)
    }

    /// T2: the type-to-filter search field.
    private var searchField: some View {
        TextField("Search repositories, sessions, URLs…", text: $model.searchText)
            .textFieldStyle(.roundedBorder)
            .font(.system(size: 13))
            .accessibilityLabel("Search the cockpit rows")
            .accessibilityHint("Filters repositories and sessions as you type")
    }

    /// T1: the filter chips (attention/working/ZIP/artifacts/muted).
    private var filterChips: some View {
        HStack(spacing: 6) {
            ForEach(CockpitFilter.allCases, id: \.self) { filter in
                Button {
                    model.toggleFilter(filter)
                } label: {
                    Text(filter.title)
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(
                            RoundedRectangle(cornerRadius: 9)
                                .fill(model.activeFilters.contains(filter)
                                    ? BraidDesign.cyan.opacity(0.25)
                                    : BraidDesign.surface)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityLabel(filter.accessibilityLabel)
                .accessibilityAddTraits(model.activeFilters.contains(filter) ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
    }

    /// T3: the lazy list over value-stable rows; A3: the selection binds
    /// by stable id, so reordered background updates never move it.
    private var outlineList: some View {
        List(selection: Binding(
            get: { model.state.selectionId },
            set: { model.select($0) }
        )) {
            ForEach(model.state.groups) { group in
                Section {
                    ForEach(group.rows) { row in
                        CockpitRowView(row: row)
                            .tag(row.id)
                    }
                } header: {
                    // The section header carries the group badges the T1
                    // layout names; the repo row itself stays selectable
                    // for ⌘O/⌘T/⌘M.
                    CockpitSectionHeader(group: group)
                }
            }
        }
        .listStyle(.sidebar)
        .scrollContentBackground(.hidden)
        .accessibilityLabel(model.state.accessibilityLabel)
    }

    // MARK: T2 — the Quick Look-style detail pane

    private var detailPane: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: BraidDesign.spacing) {
                if let detail = model.state.detail {
                    Text(detail.headline)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(Color.white)
                        .textSelection(.enabled)
                    ForEach(detail.lines, id: \.label) { line in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(line.label)
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(BraidDesign.secondaryText)
                            Text(line.value)
                                .font(.system(size: 12))
                                .foregroundStyle(Color.white)
                                .textSelection(.enabled)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("\(line.label): \(line.value)")
                    }
                    Button("Open in editor") {
                        Task { await model.openInEditor() }
                    }
                    .accessibilityLabel("Open the selected repository in the editor")
                } else {
                    Text("Select a row for the detail pane.")
                        .font(.system(size: 12))
                        .foregroundStyle(BraidDesign.secondaryText)
                }
                Spacer(minLength: 0)
                Button("Debug Dashboard") {
                    openWindow(id: ContextBraidApp.debugWindowID)
                }
                .font(.caption)
                .accessibilityLabel("Open the M90 debug dashboard window")
            }
            .padding(BraidDesign.spacing)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(BraidDesign.surface)
        .frame(maxHeight: .infinity)
    }

    // MARK: T2 — the cheat sheet (⌘/)

    private var cheatSheet: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing) {
            Text("Keyboard shortcuts")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Color.white)
            ForEach(CockpitBinding.allCases, id: \.self) { binding in
                HStack(spacing: BraidDesign.spacing / 2) {
                    Text(binding.key)
                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                        .frame(width: 44, alignment: .leading)
                        .foregroundStyle(BraidDesign.cyan)
                    Text(binding.title)
                        .font(.system(size: 12))
                        .foregroundStyle(Color.white)
                    Spacer(minLength: 0)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel(binding.accessibilityLabel)
            }
            HStack {
                Spacer(minLength: 0)
                Button("Done") { cheatSheetPresented = false }
            }
        }
        .padding(BraidDesign.spacing * 2)
        .frame(width: 360)
        .background(BraidDesign.background)
    }

    /// One keyboard shortcut bound to a hidden, focusable button (A2: the
    /// full map works with no mouse).
    private func shortcut(
        _ title: String, key: KeyEquivalent, modifiers: EventModifiers,
        _ action: @escaping () -> Void
    ) -> some View {
        Button(title, action: action)
            .keyboardShortcut(key, modifiers: modifiers)
            .accessibilityLabel(title)
    }
}

/// One outline row: glyph, title (INV-05 truncation + full-text tooltip),
/// badges, subtitle (A2 labels ride the row's derivation).
struct CockpitRowView: View {
    let row: CockpitRow

    var body: some View {
        HStack(spacing: 8) {
            Text(row.glyph)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(row.isAlert ? BraidDesign.coral : glyphTint)
                .frame(width: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(row.title)
                        .font(.system(size: 12, weight: row.kind == .repo ? .semibold : .regular))
                        .foregroundStyle(Color.white)
                        .lineLimit(1)
                    if row.failing {
                        Text("CI ✗")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(BraidDesign.coral)
                            .accessibilityLabel("CI failed")
                    }
                    if let pr = row.prBadge {
                        Text(pr)
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(BraidDesign.cyan)
                            .accessibilityLabel("Pull request \(pr)")
                    }
                    if row.muted {
                        Text("muted")
                            .font(.system(size: 9))
                            .foregroundStyle(BraidDesign.secondaryText)
                            .accessibilityLabel("Muted")
                    }
                }
                if let detail = row.detail {
                    Text(detail)
                        .font(.system(size: 10))
                        .foregroundStyle(BraidDesign.secondaryText)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            if let branch = row.branch {
                Text(branch)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(BraidDesign.secondaryText)
                    .lineLimit(1)
            }
        }
        .padding(.vertical, 2)
        .help(row.fullTitle)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(row.accessibilityLabel)
    }

    private var glyphTint: Color {
        switch row.glyph {
        case "●": BraidDesign.cyan
        case "⚡": BraidDesign.coral
        default: BraidDesign.secondaryText
        }
    }
}

/// The section header: the T1 group badges (branch, dirty count, CI/PR,
/// artifacts) at the outline's repo level.
struct CockpitSectionHeader: View {
    let group: CockpitRepoGroup

    var body: some View {
        HStack(spacing: 6) {
            Text(group.repo)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(BraidDesign.secondaryText)
            if group.failing {
                Text("CI ✗")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("CI failed on \(group.branch ?? "the checked-out branch")")
            }
            if let pr = group.prBadge {
                Text(pr)
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(BraidDesign.cyan)
                    .accessibilityLabel("Open pull request \(pr)")
            }
            if group.muted {
                Text("muted")
                    .font(.system(size: 9))
                    .foregroundStyle(BraidDesign.secondaryText)
                    .accessibilityLabel("Repository muted")
            }
            if group.zipCount > 0 {
                Text("\(group.zipCount) ZIP")
                    .font(.system(size: 9))
                    .foregroundStyle(BraidDesign.secondaryText)
                    .accessibilityLabel("\(group.zipCount) captured ZIP archives")
            }
            if group.artifactCount > 0 {
                Text("\(group.artifactCount) artifacts")
                    .font(.system(size: 9))
                    .foregroundStyle(BraidDesign.secondaryText)
                    .accessibilityLabel("\(group.artifactCount) captured artifacts")
            }
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }
}

/// One T4 empty state: the honest headline, the guidance sentence and the
/// next-step detail (no fake data, INV-15).
struct CockpitEmptyStateView: View {
    let glyph: String
    let headline: String
    let guidance: String
    let detail: String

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
        }
        .padding(.top, BraidDesign.spacing * 4)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(headline). \(guidance) \(detail)")
    }
}

#Preview {
    CockpitView(model: .preview())
}
