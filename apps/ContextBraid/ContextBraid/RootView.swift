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
        // M120 T1: the debug window is reachable from the palette and the
        // cockpit — it announces itself instead of an untitled container.
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid debug dashboard")
    }
}

#Preview {
    RootView(model: .preview())
}
