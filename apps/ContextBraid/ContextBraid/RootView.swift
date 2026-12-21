// `RootView.swift` — the app's root (M90 A1: the debug view showing the
// live dashboard JSON once connected to the daemon). The cockpit, menu
// bar and settings surfaces are M92–M96; they render on top of this
// model, not beside it.

import BraidUI
import SwiftUI

struct RootView: View {
    @ObservedObject var model: DashboardViewModel

    var body: some View {
        NavigationSplitView {
            List {
                Section("Connection") {
                    LabeledContent("Client", value: "ContextBraid.app (M90 scaffold)")
                    LabeledContent("Socket", value: "daemon run dir (braid.sock)")
                }
            }
            .listStyle(.sidebar)
        } detail: {
            DebugDashboardView(model: model)
        }
    }
}

#Preview {
    RootView(model: .preview())
}
