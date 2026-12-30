// `MenuBarView.swift` — the native menu bar (M92 T1/T2/T3/T4,
// `docs/milestones/M92.md`).
//
// SwiftUI `MenuBarExtra` in the window style: the status icon carries the
// derived state (symbol + hierarchical tint, T4's dark/light/tinted
// answer — template-style hierarchical symbols re-read on every menu-bar
// appearance), the badge shows the attention count, and the popover hosts
// the T2 menu: the attention queue, the active workspaces with the mute
// quick toggle, the recent repos (detailed layout), the pause toggle and
// the cockpit/settings entries.
//
// INV-05: row titles arrive truncated (≤ 38 chars) from the derivation
// and every row carries `.help(fullTitle)` plus an accessibility label —
// A2's VoiceOver contract. T3: nothing animates on the update path except
// the one attention transition, which Reduce Motion disables.

import BraidClient
import BraidDesign
import BraidUI
import SwiftUI

/// The popover content the menu bar item opens.
struct MenuBarView: View {
    @ObservedObject var model: MenuBarViewModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    // M120 T2: the Increase Contrast flag the alert tints resolve through
    // (the palette swap lives in BraidDesign's token layer).
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.openSettings) private var openSettings
    @Environment(\.openWindow) private var openWindow

    /// M120 T2: the Increase Contrast flag the tint decisions resolve.
    private var increasedContrast: Bool { colorSchemeContrast == .increased }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: BraidDesign.spacing) {
                statusHeader
                if !model.state.attentionQueue.isEmpty {
                    attentionSection
                }
                if !model.state.workspaces.isEmpty {
                    workspacesSection
                }
                if !model.state.recentRepos.isEmpty {
                    recentSection
                }
                Divider()
                controlsSection
                if let lastError = model.lastError {
                    Text(lastError)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                        .accessibilityLabel("Last error: \(lastError)")
                }
            }
            .padding(12)
        }
        .frame(width: 340, height: frameHeight)
        .background(BraidDesign.background)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid menu bar")
    }

    /// M125: the popover body mounts the honest disconnected section
    /// between the status header and the feed sections.
    private var statusWithRemedy: some View {
        VStack(alignment: .leading, spacing: 6) {
            statusHeader
            honestOverlay
        }
    }

    private var frameHeight: CGFloat {
        // The compact/detailed layouts differ (T4); the window keeps a
        // stable size so the popover never jumps between feed updates.
        model.state.density == .detailed ? 460 : 380
    }

    /// M125 T1/A2: the disconnected section — the popover never renders
    /// controls only while the session is down; it names the absence and
    /// carries the reconnect remedy (the state layer's `.reconnect`).
    private var disconnectedSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("The daemon session is down — alerts and status are stale.")
                .font(.caption)
                .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                .accessibilityLabel("The daemon session is down — alerts and status are stale")
            Button("Reconnect") {
                Task { await model.reconnect() }
            }
            .accessibilityLabel("Reconnect the daemon session")
        }
    }

    /// The honest status sentence (INV-15) with the live counts.
    private var statusHeader: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(model.state.tooltip)
                .font(.callout.weight(.semibold))
                .foregroundStyle(BraidDesign.secondaryText)
                .accessibilityLabel(model.state.accessibilityLabel)
            // M117 T1: the attention-inbox pending count — hidden at zero
            // (an empty badge never renders), the honest number the
            // `inbox.changed` push keeps fresh (INV-04).
            if model.inboxCount > 0 {
                Text(String.localizedStringWithFormat(
                    NSLocalizedString("menu.inbox.count", comment: ""),
                    model.inboxCount
                ))
                .font(.caption.weight(.semibold))
                .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                .accessibilityLabel(String.localizedStringWithFormat(
                    NSLocalizedString("menu.inbox.count.a11y", comment: ""),
                    model.inboxCount
                ))
            }
            if model.state.paused {
                Text("Notifications are paused — resume to deliver alerts.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
                    .accessibilityLabel("ContextBraid notifications are paused")
            }
        }
        .animation(
            AccessibilityPresentation.attentionAnimation(reduceMotion: reduceMotion),
            value: model.state.badgeCount
        )
    }

    /// T2: the attention queue — agent alerts and failing-CI branches,
    /// each row carrying the full text in its tooltip (INV-05). M120 T2:
    /// the alert tint rides the Increase Contrast palette; the shape (⚡/✗)
    /// and the full text carry the meaning without it.
    @ViewBuilder
    private var honestOverlay: some View {
        if model.state.iconState.remedy == .reconnect {
            disconnectedSection
        }
    }

    private var attentionSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            sectionTitle("Needs Attention")
            ForEach(model.state.attentionQueue) { item in
                Button {
                    openCockpit()
                } label: {
                    HStack(spacing: 6) {
                        Text(item.kind == .ciFailure ? "✗" : "⚡")
                            .foregroundStyle(BraidDesign.alertColor(increasedContrast: increasedContrast))
                        Text(item.title)
                            .lineLimit(1)
                    }
                }
                .buttonStyle(.plain)
                .help(item.fullTitle)
                .accessibilityLabel(item.fullTitle)
            }
        }
    }

    /// T2: the active workspaces with the per-repo mute quick toggle.
    private var workspacesSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            sectionTitle("Active Workspaces")
            ForEach(model.state.workspaces) { workspace in
                HStack(spacing: 6) {
                    Text("\(workspace.glyph) \(workspace.repo)")
                        .lineLimit(1)
                    if let branch = workspace.branch {
                        Text(branch)
                            .font(.caption)
                            .foregroundStyle(BraidDesign.secondaryText)
                            .lineLimit(1)
                    }
                    Spacer()
                    Button(MenuBarState.muteActionTitle(muted: workspace.muted)) {
                        Task { await model.setMuted(workspace.repo, muted: !workspace.muted) }
                    }
                    .buttonStyle(.borderless)
                    .font(.caption)
                    .help(
                        workspace.muted
                            ? "Clear the mute window for \(workspace.repo)"
                            : "Mute \(workspace.repo) notifications for 8 hours"
                    )
                    .accessibilityLabel(
                        "\(MenuBarState.muteActionTitle(muted: workspace.muted)) \(workspace.repo)"
                    )
                }
                .help(workspace.fullTitle)
            }
        }
    }

    /// T4: the recent-repo section — the detailed layout's quick-jump list.
    private var recentSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            sectionTitle("Recent Repos")
            ForEach(model.state.recentRepos) { repo in
                Button {
                    openCockpit()
                } label: {
                    Text(repo.title)
                        .lineLimit(1)
                }
                .buttonStyle(.plain)
                .help(repo.fullTitle)
                .accessibilityLabel(repo.fullTitle)
            }
        }
    }

    /// T2: the quick toggles and the fixed entries ("Open cockpit",
    /// "Settings…").
    private var controlsSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                Task { await model.togglePause() }
            } label: {
                Text(MenuBarState.pauseActionTitle(paused: model.state.paused))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MenuBarAction.togglePause.accessibilityLabel)
            .help("Pause or resume ContextBraid notifications")

            HStack(spacing: 8) {
                Text("Layout")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
                Picker("Layout", selection: Binding(
                    get: { model.density },
                    set: { model.density = $0 }
                )) {
                    Text("Compact").tag(MenuBarDensity.compact)
                    Text("Detailed").tag(MenuBarDensity.detailed)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .accessibilityLabel("Menu bar layout density")
                .accessibilityHint("Switch between the compact and detailed layouts")
            }

            Button("Open Cockpit") {
                openCockpit()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MenuBarAction.openCockpit.accessibilityLabel)

            Button("Open Palette") {
                openWindow(id: ContextBraidApp.paletteWindowID)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MenuBarAction.openPalette.accessibilityLabel)

            Button("Settings…") {
                openSettings()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(MenuBarAction.settings.accessibilityLabel)
        }
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(BraidDesign.secondaryText)
            .accessibilityAddTraits(.isHeader)
    }

    /// The cockpit window (the M90 debug dashboard until M93's popover).
    private func openCockpit() {
        openWindow(id: ContextBraidApp.cockpitWindowID)
    }
}
