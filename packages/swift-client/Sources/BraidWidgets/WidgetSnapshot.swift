// `WidgetSnapshot.swift` — the M118 shared App Group snapshot's model
// (`docs/milestones/M118.md` T1: "a shared App Group snapshot written by
// the app"). ADR 0020 App targets: "the app publishes a snapshot cache
// the widget timeline reads; widgets never open the socket themselves" —
// this file is that cache's shape and the two folds around it:
//
// - `WidgetSnapshot.derive` folds the dashboard payload + the M116 inbox
//   snapshot into the glanceable projection, under the same conventions
//   the menu bar obeys (INV-05 truncation, INV-15 honesty, the M99 focus
//   route's "focused tab wins, then the most recently updated");
// - the post-action mutations (`acknowledging`, `muting`) mirror ONLY
//   what the daemon confirmed over the wire — the widget's buttons write
//   back the accepted transition, never a guess (INV-15).
//
// Everything here is sans-WidgetKit Foundation so it runs (and tests)
// identically in the app, the extension and CI's Linux leg.

import BraidClient
import Foundation

/// The per-row state token the widget glyphs render — the same
/// precedence the menu bar outline uses (attention > working >
/// completed > idle). A token, not UI copy (INV-07: views localize).
public enum WidgetSessionStateToken: String, Codable, Equatable, Sendable, CaseIterable {
    case working
    case attention
    case completed
    case idle

    /// The worst-of precedence across one workspace's tabs.
    static func worst(of statuses: [AgentStatus]) -> WidgetSessionStateToken {
        if statuses.contains(.needsAttention) {
            return .attention
        }
        if statuses.contains(.working) {
            return .working
        }
        if statuses.contains(.completed) {
            return .completed
        }
        return .idle
    }
}

/// The address one widget action targets: the agent tab the M99 focus
/// route would have jumped to, or the editor open the resolver falls
/// back to when the repo carries no tab (URLActions.swift's honest
/// fallback). Codable because it crosses the App Group in the snapshot.
public enum WidgetFocusRoute: Codable, Equatable, Sendable {
    /// The `tab.focus` address (browser + window + tab ids).
    case tab(browser: String, windowId: Int64, tabId: Int64)
    /// The `repo.open` editor fallback (the daemon validates the path).
    case editor(path: String)

    /// The common constructor: a live tab address from the dashboard.
    /// (The editor fallback constructs through the `editor(path:)` case
    /// itself — `WidgetFocusRoute.editor(path:)`.)
    public init(browser: String, windowId: Int64, tabId: Int64) {
        self = .tab(browser: browser, windowId: windowId, tabId: tabId)
    }
}

/// One glanceable row: one repository workspace, the same unit the menu
/// bar outline and the cockpit render (never a per-tab flood — the
/// widget families hold one row per repo).
public struct WidgetSnapshotItem: Codable, Equatable, Sendable, Identifiable {
    /// Stable id (the repo name — the same address `repo.mute` takes).
    public var id: String
    public var repo: String
    /// The validated repo path the editor fallback opens.
    public var repoPath: String
    public var branch: String?
    /// The truncated row title (INV-05: ≤ 38 chars).
    public var title: String
    /// The full text (tooltip / VoiceOver / large-family row).
    public var fullTitle: String
    public var state: WidgetSessionStateToken
    /// The checked-out branch's CI failed (M75 T3, the menu-bar rule).
    public var failing: Bool
    /// The repo's mute window is live right now (M0 semantics).
    public var muted: Bool
    /// The tab address the focus button jumps to; `nil` when the repo
    /// carries no agent tab (the decision falls back to the editor).
    public var focusRoute: WidgetFocusRoute?

    public init(
        id: String,
        repo: String,
        repoPath: String,
        branch: String?,
        title: String,
        fullTitle: String,
        state: WidgetSessionStateToken,
        failing: Bool,
        muted: Bool,
        focusRoute: WidgetFocusRoute?
    ) {
        self.id = id
        self.repo = repo
        self.repoPath = repoPath
        self.branch = branch
        self.title = title
        self.fullTitle = fullTitle
        self.state = state
        self.failing = failing
        self.muted = muted
        self.focusRoute = focusRoute
    }
}

/// One attention-queue mirror entry (the ack button's target). The
/// daemon's `inbox.list` order is preserved — the widget never
/// re-orders the queue (INV-15).
public struct WidgetSnapshotInboxEntry: Codable, Equatable, Sendable, Identifiable {
    /// The stable id (the delivered alert's dedup id) `inbox.ack` takes.
    public var id: String
    public var repo: String
    /// The reason kind (`needs_attention`, `zip_ready`, …) — a token.
    public var reason: String
    /// The lifecycle state (`new` / `seen` — pending only).
    public var state: String
    /// The epoch-ms raise time.
    public var sinceMs: UInt64

    public init(id: String, repo: String, reason: String, state: String, sinceMs: UInt64) {
        self.id = id
        self.repo = repo
        self.reason = reason
        self.state = state
        self.sinceMs = sinceMs
    }
}

/// The App Group snapshot itself: the app publishes it after every
/// dashboard/inbox fold, the widget timelines read it, the widget's
/// buttons write the daemon-confirmed transitions back. Codable (JSON),
/// `Sendable`, and versioned — a reader refuses a shape it does not know.
public struct WidgetSnapshot: Codable, Equatable, Sendable {
    /// The schema the reader expects; a newer writer's snapshot reads as
    /// absent (an old extension must not render unknown fields, INV-15).
    public static let schemaVersion = 1
    /// INV-05: the row-title budget (the menu bar's rule).
    public static let titleLimit = 38
    /// The glanceable row cap (the families render at most this many).
    public static let itemCountLimit = 12
    /// The inbox mirror cap (the large family's queue section).
    public static let inboxItemLimit = 8
    /// Past this age the widget renders its honest stale state (INV-15)
    /// instead of frozen numbers.
    public static let staleAfterMs: UInt64 = 15 * 60_000

    public var schemaVersion: Int
    /// The writer's monotonic counter — bumps on every publish so the
    /// timeline can tell "republished" from "unchanged" (INV-04 spirit).
    public var revision: UInt64
    public var generatedAtMs: UInt64
    /// The daemon's pause gate (read back, never assumed — M91 T4).
    public var paused: Bool
    /// The locked-screen privacy flag (T2): display strings are blanked,
    /// counts and tokens stay.
    public var privacyRedacted: Bool
    public var repoCount: Int
    public var workingCount: Int
    public var completedCount: Int
    /// The M116 inbox pending total (`new + seen`) — the same number the
    /// M117 badges show; never a local re-derivation.
    public var attentionCount: Int
    public var items: [WidgetSnapshotItem]
    public var inbox: [WidgetSnapshotInboxEntry]

    public init(
        schemaVersion: Int,
        revision: UInt64,
        generatedAtMs: UInt64,
        paused: Bool,
        privacyRedacted: Bool,
        repoCount: Int,
        workingCount: Int,
        completedCount: Int,
        attentionCount: Int,
        items: [WidgetSnapshotItem],
        inbox: [WidgetSnapshotInboxEntry]
    ) {
        self.schemaVersion = schemaVersion
        self.revision = revision
        self.generatedAtMs = generatedAtMs
        self.paused = paused
        self.privacyRedacted = privacyRedacted
        self.repoCount = repoCount
        self.workingCount = workingCount
        self.completedCount = completedCount
        self.attentionCount = attentionCount
        self.items = items
        self.inbox = inbox
    }

    /// INV-05's truncation (the menu bar's exact rule: budget − 1 + …).
    static func truncated(_ text: String) -> String {
        guard text.count > titleLimit else { return text }
        let cut = text.prefix(titleLimit - 1)
        return "\(cut)…"
    }

    /// The publish fold: dashboard payload + inbox snapshot + the pause
    /// gate → the glanceable projection. `revision` is the publisher's
    /// monotonic counter; `nowMs` is the injected clock (M24's fake rule
    /// — mute windows and staleness evaluate against it, never `Date()`).
    ///
    /// - The focus route per row mirrors the M99 resolver's rule
    ///   ("focused tab wins, then the most recently updated"); a repo
    ///   without tabs carries `nil` and the focus decision falls back to
    ///   the editor path (the resolver's own fallback).
    /// - The inbox mirror keeps only pending (`new`/`seen`) items in the
    ///   daemon's order, capped for the large family.
    public static func derive(
        payload: DashboardPayload,
        inbox: InboxListResult,
        paused: Bool,
        nowMs: UInt64,
        revision: UInt64
    ) -> WidgetSnapshot {
        var working = 0
        var completed = 0
        var items: [WidgetSnapshotItem] = []

        for project in payload.projects.prefix(itemCountLimit) {
            let statuses = project.tabs.map(\.status)
            working += statuses.filter { $0 == .working }.count
            completed += statuses.filter { $0 == .completed }.count
            // The M99 rule: the focused tab wins, then the most recent.
            let selected = project.tabs.first { $0.is_focused == true }
                ?? project.tabs.max { $0.updated_at_ms < $1.updated_at_ms }
            let full = selected.map { "\(project.repo_name): \($0.title)" }
                ?? project.repo_name
            items.append(
                WidgetSnapshotItem(
                    id: project.repo_name,
                    repo: project.repo_name,
                    repoPath: project.repo_path,
                    branch: project.git_branch,
                    title: selected.map { Self.truncated($0.title) } ?? "",
                    fullTitle: full,
                    state: .worst(of: statuses),
                    failing: (project.branch_ci?.state ?? "") == "failure",
                    muted: (project.muted_until_ms ?? 0) > nowMs,
                    focusRoute: selected.map {
                        WidgetFocusRoute(
                            browser: $0.browser,
                            windowId: $0.window_id,
                            tabId: $0.tab_id
                        )
                    }
                )
            )
        }

        let pendingStates: Set<String> = ["new", "seen"]
        let mirror = inbox.items
            .filter { pendingStates.contains($0.state) }
            .prefix(inboxItemLimit)
            .map {
                WidgetSnapshotInboxEntry(
                    id: $0.id, repo: $0.repo, reason: $0.reason,
                    state: $0.state, sinceMs: $0.since_ms
                )
            }

        return WidgetSnapshot(
            schemaVersion: schemaVersion,
            revision: revision,
            generatedAtMs: nowMs,
            paused: paused,
            privacyRedacted: false,
            repoCount: payload.projects.count,
            workingCount: working,
            completedCount: completed,
            attentionCount: Int(inbox.counts.pending),
            items: items,
            inbox: Array(mirror)
        )
    }

    /// T2 privacy ("hide titles when screen locked"): every display
    /// string blanks; the counts, flags and tokens stay — the locked
    /// timeline renders numbers and glyphs only.
    public var redactedForPrivacy: WidgetSnapshot {
        var redacted = self
        redacted.privacyRedacted = true
        redacted.items = items.map { item in
            var blanked = item
            blanked.title = ""
            blanked.fullTitle = ""
            blanked.branch = nil
            return blanked
        }
        redacted.inbox = inbox.map { entry in
            var blanked = entry
            blanked.repo = ""
            return blanked
        }
        return redacted
    }

    /// The ack button's write-back: removes the pending entry the
    /// daemon's `inbox.ack` confirmed resolved and follows the count.
    /// An unknown id is the honest no-op (the copy says so, INV-15).
    public func acknowledging(itemId: String) -> WidgetSnapshot {
        guard let index = inbox.firstIndex(where: { $0.id == itemId }) else {
            return self
        }
        var acked = self
        acked.inbox.remove(at: index)
        acked.attentionCount = max(0, acked.attentionCount - 1)
        return acked
    }

    /// The mute button's write-back: arms the row's mute flag until the
    /// daemon's `repo.mute` answer says so. An unknown repo is the
    /// honest no-op.
    public func muting(repo: String, untilMs: UInt64, nowMs: UInt64) -> WidgetSnapshot {
        guard untilMs > nowMs,
            let index = items.firstIndex(where: { $0.repo == repo })
        else {
            return self
        }
        var muted = self
        muted.items[index].muted = true
        return muted
    }

    /// INV-15 honesty: past the freshness horizon the widget renders its
    /// stale state rather than frozen numbers.
    public func isStale(nowMs: UInt64) -> Bool {
        generatedAtMs &+ Self.staleAfterMs < nowMs
    }
}
