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

import BraidClient
import BraidUI
import SwiftUI

@main
struct ContextBraidApp: App {
    @StateObject private var model: DashboardViewModel
    @StateObject private var menuBar: MenuBarViewModel

    init() {
        // The real client: the daemon's run-dir socket (M0 H-003), the
        // `app` role (M9 role-scoped capabilities), the workspace version.
        let client = BraidClient(transport: PosixSocketTransport())
        _model = StateObject(wrappedValue: DashboardViewModel(client: client))
        // The menu bar runs its own session so the icon stays live even
        // when the cockpit window is closed (M92 T3).
        _menuBar = StateObject(wrappedValue: MenuBarViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
    }

    var body: some Scene {
        WindowGroup("ContextBraid", id: Self.cockpitWindowID) {
            RootView(model: model)
                .task {
                    await model.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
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
                }
        } label: {
            Image(systemName: menuBar.state.iconState.symbolName)
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(menuBar.state.iconState.tint)
                .accessibilityLabel(menuBar.state.accessibilityLabel)
        }
        .menuBarExtraStyle(.window)
        .badge(menuBar.state.badgeCount)

        // M92 T2: the "Settings…" entry opens this scene — the pause gate
        // and the login-item registration the seams already own.
        Settings {
            SettingsView(model: menuBar)
        }
    }

    /// The cockpit window id the menu bar's "Open Cockpit" activates.
    static let cockpitWindowID = "cockpit"

    /// The app's declared component version (M23 T1 handshake identity).
    static let clientVersion = "0.5.0-beta.1"
}
