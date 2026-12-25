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

import AppKit
import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The cockpit window: keyboard-first, fast, honest.
struct CockpitView: View {
    @ObservedObject var model: CockpitViewModel
    @Environment(\.openWindow) private var openWindow
    // M120 T2: the display settings the cockpit honors — Increase
    // Contrast swaps the alert/accent tints and turns on the non-color
    // selection cue for the filter chips. (Reduce Transparency needs no
    // site here: every cockpit surface already renders opaque fills, no
    // material — the decision lives in the core where it is pinned.)
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor
    // M124 T1: the motion contract — every transition resolves through
    // BraidMotion and dies under Reduce Motion.
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var cheatSheetPresented = false

    /// M120 T2: the Increase Contrast flag the tint decisions resolve.
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    /// M120 T2: the non-color selection cue for the filter chips.
    private var selectionCue: Bool {
        AccessibilityPresentation.selectionCue(
            increaseContrast: increasedContrast,
            differentiateWithoutColor: differentiateWithoutColor
        )
    }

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
        // M124 T1: the non-blocking toast overlay — action feedback at
        // the window's bottom edge, never focus-stealing, self-dismissing
        // on the token schedule.
        .overlay(alignment: .bottom) {
            CockpitToastOverlayView(center: model.toasts)
                .padding(.bottom, BraidDesign.spacing)
        }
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

    // MARK: M125 T1 — the honest-state remedies

    /// The `.disconnected` remedy: the same start call the app shell makes,
    /// re-run on demand (the honest retry — not a navigation trick).
    private func reconnect() {
        Task {
            await model.start(
                clientVersion: ContextBraidApp.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
    }

    /// The `.noRepos` remedy: the command the detail text names, on the
    /// clipboard (M102's copy-remedy, on the native side).
    private func copyReposAddCommand() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString("braid repos add /path/to/repo", forType: .string)
    }

    /// The `.noMatches` remedy: clear the search text and untoggle every
    /// active filter chip (the two knobs the state derivation reads).
    private func clearSearchAndFilters() {
        model.searchText = ""
        for filter in model.activeFilters {
            model.toggleFilter(filter)
        }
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
            case .loading:
                // M124 T1: loading skeletons while the session opens —
                // the honest "the answer is coming" state, never a
                // spinner, never the disconnected headline mid-connect.
                CockpitSkeletonListView()
            case let .disconnected(reason):
                CockpitEmptyStateView(
                    glyph: "⌁",
                    headline: "Disconnected",
                    guidance: reason ?? "The daemon session is down.",
                    detail: "Start the daemon (`braid daemon start`) and reopen the cockpit.",
                    primaryTitle: "Reconnect",
                    primaryAction: { reconnect() }
                )
            case .noRepos:
                CockpitEmptyStateView(
                    glyph: "⌂",
                    headline: "No repositories yet",
                    guidance: "ContextBraid has not discovered any workspace on this machine.",
                    detail:
                        "Add one with `braid repo add <path>`, or browse a workspace with the browser extension installed.",
                    primaryTitle: "Copy `braid repos add` Command",
                    primaryAction: { copyReposAddCommand() }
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
                    detail: "Clear the search field or toggle the filter chips off.",
                    primaryTitle: "Clear Search & Filters",
                    primaryAction: { clearSearchAndFilters() }
                )
            }
            if let lastError = model.lastError {
                Text(lastError)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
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
                        // M120 T2: the selection cue — under Increase
                        // Contrast or Differentiate Without Color the
                        // selected state also renders as a border, never
                        // the tint alone.
                        .overlay {
                            if selectionCue, model.activeFilters.contains(filter) {
                                RoundedRectangle(cornerRadius: 9)
                                    .strokeBorder(BraidDesign.accentColor(increasedContrast: increasedContrast), lineWidth: 1.5)
                            }
                        }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(filter.accessibilityLabel)
                .accessibilityAddTraits(model.activeFilters.contains(filter) ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        // M124 T1: the chip state change animates at the `selection`
        // token; Reduce Motion renders the new state immediately.
        .animation(
            BraidMotion.animation(for: .selection, reduceMotion: reduceMotion),
            value: model.activeFilters
        )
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
        // M124 T1: subtle reorders — a background dashboard update that
        // moves rows animates the move at the `reorder` token (INV-04's
        // stable ids are what make this a move, not a rebuild); Reduce
        // Motion renders the new order immediately.
        .animation(
            BraidMotion.animation(for: .reorder, reduceMotion: reduceMotion),
            value: model.state.rows
        )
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
                        .foregroundStyle(BraidDesign.accentColor(increasedContrast: increasedContrast))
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
/// the visible status word (M120 T2's non-color indicator), badges,
/// subtitle (A2 labels ride the row's derivation). M124 T1: the status
/// change animates at the `statusChange` token and the row renders at the
/// shared fixed height (`CockpitRowMetrics`) the loading skeletons match —
/// a data update can reorder or re-tint a row, never resize it (A2).
struct CockpitRowView: View {
    let row: CockpitRow

    /// M124 T1: Reduce Motion kills the status-change transition.
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// M120 T2: the Increase Contrast flag the tint decisions resolve.
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    var body: some View {
        HStack(spacing: 8) {
            Text(row.glyph)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(row.isAlert ? BraidDesign.alertColor(increasedContrast: increasedContrast) : glyphTint)
                .frame(width: CockpitRowMetrics.glyphWidth)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(row.title)
                        .font(.system(size: 12, weight: row.kind == .repo ? .semibold : .regular))
                        .foregroundStyle(Color.white)
                        .lineLimit(1)
                    // M120 T2: the status rides shape + text, never the
                    // tint alone — the word is visible, not just the
                    // VoiceOver label.
                    if let statusWord = row.statusWord {
                        Text(statusWord)
                            .font(.system(size: 9))
                            .foregroundStyle(BraidDesign.secondaryText)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(BraidDesign.surface, in: Capsule())
                    }
                    if row.failing {
                        Text("CI ✗")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                            .accessibilityLabel("CI failed")
                    }
                    if let pr = row.prBadge {
                        Text(pr)
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(BraidDesign.accentColor(increasedContrast: increasedContrast))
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
        .frame(height: CockpitRowMetrics.rowHeight)
        // M124 T1: a status/tint/badge change cross-fades at the
        // `statusChange` token (the M120 attention animation is this
        // token); Reduce Motion renders the new state immediately.
        .animation(
            BraidMotion.animation(for: .statusChange, reduceMotion: reduceMotion),
            value: row
        )
        .help(row.fullTitle)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(row.accessibilityLabel)
    }

    private var glyphTint: Color {
        switch row.glyph {
        case "●": BraidDesign.accentColor(increasedContrast: increasedContrast)
        case "⚡": BraidDesign.alertColor(increasedContrast: increasedContrast)
        default: BraidDesign.secondaryText
        }
    }
}

/// The section header: the T1 group badges (branch, dirty count, CI/PR,
/// artifacts) at the outline's repo level. M120 T2: the alert/accent
/// tints resolve through the Increase Contrast palette; the words ride
/// the badges themselves, never the tint alone.
struct CockpitSectionHeader: View {
    let group: CockpitRepoGroup

    /// M120 T2: the Increase Contrast flag the tint decisions resolve.
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    var body: some View {
        HStack(spacing: 6) {
            Text(group.repo)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(BraidDesign.secondaryText)
            if group.failing {
                Text("CI ✗")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                    .accessibilityLabel("CI failed on \(group.branch ?? "the checked-out branch")")
            }
            if let pr = group.prBadge {
                Text(pr)
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(BraidDesign.accentColor(increasedContrast: increasedContrast))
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
    // M125 T1: the primary remedy the state layer derives (the view maps
    // it to the real view-model calls); every state also links to the
    // states-catalogue matrix (A1) — a state is never a dead end (A2).
    var primaryTitle: String? = nil
    var primaryAction: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing) {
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
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(headline). \(guidance) \(detail)")
            if let primaryTitle, let primaryAction {
                Button(primaryTitle, action: primaryAction)
                    .accessibilityLabel(primaryTitle)
            }
            Button("Open the states catalogue") {
                StatesCatalogue.open()
            }
            .accessibilityLabel("Open the states catalogue document")
            Spacer(minLength: 0)
        }
        .padding(.top, BraidDesign.spacing * 4)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

/// The M124 T1 loading skeleton: the honest "connecting" presentation.
/// Six fixed-geometry rows at the shared `CockpitRowMetrics` (A2: the
/// populated list never jumps when the skeletons hand off to it — same
/// slot height, same glyph column), pulsing at the `skeletonPulse` token;
/// static opacity under Reduce Motion.
struct CockpitSkeletonListView: View {
    var body: some View {
        VStack(alignment: .leading, spacing: CockpitRowMetrics.skeletonSpacing) {
            ForEach(0..<CockpitRowMetrics.skeletonRowCount, id: \.self) { index in
                CockpitSkeletonRowView(index: index)
            }
            Spacer(minLength: 0)
        }
        .padding(.top, BraidDesign.spacing * 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Loading the workspace outline")
    }
}

/// One skeleton row: the glyph bar, the title bar and the detail bar at
/// exactly the populated row's slot height. The bar widths vary by a
/// fixed table (deterministic, never a layout-affecting value).
struct CockpitSkeletonRowView: View {
    let index: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var pulseOn = false

    /// The fixed title-bar widths per skeleton row.
    private static let titleWidths: [CGFloat] = [200, 160, 220, 180, 140, 200]
    /// The fixed detail-bar widths per skeleton row.
    private static let detailWidths: [CGFloat] = [140, 120, 160, 110, 90, 130]

    private var titleWidth: CGFloat {
        Self.titleWidths[index % Self.titleWidths.count]
    }

    private var detailWidth: CGFloat {
        Self.detailWidths[index % Self.detailWidths.count]
    }

    var body: some View {
        HStack(spacing: 8) {
            RoundedRectangle(cornerRadius: CockpitRowMetrics.skeletonRadius)
                .fill(BraidDesign.secondaryText.opacity(pulseOn ? 0.35 : 0.18))
                .frame(width: CockpitRowMetrics.glyphWidth, height: 12)
            VStack(alignment: .leading, spacing: 4) {
                RoundedRectangle(cornerRadius: CockpitRowMetrics.skeletonRadius)
                    .fill(BraidDesign.secondaryText.opacity(pulseOn ? 0.30 : 0.15))
                    .frame(width: titleWidth, height: 11)
                RoundedRectangle(cornerRadius: CockpitRowMetrics.skeletonRadius)
                    .fill(BraidDesign.secondaryText.opacity(pulseOn ? 0.20 : 0.10))
                    .frame(width: detailWidth, height: 9)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 2)
        .frame(height: CockpitRowMetrics.rowHeight)
        .animation(
            BraidMotion.animation(for: .skeletonPulse, reduceMotion: reduceMotion)?
                .repeatForever(autoreverses: true),
            value: pulseOn
        )
        .onAppear { pulseOn.toggle() }
        .accessibilityHidden(true)
    }
}

/// The M124 T1 non-blocking toast overlay: the outcome word + title at
/// the window's bottom edge. Toasts never take focus, animate in and out
/// at the `toast` token (none under Reduce Motion) and dismiss on the
/// center's token schedule.
struct CockpitToastOverlayView: View {
    @ObservedObject var center: ToastCenter
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    var body: some View {
        VStack(spacing: 6) {
            ForEach(center.toasts) { toast in
                HStack(spacing: 6) {
                    Text(toast.kind.word)
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(Color.white)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(wordTint(toast.kind), in: Capsule())
                    Text(toast.title)
                        .font(.system(size: 11))
                        .foregroundStyle(Color.white)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(BraidDesign.surface, in: Capsule())
                .overlay {
                    Capsule().strokeBorder(BraidDesign.secondaryText.opacity(0.4), lineWidth: 0.5)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel("\(toast.kind.word): \(toast.title)")
            }
        }
        // M124 T1: the entrance/exit rides the `toast` token; the value
        // is the queue itself so insertions and dismissals both animate.
        .animation(
            BraidMotion.animation(for: .toast, reduceMotion: reduceMotion),
            value: center.toasts
        )
        .task {
            // The dismiss sweeper: a quarter-second cadence against the
            // center's injected schedule (tests sweep manually — M24).
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 250_000_000)
                center.sweep()
            }
        }
    }

    /// The word chip's tint per outcome kind — the M120 rule: the word
    /// carries the meaning, the tint only backs it up.
    private func wordTint(_ kind: CockpitToastKind) -> Color {
        switch kind {
        case .confirmed: BraidDesign.ready
        case .notice: BraidDesign.warning
        case .rolledBack, .failed:
            BraidDesign.alertColor(increasedContrast: increasedContrast)
        }
    }
}

#Preview {
    CockpitView(model: .preview())
}
