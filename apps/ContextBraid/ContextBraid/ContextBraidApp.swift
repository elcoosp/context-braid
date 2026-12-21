// `ContextBraidApp.swift` — the native app's SwiftUI lifecycle entry
// (M90 T1, `docs/milestones/M90.md`: "Scaffold `apps/ContextBraid`
// (SwiftUI lifecycle, LSUIElement agent app)").
//
// ADR 0020 (docs/adr/0020-native-app-architecture.md): the app is a pure
// protocol v2 client of the daemon — it renders daemon state and sends
// actions; it never owns session truth, git logic or policy, and holds no
// TCC grant of its own (INV-09).

import BraidClient
import BraidUI
import SwiftUI

@main
struct ContextBraidApp: App {
    @StateObject private var model: DashboardViewModel

    init() {
        // The real client: the daemon's run-dir socket (M0 H-003), the
        // `app` role (M9 role-scoped capabilities), the workspace version.
        let client = BraidClient(transport: PosixSocketTransport())
        _model = StateObject(wrappedValue: DashboardViewModel(client: client))
    }

    var body: some Scene {
        WindowGroup("ContextBraid") {
            RootView(model: model)
                .task {
                    await model.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
        }
        .windowStyle(.hiddenTitleBar)
    }

    /// The app's declared component version (M23 T1 handshake identity).
    static let clientVersion = "0.5.0-beta.1"
}
