// `BraidWidgetBundle.swift` — the M118 widget bundle
// (`docs/milestones/M118.md` T1: "WidgetKit extension (small/medium/
// large) reading from a shared App Group snapshot written by the app").
//
// ADR 0020 App targets, the Widgets row: the extension target
// `com.contextbraid.app.widgets` renders the dashboard glanceables from
// the App Group snapshot cache — the timeline NEVER opens the daemon
// socket (the snapshot is the seam; the app publishes it on every
// fold). The interactive buttons ride the shared `BraidIntents` module
// (the same intent types the app exposes — one identity, no
// duplication), and each performs its daemon verb itself, so A2 holds:
// actions work with the app closed (daemon running).

import BraidIntents
import BraidWidgets
import SwiftUI
import WidgetKit

@main
struct BraidWidgetBundle: WidgetBundle {
    var body: some Widget {
        BraidGlanceWidget()
        if #available(macOS 26.0, *) {
            BraidPauseControl()
        }
    }
}
