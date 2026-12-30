// `BraidPauseControl.swift` — the M117 hand-off completed: the Control
// Center pause control the widget-extension target enables
// (`docs/milestones/M117.md` A2: "The Control Center surfacing itself
// needs a widget-extension target (the M118 widgets milestone owns that
// target); `TogglePauseIntent` is the exact intent a
// `ControlWidgetToggleButton` embeds").
//
// The stateful control surface (`ControlWidgetToggleButton`) and its
// `ToggleIntent` protocol are the macOS 15/iOS 18 APIs — the availability
// gate follows the API's own floor, the ADR 0020 §3 rule (minor-version
// gating is `#available`, never a silent drop; on macOS 14 the control
// is simply not offered while `TogglePauseIntent` keeps delivering the
// same switch through Shortcuts/Spotlight/Siri).
//
// The toggle's truth is the daemon's pause gate (M91 T4): `perform`
// writes the mode's target state through the documented v1 shim seam
// and the honest read-back decides nothing here — the control has no
// dialog, so the next `config.get` (the menu bar's read-back) reflects
// the written gate (INV-15: no fabricated local state).

import BraidIntents
import SwiftUI
import WidgetKit

@available(macOS 26.0, *)
struct BraidPauseControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(
            kind: "com.contextbraid.pause", provider: BraidPauseControlValueProvider()
        ) { isPaused in
            ControlWidgetToggle(isOn: isPaused, action: BraidPauseToggleIntent()) {
                Label("widget.control.pause.title", systemImage: "pause.fill")
            }
        }
        .displayName("widget.control.pause.title")
    }
}
