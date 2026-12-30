// `BraidTimelineProvider.swift` — the M118 timeline provider
// (`docs/milestones/M118.md` T1/T2). It reads ONLY the App Group
// snapshot (`WidgetSnapshotStore.appGroup()` — ADR 0020: widgets never
// open the socket) and plans entries through the pure
// `WidgetTimelinePolicy`:
//
// > **T2.** Timeline policy tuned to avoid battery impact.
// > **A1.** Widgets update within 15 s of state changes (system
// > permitting) and never exceed budget.
//
// The 15-second half of A1 lives app-side: every publish writes the
// snapshot and reloads the timelines (`WidgetSnapshotPublisher`, the
// app target's wiring); this provider supplies the budgeted entries
// between reloads (the 5-minute relative-stamp grid, the 15-minute
// reload floor) and renders the honest placeholder/stale states (INV-15).
//
// T2's locked-screen privacy is view-side: the widget views read the
// `\.redactionReasons` environment (WidgetKit reports `.redacted` while
// the screen is locked) and render the snapshot's `redactedForPrivacy`
// fold — counts and glyphs stay, titles go.

import BraidWidgets
import Foundation
import WidgetKit

/// One timeline entry: the snapshot (or the honest absence of one).
struct BraidWidgetEntry: TimelineEntry {
    let date: Date
    let snapshot: WidgetSnapshot?

    /// The placeholder entry the system renders before the first
    /// timeline lands — the sample state, never a fabricated count set
    /// (INV-15: the placeholder is obviously sample data).
    static func placeholder(date: Date) -> BraidWidgetEntry {
        BraidWidgetEntry(date: date, snapshot: nil)
    }
}

struct BraidTimelineProvider: TimelineProvider {
    func placeholder(in context: Context) -> BraidWidgetEntry {
        BraidWidgetEntry.placeholder(date: Date())
    }

    /// The snapshot render (a widget transition or a gallery preview):
    /// one entry, no forward plan — the cheapest honest answer.
    func getSnapshot(in context: Context, completion: @escaping (BraidWidgetEntry) -> Void) {
        let store = WidgetSnapshotStore.appGroup()
        let snapshot = store.flatMap { try? $0.read() } ?? nil
        completion(BraidWidgetEntry(date: Date(), snapshot: snapshot))
    }

    /// The full timeline: the policy's budgeted forward grid plus its
    /// reload floor. A missing snapshot yields the empty plan — the
    /// widget renders its placeholder and checks back on the floor
    /// instead of thrashing (INV-16).
    func getTimeline(in context: Context, completion: @escaping (Timeline<BraidWidgetEntry>) -> Void) {
        let now = Date()
        let store = WidgetSnapshotStore.appGroup()
        let snapshot = store.flatMap { try? $0.read() } ?? nil
        let plan = WidgetTimelinePolicy.batteryAware.plan(
            snapshot: snapshot,
            now: now,
            isRedacted: false
        )
        let entries = plan.entries.isEmpty
            ? [BraidWidgetEntry.placeholder(date: now)]
            : plan.entries.map { BraidWidgetEntry(date: $0.date, snapshot: $0.snapshot) }
        completion(Timeline(entries: entries, policy: .after(plan.reloadAfter)))
    }
}
