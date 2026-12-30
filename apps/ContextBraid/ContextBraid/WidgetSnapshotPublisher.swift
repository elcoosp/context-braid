// `WidgetSnapshotPublisher.swift` — the M118 app-side half of the
// widgets seam (`docs/milestones/M118.md` T1: "a shared App Group
// snapshot written by the app"). ADR 0020 App targets, the Widgets row:
// "the app publishes a snapshot cache the widget timeline reads".
//
// The publisher is the established per-surface client idiom (the menu
// bar, the cockpit and the delivery service each hold their own session
// — many front-ends, one brain): it opens one app-role session,
// subscribes to the dashboard feed and the M116 inbox, folds each
// update into a `WidgetSnapshot` (the tested `BraidWidgets` fold), and
// publishes it into the `group.com.contextbraid` container atomically.
// Every publish bumps the writer's revision, writes the cache and
// reloads the timelines — the 15-second half of A1 ("widgets update
// within 15 s of state changes"); the widget side stays read-only
// between reloads on its budgeted policy (the battery half).
//
// A2's other half lives in the widget intents: they perform the daemon
// verb themselves and mirror the confirmed transition back into the
// same cache, so an ack/mute/focus lands with the app closed (daemon
// running) and the app's next fold re-converges on the daemon truth.
//
// No App Group container (unsigned builds) is the honest no-op: the
// publisher stays idle and the widgets render their placeholder (INV-15).

import BraidClient
import BraidWidgets
import Foundation
import WidgetKit

@MainActor
final class WidgetSnapshotPublisher: ObservableObject {
    /// The App Group cache; `nil` where the container does not exist
    /// (the honest idle state).
    private let store: WidgetSnapshotStore?
    private var client: BraidClient?
    private var feedTask: Task<Void, Never>?
    private var inboxTask: Task<Void, Never>?
    /// The writer's monotonic counter — bumps on every publish so the
    /// widget timeline can tell "republished" from "unchanged".
    private var revision: UInt64 = 0
    /// The last folded inputs (the re-derivation inputs; INV-04 spirit).
    private var payload = DashboardPayload(projects: [], sessions: nil)
    private var inbox = InboxListResult(items: [], counts: InboxCounts())
    private var paused = false

    init(store: WidgetSnapshotStore? = WidgetSnapshotStore.appGroup()) {
        self.store = store
    }

    deinit {
        feedTask?.cancel()
        inboxTask?.cancel()
    }

    /// Opens the session, reads the honest pause gate, subscribes to the
    /// dashboard feed and the attention inbox, and publishes every fold.
    /// The reconnect/backoff contract lives in `BraidClient.connect`; an
    /// exhausted attempt leaves the cache at its last honest state.
    func start(clientVersion: String, socketPath: String) async {
        guard let store else { return }
        let client = BraidClient(transport: PosixSocketTransport())
        self.client = client
        do {
            _ = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            // The pause gate is the daemon's, never a local default (INV-15).
            let config = try await client.getConfiguration()
            paused = config.paused ?? false
            let updates = try await client.subscribeDashboard(includeSnapshot: true)
            feedTask = Task { [weak self] in
                for await update in updates {
                    self?.apply(update: update)
                }
            }
            // The inbox mirror: the snapshot first, then a re-read on every
            // queue transition (the push carries counts; the ack buttons
            // need the items — one round trip per transition, never a poll).
            if let snapshot = try? await client.listInbox() {
                inbox = snapshot
            }
            publish()
            let changes = try await client.subscribeInboxChanges()
            inboxTask = Task { [weak self] in
                for await _ in changes {
                    guard let self else { return }
                    if let fresh = try? await client.listInbox() {
                        self.inbox = fresh
                        self.publish()
                    }
                }
            }
        } catch {
            // The cache keeps its last honest state; the widget renders
            // stale past the freshness horizon (INV-15).
        }
    }

    /// Tears the session down (idempotent); the cache stays for the
    /// widgets' last honest read.
    func stop() async {
        feedTask?.cancel()
        feedTask = nil
        inboxTask?.cancel()
        inboxTask = nil
        await client?.close()
        client = nil
    }

    /// One folded dashboard update: keep the payload, re-publish (T3's
    /// synchronous re-derive, the menu bar's rule).
    private func apply(update: DashboardUpdate) {
        payload = update.payload
        publish()
    }

    /// The fold → cache write → timeline reload (the A1 15 s path).
    private func publish() {
        guard let store else { return }
        revision += 1
        let snapshot = WidgetSnapshot.derive(
            payload: payload,
            inbox: inbox,
            paused: paused,
            nowMs: UInt64(Date().timeIntervalSince1970 * 1000),
            revision: revision
        )
        do {
            try store.write(snapshot)
            WidgetCenter.shared.reloadAllTimelines()
        } catch {
            // An unwritable cache is the honest absence (INV-15): the
            // widgets keep their placeholder; the next fold retries.
        }
    }
}
