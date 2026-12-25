// `SessionDetailView.swift` — the session detail window (M95 T1–T3,
// `docs/milestones/M95.md`).
//
// A 1:1 projection of `SessionDetailState` (ADR 0020 §4): the T1 layout —
// the header (title, status, kind, ages), the turn timeline with
// durations and statuses (metadata only), the artifact list, the
// git/PR/CI cards, the M69 binding explanation and the honest notes
// section — plus the T2 action bar (every button rides a real daemon
// seam; absent seams render no button, INV-15). The M140 apply plan
// previews before the confirm (INV-12), the pack copy rides the routed
// pasteboard payload, and the window opens on the T3 deep link
// (`braid://session/<id>`, the session route M99's scheme formalizes).

import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The session detail window: one session's whole story, honestly.
struct SessionDetailView: View {
    @ObservedObject var model: SessionDetailViewModel
    /// The system contrast setting the alert text resolves through (M123 A1).
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    /// M127 T1: the ⌘/ overlay's presentation state.
    @State private var cheatSheetPresented = false

    var body: some View {
        NavigationStack {
            content
                .navigationTitle(model.state.title)
                .navigationSubtitle(model.state.kindLine)
        }
        .frame(minWidth: 560, minHeight: 520)
        .background(BraidDesign.background)
        // M127: ⌘/ opens the shared cheat sheet (the window's own context;
        // its actions are button-owned today — M95 — so the map lists the
        // overlay only).
        .background {
            Button("Show keyboard shortcuts") { cheatSheetPresented = true }
                .keyboardShortcut("/", modifiers: .command)
                .opacity(0)
                .frame(width: 0, height: 0)
                .accessibilityHidden(true)
        }
        .sheet(isPresented: $cheatSheetPresented) {
            ShortcutCheatSheetView(context: .sessionDetail) { cheatSheetPresented = false }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(model.state.accessibilityLabel)
    }

    @ViewBuilder
    private var content: some View {
        switch model.state.emptyState {
        case let .disconnected(reason):
            honestState(
                title: "Not connected",
                detail: reason ?? "the daemon session is not live yet"
            )
        case .unknownSession:
            honestState(
                title: "Session not found",
                detail: model.state.conversationLine
            )
        case .populated:
            populated
        }
    }

    private var populated: some View {
        List {
            Section("Session") {
                headerLines
            }
            if !model.state.bindingReasons.isEmpty {
                Section("Why this session is here") {
                    ForEach(model.state.bindingReasons, id: \.self) { reason in
                        Text(reason)
                            .font(.caption)
                    }
                }
            }
            if let git = model.state.gitCard {
                Section("Git") {
                    gitLines(git)
                }
            }
            if let pr = model.state.prCard {
                Section("Pull request") {
                    LabeledContent(pr.badge, value: pr.title)
                    if let review = pr.reviewLine {
                        LabeledContent("Review", value: review)
                    }
                }
            }
            if let ci = model.state.ciCard {
                Section("CI") {
                    // M123 A2: the CI row renders the shared token glyphs —
                    // the failing octagon on the attention coral, the
                    // completed check on the ready green — never ad-hoc
                    // system colors.
                    let glyph = BraidDesign.sessionGlyph(for: ci.isFailure ? "failing" : "completed")
                    Label(ci.line, systemImage: glyph.symbol)
                        .foregroundStyle(glyph.color)
                }
            }
            Section {
                if let open = model.state.openTurn {
                    turnRow(open)
                }
                ForEach(model.state.timeline) { row in
                    turnRow(row)
                }
                if model.state.olderTurnCount > 0 {
                    Text("\(model.state.olderTurnCount) older turns not shown")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if let note = model.state.ringNote {
                    Text(note)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } header: {
                Text("Turn timeline")
            } footer: {
                Text("Metadata only — durations and statuses, never conversation content")
                    .font(.caption2)
            }
            if !model.state.artifactRows.isEmpty {
                Section("Artifacts") {
                    ForEach(model.state.artifactRows) { row in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(row.title)
                                .help(row.fullTitle)
                            Text(row.detail)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .accessibilityLabel(row.fullTitle)
                    }
                }
            }
            Section("Notes") {
                Text(model.state.notes.placeholder)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Actions") {
                ForEach(model.state.actions, id: \.rawValue) { action in
                    Button(action.title) {
                        Task { await model.run(action: action) }
                    }
                    .accessibilityLabel(action.accessibilityLabel)
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            outcomeBar
        }
        .onChange(of: model.copyRoute) { _, route in
            guard let route else { return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(route.text, forType: .string)
            model.clearCopyRoute()
        }
        .alert(
            "Apply plan",
            isPresented: Binding(
                get: { !model.pendingApplyPlan.isEmpty },
                set: { present in
                    if !present { model.cancelApply() }
                }
            )
        ) {
            Button("Apply") { Task { await model.confirmApply() } }
            Button("Cancel", role: .cancel) { model.cancelApply() }
        } message: {
            Text(
                "The dry run plans \(model.pendingApplyPlan.count) file(s) into an isolated worktree. Apply for real?"
            )
        }
    }

    private var headerLines: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(model.state.headline)
                .font(.headline)
                .textSelection(.enabled)
            HStack(spacing: 6) {
                Text(model.state.statusText)
                    .font(.caption)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(statusTint.opacity(0.2), in: Capsule())
                Text(model.state.kindLine)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !model.state.ageLine.isEmpty {
                Text(model.state.ageLine)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Text(model.state.conversationLine)
                .font(.caption)
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
            Text(model.state.deepLink)
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .textSelection(.enabled)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    private func gitLines(_ git: SessionDetailGitCard) -> some View {
        if let branch = git.branch {
            LabeledContent("Branch", value: branch)
        }
        if let diff = git.diffSummary {
            LabeledContent("Diff summary", value: diff)
        }
        if let commit = git.lastCommitLine {
            LabeledContent("Last commit", value: commit)
        }
        if let worktree = git.worktreeLine {
            LabeledContent("Worktree", value: worktree)
        }
    }

    private func turnRow(_ row: SessionDetailTurnRow) -> some View {
        HStack {
            // M123 A2: the live/finished turn glyphs ride the shared token
            // table (bolt on the working cyan, check on the ready green).
            let glyph = BraidDesign.sessionGlyph(for: row.isLive ? "live" : "completed")
            Image(systemName: glyph.symbol)
                .foregroundStyle(glyph.color)
                // M120 T1: the glyph duplicates the status word the label
                // already reads — decorative for VoiceOver.
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.status)
                    .font(.body)
                Text("\(row.whenText)\(row.durationText.map { " · \($0)" } ?? "")")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Turn \(row.status), \(row.whenText)\(row.durationText.map { ", duration \($0)" } ?? "")")
    }

    /// The honest outcome/error bar (the palette's lastError pattern).
    private var outcomeBar: some View {
        VStack(spacing: 0) {
            if let error = model.lastError {
                Text(error)
                    .font(.caption)
                    // M123 A1: error text resolves through the design layer's
                    // Increase Contrast-aware alert color, not a raw system red.
                    .foregroundStyle(BraidDesign.alertColor(increasedContrast: colorSchemeContrast == .increased))
            }
            if let note = model.lastOutcomeNote {
                Text(note)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.bar)
        .onChange(of: model.lastOutcomeNote) { _, note in
            guard note != nil else { return }
            Task {
                try? await Task.sleep(nanoseconds: 4_000_000_000)
                model.clearOutcomeNote()
            }
        }
    }

    /// The session-status tint (M123 A2: the generated token table —
    /// live rides the working cyan, stale/blind the warning amber, the
    /// no-demand states the neutral gray — the pre-M123 switch guessed
    /// its own green/orange/gray per surface).
    private var statusTint: Color {
        BraidDesign.sessionGlyph(for: model.state.statusText).color
    }

    private func honestState(title: String, detail: String) -> some View {
        // M125 T1/A2: the honest states carry their remedy — a dropped
        // session reconnects through the same start call the app shell
        // makes; an unknown session links to the states catalogue.
        ContentUnavailableView {
            Label(title, systemImage: "questionmark.bubble")
        } description: {
            Text(detail)
        } actions: {
            if model.state.emptyState.remedy == .reconnect {
                Button("Reconnect") {
                    Task {
                        await model.start(
                            clientVersion: ContextBraidApp.clientVersion,
                            socketPath: BraidClient.defaultSocketPath()
                        )
                    }
                }
            }
            Button("Open the states catalogue") {
                StatesCatalogue.open()
            }
        }
    }
}
