// `SettingsView.swift` — the settings window (M96, `docs/milestones/M96.md`).
//
// Slice 1 landed the pane sidebar and the General/Repositories/Privacy/
// Advanced panes over the daemon's `config.describe` layered answer plus
// the M66 `repo.list` discovery preview. Slice 2 adds the Agents & Sites,
// Browsers, Editors & Terminals and Notifications panes over their owning
// seams (`platforms.catalogue` — the M35 registry with the installed probe;
// `notifications.policies` — the M110 policy preview with the M91 pause
// gate), the favorite-editor and terminal pickers writing through
// `config.set`, and the Repositories pane's per-root depth/ignore editing
// through the new `config.root_options.set` write seam. Slice 3 completes
// the window: search within settings (the pure `SettingsSearchDerivation`),
// the `braid://settings/<pane>` deep link riding the app's declared scheme,
// and import/export/restore-defaults through the one coherent
// `config.export`/`config.import`/`config.reset` write seam. Every value
// renders what the daemon answered — the window never guesses state it did
// not receive (INV-15).

import AppKit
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
    /// M98: the Shortcuts pane's pipeline (describe + the A2-gated
    /// writes) — its own client session, started on open like the
    /// settings read.
    @ObservedObject var shortcuts: HotKeyViewModel
    /// M100 T3: the Spotlight donation engine's pipeline — the Privacy
    /// pane's toggle hands the write to its `refresh()` so the index
    /// resyncs against the daemon's answer (off wipes exactly once, A2).
    @ObservedObject var spotlight: SpotlightViewModel
    /// M163 (`docs/milestones/M163.md`): the Privacy pane's "What's
    /// stored" pipeline — the viewer rows and the confirmed delete-all
    /// (its own client session, started on open like the storage read).
    @ObservedObject var whatsStored: WhatsStoredViewModel
    /// M163: the delete-all dialog's gate (INV-12: the irreversible
    /// action renders a confirmation before the flag rides).
    @State private var confirmWipe: Bool = false
    /// M97: the Privacy pane's entry point opens the permissions center
    /// window.
    @Environment(\.openWindow) private var openWindow
    @State private var loginItemState: LoginItemState?
    @State private var loginItemNote: String?
    @State private var loginItemBusy = false
    /// M96 slice 3 (T3): the search query — hits ride the pure
    /// `SettingsSearchDerivation` over the answers the window holds.
    @State private var searchQuery = ""
    /// M96 slice 3 (T4): the local file-transfer note (panel failures and
    /// disk writes surface here; daemon errors ride `model.lastError`).
    @State private var transferNote: String?
    @State private var showingResetConfirmation = false
    /// M127 T1: the ⌘/ overlay's presentation state.
    @State private var cheatSheetPresented = false

    var body: some View {
        NavigationSplitView {
            List(selection: $model.pane) {
                // M96 slice 3 (T3): while a query is active the sidebar
                // lists the search hits (pane, title, detail); selecting
                // one switches to the pane that owns the row. An empty
                // query shows the pane list — the honest "everything" view.
                if searchHits.isEmpty {
                    ForEach(SettingsPane.allCases) { pane in
                        Label(pane.title, systemImage: icon(pane))
                            .tag(pane)
                    }
                } else {
                    ForEach(searchHits) { hit in
                        Button {
                            model.pane = hit.pane
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(hit.title)
                                    .font(.body)
                                Text("\(hit.pane.title) · \(hit.detail)")
                                    .font(.caption2)
                                    .foregroundStyle(BraidDesign.secondaryText)
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(
                            "Search result \(hit.title) in \(hit.pane.title): \(hit.detail)"
                        )
                    }
                }
            }
            .listStyle(.sidebar)
            .searchable(
                text: $searchQuery,
                placement: .sidebar,
                prompt: "Search settings"
            )
            .navigationTitle("ContextBraid Settings")
        } detail: {
            paneDetail
        }
        .frame(minWidth: 640, minHeight: 420)
        .background(BraidDesign.background)
        // M127: ⌘/ opens the shared cheat sheet (the settings context —
        // the permissions pane's ⌘R included).
        .background {
            Button("Show keyboard shortcuts") { cheatSheetPresented = true }
                .keyboardShortcut("/", modifiers: .command)
                .opacity(0)
                .frame(width: 0, height: 0)
                .accessibilityHidden(true)
        }
        .sheet(isPresented: $cheatSheetPresented) {
            ShortcutCheatSheetView(context: .settings) { cheatSheetPresented = false }
        }
        .task { await refreshLoginItemState() }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid settings")
    }

    /// The sidebar's search hits, re-derived per keystroke from the
    /// answers the model holds (no daemon round trip — INV-15).
    private var searchHits: [SettingsSearchHit] {
        model.searchHits(query: searchQuery)
    }

    /// The selected pane's content, over the daemon's describe.
    @ViewBuilder
    private var paneDetail: some View {
        if model.pane == .feedback {
            // M126 A2 (`docs/milestones/M126.md`): the feedback flow is
            // daemon-independent (the doctor is the CLI's machine
            // inspection) — it renders in every connection state instead
            // of hiding behind the live gate.
            feedbackPane
        } else {
            switch model.connection {
            case .connecting:
                // M125 A2/INV-15: the connecting window is its own honest
                // state — never the "not connected" copy, never a blank pane.
                SettingsConnectingState()
            case .idle, .failed:
                SettingsEmptyState(
                    headline: "Not connected",
                    guidance: "The settings window could not reach the daemon.",
                    detail: model.lastError ?? "Start the daemon (`braid daemon start`) and reopen the window.",
                    primaryTitle: "Reconnect",
                    primaryAction: {
                        Task {
                            await model.start(
                                clientVersion: ContextBraidApp.clientVersion,
                                socketPath: BraidClient.defaultSocketPath()
                            )
                        }
                    }
                )
            case .degraded, .live:
                switch model.pane {
                case .general: generalPane
                case .storage: storagePane
                case .repositories: repositoriesPane
                case .agentsSites: agentsSitesPane
                case .browsers: browsersPane
                case .editorsTerminals: editorsTerminalsPane
                case .notifications: notificationsPane
                case .shortcuts: ShortcutsPane(model: shortcuts)
                case .privacy: privacyPane
                case .advanced: advancedPane
                case .feedback: feedbackPane
                }
            }
        }
    }

    /// M126: the feedback pane's pipeline — daemon-independent, so the
    /// daemon version rides honestly unanswered (`braid --version` prints
    /// the exact pair; no settings model retains the handshake
    /// capabilities, INV-15).
    private var feedbackPane: some View {
        FeedbackPane(daemonVersion: nil)
    }

    /// M156: the storage pane placeholder until its view model is wired.
    private var storagePane: some View {
        Form {
            Section("Storage") {
                Text("Storage usage appears once the daemon connection is live.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
        }
        .formStyle(.grouped)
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

            // M119 A2 (`docs/milestones/M119.md`: "Every step is skippable
            // and re-enterable from Settings"): the setup flow re-opens
            // here; the flow's own progress persists, so this is a
            // re-entry, never a reset.
            Section("Setup") {
                Button("Run setup again…") {
                    openWindow(id: ContextBraidApp.onboardingWindowID)
                }
                .accessibilityLabel("Re-open the onboarding flow")
                Text("Re-walk the first-run steps — repositories, browsers, permissions and the notification test.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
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
            Section("Per-root discovery options") {
                if let roots = model.state.sectionRow("repos")?.repoRoots, !roots.isEmpty {
                    ForEach(roots, id: \.self) { root in
                        RootOptionEditor(
                            root: root,
                            option: model.state.sectionRow("repos")?.rootOptions?
                                .first { $0.path == root },
                            error: model.lastError
                        ) { depth, ignore in
                            Task { await model.setRootOptions(root: root, depth: depth, ignore: ignore) }
                        }
                    }
                } else {
                    Text("No roots answered; the daemon discovers its default root.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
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

    // MARK: Agents & Sites — the M35 registry catalogue, the honest consent note

    private var agentsSitesPane: some View {
        Form {
            if let agents = model.state.catalogue?.agents, !agents.isEmpty {
                Section("Agent platforms (registry)") {
                    ForEach(agents, id: \.id) { agent in
                        HStack {
                            Text(agent.label)
                            Spacer()
                            if agent.raycast_only {
                                Text("raycast-only")
                                    .font(.caption2)
                                    .foregroundStyle(BraidDesign.secondaryText)
                            } else if let adapter = agent.adapter {
                                Text("adapter: \(adapter)")
                                    .font(.caption2)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(BraidDesign.surface)
                                    .clipShape(Capsule())
                                    .foregroundStyle(BraidDesign.secondaryText)
                            }
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel(
                            "Agent platform \(agent.label)\(agent.raycast_only ? ", tracked by the Raycast client only" : "")"
                        )
                    }
                }
            } else {
                Section("Agent platforms (registry)") {
                    Text("The catalogue rides `platforms.catalogue`; none answered yet.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
            Section("Per-site consent") {
                Text("Consent and enablement live in the browser extension (per-site, per browser): a disabled platform's tabs never reach the daemon, so the daemon serves no consent state here and this pane does not guess it (INV-15).")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
        }
        .formStyle(.grouped)
    }

    // MARK: Browsers — the registry identities plus the installed probe

    private var browsersPane: some View {
        Form {
            if let browsers = model.state.catalogue?.browsers, !browsers.isEmpty {
                Section("Browsers (registry)") {
                    ForEach(browsers, id: \.id) { browser in
                        HStack {
                            Text(browser.label)
                            Spacer()
                            Text(browser.installed ? "installed" : "not found")
                                .font(.caption2)
                                .foregroundStyle(
                                    browser.installed ? BraidDesign.cyan : BraidDesign.secondaryText
                                )
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel(
                            "Browser \(browser.label), \(browser.installed ? "installed" : "not found")"
                        )
                    }
                }
            } else {
                Section("Browsers (registry)") {
                    Text("The catalogue rides `platforms.catalogue`; none answered yet.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
        }
        .formStyle(.grouped)
    }

    // MARK: Editors & Terminals — the favorite editor, the terminal picker, the catalogues

    private var editorsTerminalsPane: some View {
        Form {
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
            Section("Default terminal") {
                if let terminals = model.state.catalogue?.terminals, !terminals.isEmpty {
                    Picker("Terminal", selection: Binding(
                        get: { model.state.sectionRow("terminals")?.value.objectValue?["default"]?.stringValue ?? "" },
                        set: { id in
                            Task { await model.setTerminal(id) }
                        }
                    )) {
                        ForEach(terminals, id: \.id) { terminal in
                            Text(
                                terminal.label
                                    + (terminal.installed ? "" : " (not installed)")
                            )
                            .tag(terminal.id)
                        }
                    }
                    ForEach(terminals, id: \.id) { terminal in
                        HStack {
                            Text(terminal.label)
                            Spacer()
                            Text(kindLabel(terminal))
                                .font(.caption2)
                                .foregroundStyle(BraidDesign.secondaryText)
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel(
                            "Terminal \(terminal.label), \(kindLabel(terminal))"
                        )
                    }
                } else {
                    Text("The terminal catalogue rides `platforms.catalogue`; none answered yet.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
        }
        .formStyle(.grouped)
    }

    /// The terminal row's kind/focus-driver label (the M57 catalogue).
    private func kindLabel(_ terminal: TerminalCatalogEntry) -> String {
        let driver = terminal.focus_driver ?? "none"
        return "\(terminal.kind) · focus: \(driver)"
    }

    // MARK: Notifications — the M110 policy preview and the two gates

    private var notificationsPane: some View {
        Form {
            Section("Delivery gates") {
                Toggle(isOn: Binding(
                    get: { menuBar.state.paused },
                    set: { _ in
                        Task { await menuBar.togglePause() }
                    }
                )) {
                    Text("Pause ContextBraid")
                    Text("Suppresses every notification until you resume.")
                }
                .disabled(menuBar.connection != .live)
                Toggle(isOn: Binding(
                    get: { model.state.live?.notify_when_focused ?? false },
                    set: { enabled in
                        Task { await model.setNotifyWhenFocused(enabled) }
                    }
                )) {
                    Text("Notify for the focused tab")
                    Text("Off by default: the visible tab never delivers (the pre-M110 rule).")
                }
                .disabled(model.state.live == nil)
            }
            Section("Effective policies (M110 preview)") {
                if let preview = model.state.policies {
                    if preview.paused {
                        Text("Paused — the daemon evaluates no policies until you resume (INV-15).")
                            .font(.caption)
                            .foregroundStyle(BraidDesign.secondaryText)
                    } else if preview.policies.isEmpty {
                        Text("The daemon answered an empty policy set.")
                            .font(.caption)
                            .foregroundStyle(BraidDesign.secondaryText)
                    } else {
                        ForEach(preview.policies, id: \.id) { policy in
                            VStack(alignment: .leading, spacing: 2) {
                                HStack {
                                    Text(policy.id)
                                        .font(.system(.body, design: .monospaced))
                                    Spacer()
                                    Text(policy.enabled ? "enabled" : "disabled")
                                        .font(.caption2)
                                        .foregroundStyle(
                                            policy.enabled ? BraidDesign.cyan : BraidDesign.coral
                                        )
                                }
                                Text(policy.scope)
                                    .font(.caption2)
                                    .foregroundStyle(BraidDesign.secondaryText)
                                Text(Self.policyRow(policy))
                                    .font(.caption2)
                                    .foregroundStyle(BraidDesign.secondaryText)
                            }
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel(
                                "Policy \(policy.id), scope \(policy.scope), \(policy.enabled ? "enabled" : "disabled")"
                            )
                        }
                    }
                } else {
                    Text("The preview rides `notifications.policies`; it has not answered yet.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
        }
        .formStyle(.grouped)
    }

    /// The policy row's one-line summary (actions + condition flags).
    private static func policyRow(_ policy: PolicyPreviewEntry) -> String {
        var parts: [String] = []
        parts.append(
            policy.actions.isEmpty ? "no actions" : policy.actions.joined(separator: ", ")
        )
        parts.append(
            (policy.kinds?.isEmpty ?? true)
                ? "every kind"
                : "kinds: \((policy.kinds ?? []).joined(separator: ", "))"
        )
        if policy.focused_hold { parts.append("holds on visible tab") }
        if policy.digest { parts.append("digest") }
        if policy.rate_limited { parts.append("rate-limited") }
        if policy.escalates { parts.append("escalates") }
        return parts.joined(separator: " · ")
    }

    // MARK: Privacy — the auto-download gate and the data promise

    private var privacyPane: some View {
        Form {
            Section("Spotlight") {
                Toggle(isOn: Binding(
                    get: { model.state.live?.spotlight_indexing ?? false },
                    set: { enabled in
                        Task {
                            await model.setSpotlightIndexing(enabled)
                            // The engine resyncs against the daemon's
                            // answer (INV-15): off wipes every donated
                            // item exactly once (M100 A2).
                            await spotlight.refresh()
                        }
                    }
                )) {
                    Text("Index repositories and artifacts in Spotlight")
                    Text("Off by default. When enabled, repository, session and artifact names (titles and metadata only — never conversation content) appear in system Spotlight; disabling removes every donated item.")
                }
                .disabled(model.state.live == nil)
                if let error = spotlight.lastError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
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
            Section("What's stored") {
                // M163 T3: the delete-all the data inventory's viewer
                // drives — the rows are the daemon's storage.usage
                // categories, the destructive action is confirmed first
                // (INV-12) and the receipt is the honest answer.
                switch whatsStored.state {
                case .empty:
                    Text("Storage usage appears once the daemon connection is live.")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                case .loaded(let rows), .wiped(_, let rows):
                    ForEach(rows, id: \.category) { row in
                        HStack {
                            Text(row.category)
                            Spacer()
                            Text("\(row.items) item(s) · \(ByteCountFormatter.string(fromByteCount: Int64(row.bytes), countStyle: .file))")
                                .font(.caption)
                                .foregroundStyle(BraidDesign.secondaryText)
                                .textSelection(.enabled)
                        }
                    }
                    if case .wiped(let receipt, _) = whatsStored.state {
                        Text("Deleted \(receipt.categories.count) category/categories, reclaimed \(ByteCountFormatter.string(fromByteCount: Int64(receipt.reclaimedBytes), countStyle: .file)). Settings, mutes and pairings are kept.")
                            .font(.caption)
                            .foregroundStyle(BraidDesign.secondaryText)
                    }
                    Button(role: .destructive) {
                        confirmWipe = true
                    } label: {
                        Text("Delete all stored data…")
                    }
                    .disabled(rows.isEmpty || whatsStored.wipeInFlight)
                    .confirmationDialog(
                        "Delete all stored data?",
                        isPresented: $confirmWipe,
                        titleVisibility: .visible
                    ) {
                        Button("Delete everything (irreversible)", role: .destructive) {
                            Task { await whatsStored.deleteAll() }
                        }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("Removes sessions, events, notifications, corrections, artifacts, notes, bookmarks, hand-offs, provenance and the log/chart files. Your settings, mutes and paired devices are kept.")
                    }
                }
                if let error = whatsStored.lastError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            }
            // M97 (`docs/milestones/M97.md`): the permissions center is the
            // one place that explains, requests and verifies every system
            // permission and what degrades without it.
            Section("System permissions") {
                Button("Open Permissions Center…") {
                    openWindow(id: ContextBraidApp.permissionsWindowID)
                }
                .accessibilityLabel("Open the permissions center window")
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
            Section("Import, export & defaults (M96 T4)") {
                Button("Export settings…") { exportSettings() }
                    .accessibilityLabel("Export the effective settings document to a file")
                Button("Import settings…") { importSettings() }
                    .accessibilityLabel("Import a settings document from a file")
                Button("Restore defaults…") {
                    showingResetConfirmation = true
                }
                .accessibilityLabel("Restore every settings section to its defaults")
                .confirmationDialog(
                    "Restore every settings section to its defaults?",
                    isPresented: $showingResetConfirmation,
                    titleVisibility: .visible
                ) {
                    Button("Restore defaults", role: .destructive) {
                        Task {
                            await model.restoreDefaults(sections: [])
                            transferNote = nil
                        }
                    }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(
                        "The transport section stays; the change lands live without a restart and the panes re-read the daemon's answer."
                    )
                }
                if let note = transferNote {
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
                if let error = model.lastError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(BraidDesign.coral)
                        .accessibilityLabel("The change was rejected: \(error)")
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
        case .storage: "internaldrive"
        case .repositories: "externaldrive"
        case .agentsSites: "sparkles"
        case .browsers: "globe"
        case .editorsTerminals: "hammer"
        case .notifications: "bell"
        case .shortcuts: "command"
        case .privacy: "hand.raised"
        case .advanced: "wrench.and.screwdriver"
        case .feedback: "envelope"
        }
    }

    // MARK: Import, export & defaults (M96 slice 3, T4) — the local file
    // edges ride NSOpenPanel/NSSavePanel; the document seam itself is the
    // daemon's config.export / config.import / config.reset.

    /// Exports the effective document through the real `config.export`
    /// seam, then writes it to the file the user picked (the app is
    /// unsandboxed — no entitlement extension, INV-09).
    private func exportSettings() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "contextbraid-settings.toml"
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            guard let document = await model.exportConfiguration() else {
                transferNote = "The export failed; the daemon's error is shown above."
                return
            }
            do {
                try document.write(to: url, atomically: true, encoding: .utf8)
                transferNote = "Exported to \(url.lastPathComponent)."
            } catch {
                transferNote = "The export file could not be written: \(error)"
            }
        }
    }

    /// Imports the document the user picked through the real `config.import`
    /// seam; a rejected document is the daemon's coded error (the file
    /// never moves) and the read-back keeps the panes honest (INV-15).
    private func importSettings() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            do {
                let document = try String(contentsOf: url, encoding: .utf8)
                let imported = await model.importConfiguration(document)
                transferNote =
                    imported
                    ? "Imported \(url.lastPathComponent); the panes re-read the daemon."
                    : nil
            } catch {
                transferNote = "The import file could not be read: \(error)"
            }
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

/// M125 A2/INV-15: the connecting window — the honest "the answer is
/// coming" state, distinct from the failure copy.
struct SettingsConnectingState: View {
    var body: some View {
        VStack(spacing: BraidDesign.spacing) {
            ProgressView()
                .controlSize(.regular)
            Text("Connecting to the daemon…")
                .font(.headline)
            Text("Reading the configuration describe — the panes enable once it lands.")
                .font(.body)
                .foregroundStyle(BraidDesign.secondaryText)
        }
        .padding()
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Connecting to the daemon — the panes enable once the describe lands")
    }
}

/// The honest empty state (the palette's shape, settings-owned copy) with
/// its M125 primary remedy.
struct SettingsEmptyState: View {
    let headline: String
    let guidance: String
    let detail: String
    var primaryTitle: String? = nil
    var primaryAction: (() -> Void)? = nil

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

/// One root's depth/ignore editor (M96 T2 slice 2, the per-root write
/// seam): staged text fields commit through `config.root_options.set` on
/// Save, and the pane re-reads the daemon's describe instead of trusting
/// the staged values (INV-15). The empty depth field lifts the bound (the
/// M66 default); a rejected write surfaces the daemon's coded error.
struct RootOptionEditor: View {
    let root: String
    let option: SettingsRootOption?
    let error: String?
    let onSave: (UInt32?, [String]) -> Void

    @State private var depthText: String = ""
    @State private var ignoreText: String = ""
    @State private var staged = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(root)
                .font(.system(.caption, design: .monospaced))
                .textSelection(.enabled)
            HStack {
                TextField(
                    "Depth (empty = unbounded)",
                    text: depthBinding
                )
                .frame(maxWidth: 220)
                TextField("Ignore globs (comma-separated)", text: $ignoreText)
                Button("Save") { commit() }
                    .disabled(!staged || !commitIsValid)
                    .accessibilityLabel("Save discovery options for \(root)")
            }
            Text(currentLabel)
                .font(.caption2)
                .foregroundStyle(BraidDesign.secondaryText)
            if let error {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("The change was rejected: \(error)")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Discovery options for \(root)")
    }

    /// The depth field: editing stages the row; the placeholder carries the
    /// daemon's current answer (never a fabricated value, INV-15).
    private var depthBinding: Binding<String> {
        Binding(
            get: { depthText },
            set: { depthText = $0; staged = true }
        )
    }

    private var currentLabel: String {
        let depth = option?.depthLabel ?? "unbounded"
        let globs = option.map { option in
            option.ignore.isEmpty ? "none" : option.ignore.joined(separator: ", ")
        } ?? "none"
        return "current: depth \(depth) · ignore \(globs)"
    }

    /// The staged depth must parse to a real bound; the empty field is the
    /// honest bound lift, anything non-numeric blocks the commit instead of
    /// silently changing the meaning (INV-15).
    private var commitIsValid: Bool {
        let trimmed = depthText.trimmingCharacters(in: .whitespaces)
        if trimmed.isEmpty { return true }
        return UInt32(trimmed) != nil
    }

    /// Commits the staged values through the write seam: ignore globs split
    /// on commas and drop surrounding whitespace; the staged depth is the
    /// bound (`nil` lifts it).
    private func commit() {
        guard commitIsValid else { return }
        let depth = UInt32(depthText.trimmingCharacters(in: .whitespaces))
        let ignore = ignoreText
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        onSave(depth, ignore)
        staged = false
    }
}
