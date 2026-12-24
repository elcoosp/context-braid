// `WidgetTimeline.swift` — the M118 T2 timeline policy
// (`docs/milestones/M118.md`: "Timeline policy tuned to avoid battery
// impact") as a pure plan the provider renders:
//
// > **A1.** Widgets update within 15 s of state changes (system
// > permitting) and never exceed budget.
//
// - "Never exceed budget" is the entry cap: the plan pre-renders the
//   relative "as of" stamps on a 5-minute grid across a 30-minute
//   horizon (6 entries ≤ the 8-entry budget), so the display stays
//   honest between reloads without extra reload requests.
// - The battery rule is the 15-minute reload floor: the timeline's own
//   next refresh never asks earlier than that. The A1 15-second path is
//   NOT this date — it is the publisher's `WidgetCenter` reload that
//   fires on every snapshot write (the app-side half of the seam).
// - A stale snapshot collapses to one honest stale entry (INV-15) —
//   the widget never pre-renders hours of frozen numbers.

import Foundation

/// The battery/privacy constants the provider plans with.
public struct WidgetTimelinePolicy: Equatable, Sendable {
    /// The A1 entry budget ("never exceed budget").
    public let maxEntries: Int
    /// The relative-stamp re-render step, minutes.
    public let stepMinutes: Int
    /// How far ahead the plan pre-renders, minutes.
    public let horizonMinutes: Int
    /// The reload floor (the battery rule), minutes.
    public let reloadFloorMinutes: Int

    public init(
        maxEntries: Int,
        stepMinutes: Int,
        horizonMinutes: Int,
        reloadFloorMinutes: Int
    ) {
        self.maxEntries = maxEntries
        self.stepMinutes = stepMinutes
        self.horizonMinutes = horizonMinutes
        self.reloadFloorMinutes = reloadFloorMinutes
    }

    /// The shipped policy: 6 forward entries on a 5-minute grid inside a
    /// 30-minute horizon (≤ the 8-entry budget), 15-minute reload floor.
    public static let batteryAware = WidgetTimelinePolicy(
        maxEntries: 8,
        stepMinutes: 5,
        horizonMinutes: 30,
        reloadFloorMinutes: 15
    )
}

/// One timeline entry: the snapshot the family renders, the entry's
/// date (the pre-rendered relative stamp), and the locked-screen
/// redaction flag (T2).
public struct WidgetTimelineEntry: Equatable, Sendable {
    public let date: Date
    public let snapshot: WidgetSnapshot
    public let isRedacted: Bool

    public init(date: Date, snapshot: WidgetSnapshot, isRedacted: Bool) {
        self.date = date
        self.snapshot = snapshot
        self.isRedacted = isRedacted
    }
}

/// The plan the provider turns into a `Timeline`: the entries plus the
/// reload date it requests when the timeline ends.
public struct WidgetTimelinePlan: Equatable, Sendable {
    public let entries: [WidgetTimelineEntry]
    public let reloadAfter: Date

    public init(entries: [WidgetTimelineEntry], reloadAfter: Date) {
        self.entries = entries
        self.reloadAfter = reloadAfter
    }
}

extension WidgetTimelinePolicy {
    /// Plans the timeline for one snapshot (or none) against an injected
    /// clock. Pure — no `Date()` anywhere (M24's fake rule).
    ///
    /// - `snapshot == nil`: the app has not published yet — an empty
    ///   plan on the reload floor (the provider renders its placeholder;
    ///   the widget checks back honestly instead of thrashing).
    /// - A stale snapshot: one honest stale entry + the reload floor.
    /// - Otherwise: the forward grid, capped by `maxEntries`.
    public func plan(
        snapshot: WidgetSnapshot?,
        now: Date,
        isRedacted: Bool
    ) -> WidgetTimelinePlan {
        let reloadAfter = now.addingTimeInterval(TimeInterval(reloadFloorMinutes * 60))
        guard let snapshot else {
            return WidgetTimelinePlan(entries: [], reloadAfter: reloadAfter)
        }
        let nowMs = UInt64(now.timeIntervalSince1970 * 1000)
        guard !snapshot.isStale(nowMs: nowMs) else {
            return WidgetTimelinePlan(
                entries: [
                    WidgetTimelineEntry(
                        date: now,
                        snapshot: snapshot,
                        isRedacted: isRedacted
                    )
                ],
                reloadAfter: reloadAfter
            )
        }
        let stepCount = min(horizonMinutes / stepMinutes, maxEntries)
        let entries = (0..<stepCount).map { index in
            let step = TimeInterval((index + 1) * stepMinutes * 60)
            return WidgetTimelineEntry(
                date: now.addingTimeInterval(step),
                snapshot: snapshot,
                isRedacted: isRedacted
            )
        }
        return WidgetTimelinePlan(entries: entries, reloadAfter: reloadAfter)
    }
}
