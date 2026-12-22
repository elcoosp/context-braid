// `ContextBraidApp.swift` — the native app's SwiftUI lifecycle entry
// (M90 T1, `docs/milestones/M90.md`: "Scaffold `apps/ContextBraid`
// (SwiftUI lifecycle, LSUIElement agent app)").
//
// ADR 0020 (docs/adr/0020-native-app-architecture.md): the app is a pure
// protocol v2 client of the daemon — it renders daemon state and sends
// actions; it never owns session truth, git logic or policy, and holds no
// TCC grant of its own (INV-09).
//
// M92 (`docs/milestones/M92.md`) adds the menu bar: the app's own
// `MenuBarExtra` driven by its own client session (many front-ends, one
// brain — the menu bar is a client like the cockpit, the CLI and
// Raycast), plus the `Settings…` scene the menu entry opens.
//
// M93 (`docs/milestones/M93.md`) replaces the scaffold's debug view with
// the real cockpit window: the keyboard-first outline over the folded
// dashboard subscription, started at launch so opening shows the
// already-cached data (A1). The M90 debug dashboard stays reachable as
// its own window (the cockpit's "Debug Dashboard" button).
//
// M94 (`docs/milestones/M94.md`) adds the command palette: the built-in
// fuzzy switcher across repos, sessions, artifacts and actions for users
// without Raycast (and a faster path for those with it), started at
// launch like the cockpit so it opens onto already-ranked recents.
//
// M95 (`docs/milestones/M95.md`) adds the session detail window: the
// timeline/cards/artifact view over one M72 session, driven by its own
// client session and opened by the T3 deep link
// `braid://session/<id>` (the session route; M99 owns the full scheme).
//
// M96 (`docs/milestones/M96.md`) replaces the M92 settings placeholder
// with the real settings window: the pane sidebar over the daemon's
// `config.describe` layered answer (its own client session, started on
// open) plus the pause gate and the login item the M91/M92 seams own.

import BraidClient
import BraidUI
import Combine
import SwiftUI

@main
struct ContextBraidApp: App {
    @StateObject private var cockpit: CockpitViewModel
    @StateObject private var palette: PaletteViewModel
    @StateObject private var model: DashboardViewModel
    @StateObject private var menuBar: MenuBarViewModel
    @StateObject private var sessionDetail: SessionDetailViewModel
    @StateObject private var settings: SettingsViewModel
    @StateObject private var permissions: PermissionsViewModel
    // M98: the global-hotkey pipeline — its own client session started
    // with the menu bar's (hotkeys are a launch-time surface: the
    // bindings ride the daemon's `shortcuts.describe` answer and apply to
    // the Carbon registration the service owns; every pane save
    // re-applies through the state subscription below).
    @StateObject private var hotKeys: HotKeyViewModel
    @State private var hotKeyService: HotKeyService?
    @State private var hotKeyBindingsSubscription: AnyCancellable?
    private let actionClient: BraidClient
    @Environment(\.openWindow) private var openWindow

    init() {
        // The real client: the daemon's run-dir socket (M0 H-003), the
        // `app` role (M9 role-scoped capabilities), the workspace version.
        // The cockpit runs its own session like the menu bar (many
        // front-ends, one brain), and subscribes at launch so the window
        // opens onto already-folded data (M93 A1's cached open; `start`
        // is idempotent, so a re-open is harmless).
        let cockpit = CockpitViewModel(client: BraidClient(transport: PosixSocketTransport()))
        _cockpit = StateObject(wrappedValue: cockpit)
        Task { @MainActor in
            await cockpit.start(
                clientVersion: Self.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
        // M94: the palette runs its own session too and starts at launch
        // so opening shows the already-ranked recents (the cockpit's
        // cached-open rule).
        let palette = PaletteViewModel(client: BraidClient(transport: PosixSocketTransport()))
        _palette = StateObject(wrappedValue: palette)
        Task { @MainActor in
            await palette.start(
                clientVersion: Self.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
        // M95: the session detail runs its own session and starts at
        // launch so the deep link opens onto already-folded data (the
        // cached-open rule); the window's `.task` may call again
        // harmlessly.
        let sessionDetail = SessionDetailViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        )
        _sessionDetail = StateObject(wrappedValue: sessionDetail)
        // The M90 debug dashboard keeps its own client; its window starts
        // on open (it is a diagnostic surface, not the daily driver).
        let client = BraidClient(transport: PosixSocketTransport())
        _model = StateObject(wrappedValue: DashboardViewModel(client: client))
        // The menu bar runs its own session so the icon stays live even
        // when the cockpit window is closed (M92 T3).
        _menuBar = StateObject(wrappedValue: MenuBarViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M96: the settings window runs its own session too and starts on
        // open (a settings read is not worth a launch-time session; the
        // `.task` reconnects harmlessly on every open).
        _settings = StateObject(wrappedValue: SettingsViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M97: the permissions center runs its own session and starts on
        // open (like the settings window — a probe read is not worth a
        // launch-time session, and T3 forbids anything prompt-adjacent at
        // launch anyway).
        _permissions = StateObject(wrappedValue: PermissionsViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M98: the shortcuts pane's pipeline (started with the menu bar —
        // the launch-time registration source) plus the app's own client
        // for the two daemon-side actions the hotkeys trigger (the
        // cycle-project / jump-alert v1 lines, the exact messages the
        // Raycast verbs send).
        _hotKeys = StateObject(wrappedValue: HotKeyViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        actionClient = BraidClient(transport: PosixSocketTransport())
    }

    var body: some Scene {
        // M93 T1–T4: the cockpit window the menu bar's "Open Cockpit"
        // activates — search, filters, the grouped outline and the
        // keyboard map ride the live subscription.
        WindowGroup("ContextBraid", id: Self.cockpitWindowID) {
            CockpitView(model: cockpit)
                // M95 T3: the session deep link (`braid://session/<id>`)
                // opens the detail window on the parsed session — the
                // session route only; M99 owns the rest of the scheme.
                .onOpenURL { url in
                    guard case let .session(id) = SessionDeepLink.parse(url.absoluteString) else {
                        return
                    }
                    sessionDetail.sessionId = id
                    openWindow(id: Self.sessionDetailWindowID)
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M94 T1–T4: the command palette window the menu bar's "Open
        // Palette" activates — the fuzzy switcher with the frecency
        // recents and the quick toggle.
        WindowGroup("Command Palette", id: Self.paletteWindowID) {
            PaletteView(model: palette)
        }
        .windowStyle(.hiddenTitleBar)

        // M95 T1–T3: the session detail window the deep link opens —
        // timeline, cards, artifacts and the T2 actions.
        WindowGroup("Session Detail", id: Self.sessionDetailWindowID) {
            SessionDetailView(model: sessionDetail)
                .task {
                    await sessionDetail.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M90 A1: the debug dashboard window (the scaffold's honest
        // connection proof), now opened from the cockpit's detail pane.
        WindowGroup("Debug Dashboard", id: Self.debugWindowID) {
            RootView(model: model)
                .task {
                    await model.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M97: the permissions center — one place that explains, requests
        // and verifies every system permission and what degrades without
        // it. Its own client session, started on open; the A1 on-return
        // re-check rides the view's activation hook.
        WindowGroup("Permissions", id: Self.permissionsWindowID) {
            PermissionsView(model: permissions)
        }
        .windowStyle(.hiddenTitleBar)

        // M92 T1/T2: the live menu bar item — icon states, badge and the
        // quick-action popover, fed by the folded dashboard subscription.
        MenuBarExtra {
            MenuBarView(model: menuBar)
                .task {
                    await menuBar.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                    // M98: the menu bar is the launch-time surface, so
                    // the hotkey registration rides its startup task —
                    // the describe answer applies to the Carbon service
                    // and the state subscription re-applies after every
                    // Shortcuts-pane save (the read-back lands here).
                    await installHotKeys()
                }
        } label: {
            Image(systemName: menuBar.state.iconState.symbolName)
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(menuBar.state.iconState.tint)
                .accessibilityLabel(menuBar.state.accessibilityLabel)
        }
        .menuBarExtraStyle(.window)
        .badge(menuBar.state.badgeCount)

        // M92 T2 opened this scene; M96 owns the full settings window —
        // the pane sidebar over the daemon's `config.describe` answer plus
        // the pause gate (the menu bar model's seam) and the login item.
        Settings {
            SettingsView(model: settings, menuBar: menuBar, shortcuts: hotKeys)
                .task {
                    await settings.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
                // M96 slice 3 (T3: "deep link to panes"): the settings
                // route (`braid://settings/<pane>`) opens the window on
                // the parsed pane — the settings route only; M99 owns the
                // rest of the scheme. Unknown hosts and panes are ignored
                // (never a guessed route, INV-15).
                .onOpenURL { url in
                    guard case let .settings(pane) = SettingsDeepLink.parse(url.absoluteString)
                    else {
                        return
                    }
                    settings.pane = pane
                }
        }
    }

    /// The cockpit window id the menu bar's "Open Cockpit" activates.
    static let cockpitWindowID = "cockpit"

    /// The M94 command palette's window id (opened from the menu bar).
    static let paletteWindowID = "palette"

    /// The M90 debug dashboard's window id (opened from the cockpit).
    static let debugWindowID = "debug"

    /// The M95 session detail's window id (opened by the deep link).
    static let sessionDetailWindowID = "session-detail"

    /// The M97 permissions center's window id (opened from the settings
    /// Privacy pane).
    static let permissionsWindowID = "permissions"

    /// The app's declared component version (M23 T1 handshake identity).
    static let clientVersion = "0.5.0-beta.1"

    // MARK: - Global hotkeys (M98 T1, `docs/milestones/M98.md`)

    /// Creates the Carbon service once, starts the describe pipeline and
    /// subscribes to the state: every describe answer (the startup read
    /// and the read-backs the pane's saves trigger) re-applies the live
    /// binding set — unregister-then-register, no restart.
    private func installHotKeys() async {
        if hotKeyService == nil {
            let service = HotKeyService(actionClient: actionClient)
            service.openWindowHandler = { [openWindow] id in
                openWindow(id: id)
            }
            service.menuBar = menuBar
            hotKeyService = service
        }
        await hotKeys.start(
            clientVersion: Self.clientVersion,
            socketPath: BraidClient.defaultSocketPath()
        )
        hotKeyBindingsSubscription = hotKeys.$state.sink { [weak hotKeyService] state in
            hotKeyService?.apply(Self.bindings(from: state))
        }
        // The menu bar model the gate actions toggle through (the same
        // honest pause/mute toggles the `MenuBarExtra` renders).
        hotKeyService?.menuBar = menuBar
    }

    /// The live binding set from one describe answer: only actions the
    /// catalogue carries, only bindings the grammar parses — an unparsable
    /// entry is the daemon's problem line (the pane shows it), never a
    /// guessed registration (INV-15).
    private static func bindings(from state: HotKeyState) -> [HotKeyBinding] {
        state.rows.compactMap { row in
            guard let text = row.binding,
                  let accelerator = Accelerator.parse(text),
                  let action = HotKeyActionId.parse(row.id)
            else { return nil }
            return HotKeyBinding(action: action, accelerator: accelerator)
        }
    }

    /// What a fired hotkey does (T1's six actions, the app-side dispatch):
    /// the window actions open the M93/M94 windows through the handler the
    /// install step set; the daemon actions ride the app's own client (the
    /// exact v1 lines the Raycast verbs send); the gate actions ride the
    /// menu bar model's honest toggles.
    static func perform(
        _ action: HotKeyActionId,
        service: HotKeyService?,
        menuBar: MenuBarViewModel?
    ) {
        switch action {
        case .openCockpit:
            service?.openWindowHandler?("cockpit")
        case .openPalette:
            service?.openWindowHandler?("palette")
        case .cycleProject:
            Task {
                try? await service?.actionClient.cycleProject(
                    socketPath: BraidClient.defaultSocketPath())
            }
        case .jumpAlert:
            Task {
                try? await service?.actionClient.jumpToNextAlert(
                    socketPath: BraidClient.defaultSocketPath())
            }
        case .toggleMute:
            guard let first = menuBar?.state.workspaces.first else { return }
            Task {
                await menuBar?.setMuted(first.repo, muted: !first.muted)
            }
        case .pause:
            Task {
                await menuBar?.togglePause()
            }
        }
    }
}
