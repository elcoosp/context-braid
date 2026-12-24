// `BraidWidgetViews.swift` — the M118 families' SwiftUI rendering
// (`docs/milestones/M118.md` T1/T3). The views are a 1:1 projection of
// the snapshot fold (the `MenuBarState` precedent): counts, status
// tokens and the honest placeholder/stale states (INV-15), with the T2
// locked-screen privacy — the `\.redactionReasons` environment swaps in
// the snapshot's `redactedForPrivacy` fold (titles blank, counts and
// glyphs stay) and the title texts are `privacySensitive()` marks.
//
// The interactive buttons embed the shared BraidIntents: the ack button
// per attention row, the focus/mute buttons per workspace row (T1's
// "focus, ack, mute"). The #Preview blocks at the bottom are T3's
// previews, rendered from the same fixture the tests fold.

import BraidDesign
import BraidIntents
import BraidWidgets
import SwiftUI
import WidgetKit

// MARK: - The root view

struct BraidGlanceView: View {
    let entry: BraidWidgetEntry
    @Environment(\.widgetFamily) private var family
    @Environment(\.redactionReasons) private var redactionReasons

    /// The T2 fold: under the system's redaction the snapshot's display
    /// strings blank (counts and tokens stay).
    private var snapshot: WidgetSnapshot? {
        redactionReasons.contains(.redacted)
            ? entry.snapshot?.redactedForPrivacy
            : entry.snapshot
    }

    var body: some View {
        content
            .containerBackground(for: .widget) {
                Color.clear
            }
    }

    @ViewBuilder
    private var content: some View {
        switch family {
        case .systemSmall:
            BraidSmallGlance(snapshot: snapshot)
        case .systemMedium:
            BraidMediumGlance(snapshot: snapshot)
        default:
            BraidLargeGlance(snapshot: snapshot)
        }
    }
}

// MARK: - The shared state banner (INV-15 honesty)

/// The honest no-data/paused/stale banner: exactly one state at a time,
/// decided from wire facts only — never a guess.
struct BraidStateBanner: View {
    let snapshot: WidgetSnapshot?

    var body: some View {
        if snapshot == nil {
            Label("widget.state.no_data", systemImage: "bolt.slash")
                .font(.caption)
                .foregroundStyle(.secondary)
        } else if let paused = snapshot?.paused, paused {
            Label("widget.state.paused", systemImage: "pause.circle")
                .font(.caption)
                .foregroundStyle(.secondary)
        } else if let snapshot, snapshot.isStale(nowMs: nowMs) {
            Label("widget.state.stale", systemImage: "clock.badge.exclamationmark")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private var nowMs: UInt64 {
        UInt64(Date().timeIntervalSince1970 * 1000)
    }
}

// MARK: - Small (the badge)

struct BraidSmallGlance: View {
    let snapshot: WidgetSnapshot?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            BraidStateBanner(snapshot: snapshot)
            if let snapshot {
                Text("\(snapshot.attentionCount)")
                    .font(.system(size: 34, weight: .semibold, design: .rounded))
                    .privacySensitive()
                Text("widget.attention.pending")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
                Text(String.localizedStringWithFormat(
                    NSLocalizedString("widget.counts.format", comment: ""),
                    snapshot.workingCount, snapshot.completedCount
                ))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .privacySensitive()
            } else {
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        // M120 T1: the glance reads as one announcement — count, label and
        // the working/completed summary in one stop.
        .accessibilityElement(children: .combine)
    }
}

// MARK: - Medium (badge + the attention queue's ack buttons)

struct BraidMediumGlance: View {
    let snapshot: WidgetSnapshot?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            BraidStateBanner(snapshot: snapshot)
            if let snapshot {
                HStack {
                    Text("widget.attention.pending")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text(String.localizedStringWithFormat(
                    NSLocalizedString("widget.counts.format", comment: ""),
                    snapshot.workingCount, snapshot.completedCount
                ))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .privacySensitive()
                }
                if snapshot.inbox.isEmpty {
                    Text("widget.inbox.empty")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(snapshot.inbox.prefix(2)) { item in
                        HStack {
                            Image(systemName: BraidDesign.sessionGlyph(for: "needs_attention").symbol)
                                .foregroundStyle(BraidDesign.sessionGlyph(for: "needs_attention").color)
                                .accessibilityHidden(true)
                            Text(item.repo)
                                .font(.caption)
                                .privacySensitive()
                            Spacer()
                            // The T1 ack button: the daemon verb runs in
                            // the extension (A2 — app closed or not).
                            Button(intent: BraidWidgetAckIntent(itemId: item.id)) {
                                Image(systemName: BraidDesign.sessionGlyph(for: "completed").symbol)
                            }
                            .buttonStyle(.plain)
                            // M120 T1: icon-only buttons need their action
                            // spoken, not guessed from a glyph.
                            .accessibilityLabel(Text("widget.a11y.ack"))
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

// MARK: - Large (the full glanceable: queue + workspaces)

struct BraidLargeGlance: View {
    let snapshot: WidgetSnapshot?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            BraidStateBanner(snapshot: snapshot)
            if let snapshot {
                HStack {
                    Text("widget.attention.pending")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text(String.localizedStringWithFormat(
                    NSLocalizedString("widget.counts.format", comment: ""),
                    snapshot.workingCount, snapshot.completedCount
                ))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .privacySensitive()
                }
                ForEach(snapshot.inbox.prefix(4)) { item in
                    HStack {
                        Image(systemName: BraidDesign.sessionGlyph(for: "needs_attention").symbol)
                            .foregroundStyle(BraidDesign.sessionGlyph(for: "needs_attention").color)
                            .accessibilityHidden(true)
                        Text(item.repo)
                            .font(.caption)
                            .privacySensitive()
                        Spacer()
                        Button(intent: BraidWidgetAckIntent(itemId: item.id)) {
                            Image(systemName: BraidDesign.sessionGlyph(for: "completed").symbol)
                        }
                        .buttonStyle(.plain)
                        // M120 T1: the action name rides the catalog, not
                        // the glyph.
                        .accessibilityLabel(Text("widget.a11y.ack"))
                    }
                }
                Divider()
                if snapshot.items.isEmpty {
                    Text("widget.session.none")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                ForEach(snapshot.items.prefix(5)) { item in
                    HStack {
                        Image(systemName: item.state.glyph.symbol)
                            .foregroundStyle(item.state.glyph.color)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 0) {
                            Text(item.title.isEmpty ? item.repo : item.title)
                                .font(.caption)
                                .lineLimit(1)
                                .privacySensitive()
                            if let branch = item.branch {
                                Text(branch)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                    .privacySensitive()
                            }
                        }
                        Spacer()
                        // T1's focus and mute buttons per row.
                        if !item.muted {
                            Button(intent: BraidWidgetFocusIntent(repo: item.repo)) {
                                Image(systemName: "arrow.up.right.square")
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(Text("widget.a11y.focus"))
                            Button(intent: BraidWidgetMuteIntent(repo: item.repo)) {
                                Image(systemName: "bell.slash")
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(Text("widget.a11y.mute"))
                        }
                    }
                    // M120 T1: the row reads as one element — the state
                    // word (the shape's text half, never color alone) then
                    // the title and branch.
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel(Text(verbatim: [
                        NSLocalizedString(
                            "widget.a11y.state.\(item.state.rawValue)", comment: ""
                        ),
                        item.title.isEmpty ? item.repo : item.title,
                        item.branch ?? "",
                    ]
                    .filter { !$0.isEmpty }
                    .joined(separator: ", ")))
                }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

/// The M123 shared glyph for one widget state token (A2: the generated
/// `BraidDesign.sessionGlyphs` table — `design/tokens.json` — replaces
/// the pre-M123 local vocabulary, whose attention orange and working
/// blue never matched the menu bar's coral/cyan).
private extension WidgetSessionStateToken {
    /// The canonical design-token key this state renders with.
    var glyphKey: String {
        switch self {
        case .attention: "needs_attention"
        case .working: "working"
        case .completed: "completed"
        case .idle: "idle"
        }
    }

    /// The glyph (shape + tint + word) the row renders.
    var glyph: BraidStatusGlyph {
        BraidDesign.sessionGlyph(for: glyphKey)
    }
}

// MARK: - T3 previews

#Preview("small", widget: { BraidGlanceWidget() }, family: .systemSmall) {
    BraidGlanceView(entry: BraidWidgetEntry(date: Date(), snapshot: BraidPreviewFixtures.snapshot))
}

#Preview("medium", widget: { BraidGlanceWidget() }, family: .systemMedium) {
    BraidGlanceView(entry: BraidWidgetEntry(date: Date(), snapshot: BraidPreviewFixtures.snapshot))
}

#Preview("large", widget: { BraidGlanceWidget() }, family: .systemLarge) {
    BraidGlanceView(entry: BraidWidgetEntry(date: Date(), snapshot: BraidPreviewFixtures.snapshot))
}

#Preview("no data", widget: { BraidGlanceWidget() }, family: .systemMedium) {
    BraidGlanceView(entry: BraidWidgetEntry(date: Date(), snapshot: nil))
}

/// The preview fixture: the same shape the tests fold — three repos,
/// one attention row, the pause gate off (INV-15's honest baseline).
enum BraidPreviewFixtures {
    static let snapshot = WidgetSnapshot(
        schemaVersion: WidgetSnapshot.schemaVersion,
        revision: 1,
        generatedAtMs: UInt64(Date().timeIntervalSince1970 * 1000),
        paused: false,
        privacyRedacted: false,
        repoCount: 3,
        workingCount: 2,
        completedCount: 1,
        attentionCount: 1,
        items: [
            WidgetSnapshotItem(
                id: "alpha", repo: "alpha", repoPath: "/repos/alpha", branch: "main",
                title: "Working on alpha", fullTitle: "alpha: Working on alpha",
                state: .working, failing: false, muted: false,
                focusRoute: WidgetFocusRoute(browser: "chrome", windowId: 1, tabId: 1)
            ),
            WidgetSnapshotItem(
                id: "beta", repo: "beta", repoPath: "/repos/beta", branch: "feat/widgets",
                title: "Reviewing beta", fullTitle: "beta: Reviewing beta",
                state: .attention, failing: false, muted: false,
                focusRoute: WidgetFocusRoute(browser: "chrome", windowId: 1, tabId: 2)
            ),
            WidgetSnapshotItem(
                id: "gamma", repo: "gamma", repoPath: "/repos/gamma", branch: nil,
                title: "", fullTitle: "gamma",
                state: .idle, failing: false, muted: true,
                focusRoute: nil
            ),
        ],
        inbox: [
            WidgetSnapshotInboxEntry(
                id: "alert:beta:2", repo: "beta", reason: "needs_attention",
                state: "new", sinceMs: UInt64(Date().timeIntervalSince1970 * 1000 - 60_000)
            )
        ]
    )
}
