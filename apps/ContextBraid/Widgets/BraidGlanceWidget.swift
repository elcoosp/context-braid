// `BraidGlanceWidget.swift` — the M118 glanceable
// (`docs/milestones/M118.md` T1: "WidgetKit extension (small/medium/
// large)"): one widget, three families, all rendering the App Group
// snapshot. The small family is the attention badge; medium adds the
// attention queue's ack buttons; large adds the workspace rows with
// focus/mute. Every interactive control rides the shared BraidIntents
// (A2: the daemon verb runs from the extension, app closed or not).

import BraidIntents
import BraidWidgets
import SwiftUI
import WidgetKit

struct BraidGlanceWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "com.contextbraid.glance", provider: BraidTimelineProvider()) {
            entry in
            BraidGlanceView(entry: entry)
        }
        .configurationDisplayName("widget.display.name")
        .description("widget.display.description")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}
