// `SettingsView.swift` — the settings window (M96 T1 slice 1,
// `docs/milestones/M96.md`).
//
// The M92 placeholder owned two seams the daemon already served — the
// "Pause ContextBraid" gate (M91 T4, read back through the same honest
// toggle the menu bar uses) and the "Launch at login" registration (M91
// T1, `BraidLaunch.LoginItemService` over `SMAppService`). M96 owns the
// full window: the pane sidebar, the General/Repositories/Privacy/Advanced
// panes driven by the daemon's `config.describe` layered answer (per-
// section source layer, exact validation problems, live values) plus the
// M66 `repo.list` discovery preview. Every value renders what the daemon
// answered — the window never guesses state it did not receive (INV-15).
// The remaining M96 panes (Agents & Sites, Browsers, Editors & Terminals,
// Notifications, Shortcuts) and the search/deep-link/import-export tasks
// ride their owning seams in later slices.

import BraidClient
import BraidDesign
import BraidLaunch
import BraidUI
import SwiftUI

/// The settings window: the daemon's layered configuration, honestly
/// layered and honestly editable.
struct SettingsView: View {
    /// The settings pipeline (describe + writes, M96 T1).
    @ObservedObject var model: SettingsViewModel
    /// The menu bar model owns the pause gate (M92 T3's seam — the same
    /// honest toggle the `MenuBarExtra` renders).
    @ObservedObject var menuBar: MenuBarViewModel
    @State private var loginItemState: LoginItemState?
    @State private var loginItemNote: String?
    @State private var loginItemBusy = false

    var body: some View {
        NavigationSplitView {
            List(selection: $model.pane) {
                ForEach(SettingsPane.allCases) { pane in
                    Label(pane.title, systemImage: icon(pane))
                        .tag(pane)
                }
            }
            .listStyle(.sidebar)
            .navigationTitle("ContextBraid Settings")
        } detail: {
            paneDetail
        }
        .frame(minWidth: 640, minHeight: 420)
        .background(BraidDesign.background)
        .task { await refreshLoginItemState() }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid settings")
    }

    /// The selected pane's content, over the daemon's describe.
    @ViewBuilder
    private var paneDetail: some View {
        switch model.connection {
        case .idle, .connecting, .failed:
            SettingsEmptyState(
                headline: "Not connected",
                guidance: "The settings window could not reach the daemon.",
                detail: model.lastError ?? "Start the daemon (`braid daemon start`) and reopen the window."
            )
        case .degraded, .live:
            switch model.pane {
            case .general: generalPane
            case .repositories: repositoriesPane
            case .privacy: privacyPane
            case .advanced: advancedPane
            }
        }
    }

    // MARK: General — the pause gate, the login item, the favorite editor

    private var generalPane: some View {
        Form {
            Section("Notifications") {
                Toggle(isOn: Binding(
                    get: { menuBar.state.paused },
                    set: { _ in
                        Task { await menuBar.togglePause() }
                    }
                )) {
                    Text("Pause ContextBraid")
                    Text("Suppresses every notification until you resume; the gate persists with the daemon config.")
                }
                .disabled(menuBar.connection != .live)
                .accessibilityLabel(MenuBarAction.togglePause.accessibilityLabel)
                if menuBar.connection != .live {
                    Text("Connects to the daemon to toggle the pause gate.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }

            Section("Favorite editor") {
                if let editors = model.state.live?.editors, !editors.isEmpty {
                    Picker("Editor", selection: Binding(
                        get: { model.state.live?.favorite_editor ?? "" },
                        set: { id in
                            Task { await model.setFavoriteEditor(id) }
                        }
                    )) {
                        ForEach(editors, id: \.id) { entry in
                            Text(entry.label + (entry.installed ? "" : " (not installed)"))
                                .tag(entry.id)
                        }
                    }
                    if let error = model.lastError {
                        Text(error)
                            .font(.caption)
                            .foregroundStyle(BraidDesign.coral)
                            .accessibilityLabel("The editor change was rejected: \(error)")
                    }
                } else {
                    Text("The editor catalogue rides `config.describe`'s live values; none answered yet.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }

            Section("Login Item") {
                Toggle(isOn: Binding(
                    get: { loginItemState == .enabled },
                    set: { enabled in
                        Task { await setLoginItem(enabled) }
                    }
                )) {
                    Text("Launch daemon at login")
                    Text("Registers the daemon as a login item via SMAppService; the daemon stays supervised when the app quits.")
                }
                .disabled(loginItemBusy)
                if let note = loginItemNote {
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                        .accessibilityLabel("Login item state: \(note)")
                }
            }
        }
        .formStyle(.grouped)
    }

    // MARK: Repositories — roots, pins, ignore globs, the live preview

    private var repositoriesPane: some View {
        Form {
            Section("Roots") {
                if let roots = model.state.sectionRow("repos")?.repoRoots, !roots.isEmpty {
                    ForEach(roots, id: \.self) { root in
                        Text(root)
                            .font(.system(.body, design: .monospaced))
                            .textSelection(.enabled)
                    }
                } else {
                    Text("No roots answered; the daemon discovers its default root.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
                Text("Source layer: \(model.state.layerName("repos"))")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
            Section("Pinned repositories") {
                if let pinned = model.state.sectionRow("repos")?.pinnedRepos, !pinned.isEmpty {
                    ForEach(pinned, id: \.self) { path in
                        Text(path)
                            .font(.system(.body, design: .monospaced))
                            .textSelection(.enabled)
                    }
                } else {
                    Text("Nothing pinned — every listed repository rides a discovered root.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
            Section("Ignore globs") {
                if let ignore = model.state.sectionRow("repos")?.ignoreGlobs, !ignore.isEmpty {
                    Text(ignore.joined(separator: ", "))
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            Section("Discovered repositories (live preview)") {
                if model.state.repos.isEmpty {
                    Text("The discovery catalogue answered empty for the current roots.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                } else {
                    ForEach(model.state.repos, id: \.path) { entry in
                        HStack {
                            Text(entry.name)
                            Spacer()
                            if entry.pinned {
                                Text("pinned")
                                    .font(.caption2)
                                    .foregroundStyle(BraidDesign.cyan)
                            }
                            Text(entry.path)
                                .font(.caption)
                                .foregroundStyle(BraidDesign.secondaryText)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel(
                            "Repository \(entry.name)\(entry.pinned ? ", pinned" : "") at \(entry.path)"
                        )
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    // MARK: Privacy — the auto-download gate and the data promise

    private var privacyPane: some View {
        Form {
            Section("Artifacts") {
                Toggle(isOn: Binding(
                    get: { model.state.live?.auto_download_zip ?? false },
                    set: { enabled in
                        Task { await model.setAutoDownloadZip(enabled) }
                    }
                )) {
                    Text("Auto-download agent ZIP artifacts")
                    Text("Off by default. When enabled, detected `.zip` artifacts stream through the daemon's inspection gate before landing in Downloads.")
                }
                .disabled(model.state.live == nil)
            }
            Section("Data promise") {
                Text("ContextBraid is local-first with zero telemetry (INV-08): no network request leaves this machine except to the forges and drop endpoints you configure.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
                if let userPath = model.state.userPath {
                    Text("User config: \(userPath)")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                        .textSelection(.enabled)
                }
            }
        }
        .formStyle(.grouped)
    }

    // MARK: Advanced — validation problems and the raw layered view

    private var advancedPane: some View {
        Form {
            if !model.state.problems.isEmpty {
                Section("Validation problems") {
                    ForEach(model.state.problems, id: \.self) { problem in
                        Label(problem, systemImage: "exclamationmark.triangle")
                            .font(.caption)
                            .foregroundStyle(BraidDesign.coral)
                    }
                }
            }
            Section("Layered sections") {
                ForEach(model.state.sections) { row in
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text(row.section)
                                .font(.system(.body, design: .monospaced))
                            Spacer()
                            Text(row.layer)
                                .font(.caption2)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(BraidDesign.surface)
                                .clipShape(Capsule())
                                .foregroundStyle(BraidDesign.secondaryText)
                                .accessibilityLabel("Source layer \(row.layer)")
                        }
                        Text(Self.rawJSON(row.value))
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(BraidDesign.secondaryText)
                            .lineLimit(3)
                            .textSelection(.enabled)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("Section \(row.section), layer \(row.layer)")
                }
            }
            Section {
                Button("Refresh from daemon") {
                    Task { await model.refresh() }
                }
                .accessibilityLabel("Refresh the settings from the daemon")
            }
        }
        .formStyle(.grouped)
    }

    /// The raw section value as one-line JSON (the Advanced pane's honest
    /// rendering of sections no typed pane owns yet).
    private static func rawJSON(_ value: JSONValue) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let bytes = try? encoder.encode(value) else { return "—" }
        return String(data: bytes, encoding: .utf8) ?? "—"
    }

    private func icon(_ pane: SettingsPane) -> String {
        switch pane {
        case .general: "gearshape"
        case .repositories: "externaldrive"
        case .privacy: "hand.raised"
        case .advanced: "wrench.and.screwdriver"
        }
    }

    /// Reads the system's honest registration state through the M91
    /// service; failures surface instead of guessing (INV-15).
    private func refreshLoginItemState() async {
        let service = LoginItemService()
        do {
            let state = try service.state()
            loginItemState = state
            loginItemNote = service.guidance(for: state)
        } catch {
            loginItemNote = "The login item state could not be read: \(error)"
        }
    }

    /// M91 T1: enable/disable the daemon login item through the
    /// `SMAppService` registrar, then re-read the honest state.
    private func setLoginItem(_ enabled: Bool) async {
        loginItemBusy = true
        defer { loginItemBusy = false }
        let service = LoginItemService()
        do {
            if enabled {
                try service.enable()
            } else {
                try service.disable()
            }
        } catch {
            loginItemNote = "The login item change failed: \(error)"
            return
        }
        await refreshLoginItemState()
    }
}

/// The honest empty state (the palette's shape, settings-owned copy).
struct SettingsEmptyState: View {
    let headline: String
    let guidance: String
    let detail: String

    var body: some View {
        VStack(spacing: BraidDesign.spacing) {
            Text("⌁")
                .font(.system(size: 40))
                .foregroundStyle(BraidDesign.secondaryText)
            Text(headline)
                .font(.headline)
            Text(guidance)
                .font(.body)
                .foregroundStyle(BraidDesign.secondaryText)
            Text(detail)
                .font(.caption)
                .foregroundStyle(BraidDesign.secondaryText)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(BraidDesign.spacing * 2)
        .accessibilityElement(children: .combine)
    }
}
