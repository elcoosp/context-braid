// `RootView.swift` — the M90 debug dashboard window (A1: the live
// dashboard JSON once connected to the daemon, the honest connection
// proof). Since M93 the cockpit window renders `CockpitView`; this
// surface stays reachable as the `debug` window for diagnostics.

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
