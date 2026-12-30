// `DashboardFeed.swift` — the dashboard subscription stream (M90 T2 over
// M8 T1/T3 semantics).
//
// Swift port of `packages/client/src/subscription.ts`: keyed per-project
// patches fold onto the last-known snapshot (M8 T1), a seq gap resyncs
// from `dashboard.get` instead of applying patches onto a hole (M8 A2 /
// REQ-032), and the `recovery` flag rides through so the UI can show the
// honest state (INV-15). INV-04's client twin: unchanged state keeps its
// value-identity so SwiftUI idles.

import Foundation

/// Folds keyed per-project patches onto a project list (M8 T1).
/// `remove` drops by `repo_name`; `upsert` replaces or appends by it.
public func applyDashboardPatches(
    _ projects: [ProjectWorkspace], _ patches: [DashboardPatch]
) -> [ProjectWorkspace] {
    var next = projects.filter { project in
        !patches.contains { patch in
            patch.op == .remove && patch.repo_name == project.repo_name
        }
    }
    for patch in patches where patch.op == .upsert {
        guard let project = patch.project else { continue }
        if let index = next.firstIndex(where: { $0.repo_name == patch.repo_name }) {
            next[index] = project
        } else {
            next.append(project)
        }
    }
    return next
}

/// One dashboard subscription over one client: consumes the connection's
/// `dashboard.updated` events and emits folded [`DashboardUpdate`]s.
public final class DashboardFeed: Sendable {
    private let client: BraidClient
    private let subscriptionId: String
    // Value state guarded by a lock (non-isolated class consumed from the
    // pump task and subscriber tasks alike).
    private let lock = NSLock()
    private var projects: [ProjectWorkspace]
    private var lastSeq: UInt64
    /// The inline snapshot update the first `updates()` consumer receives
    /// (seq 0, the seed the M8 clients render before any event lands).
    private var seedUpdate: DashboardUpdate?
    private var updateContinuations: [UUID: AsyncStream<DashboardUpdate>.Continuation] = [:]
    private var consumeTask: Task<Void, Never>?

    init(client: BraidClient, subscriptionId: String) {
        self.client = client
        self.subscriptionId = subscriptionId
        self.projects = []
        self.lastSeq = 0
    }

    /// Seeds the state from the subscribe result's inline snapshot
    /// (`include_snapshot`, REQ-037).
    func seedSnapshot(_ snapshot: DashboardPayload) {
        lock.lock()
        projects = snapshot.projects
        lastSeq = 0
        seedUpdate = DashboardUpdate(seq: 0, recovery: false, payload: snapshot)
        lock.unlock()
    }

    /// Starts consuming events (idempotent) and returns the update stream.
    public func updates() -> AsyncStream<DashboardUpdate> {
        start()
        let (stream, continuation) = AsyncStream.makeStream(
            of: DashboardUpdate.self, bufferingPolicy: .unbounded
        )
        lock.lock()
        let seed = seedUpdate
        seedUpdate = nil
        updateContinuations[UUID()] = continuation
        lock.unlock()
        if let seed {
            continuation.yield(seed)
        }
        return stream
    }

    /// Stops the feed: unsubscribes on the daemon (REQ-030) and finishes
    /// every update stream.
    public func stop() async {
        lock.lock()
        let continuations = Array(updateContinuations.values)
        updateContinuations.removeAll()
        let task = consumeTask
        consumeTask = nil
        lock.unlock()
        for continuation in continuations {
            continuation.finish()
        }
        task?.cancel()
        _ = try? await client.request(
            "dashboard.unsubscribe",
            params: JSONValue(["subscription_id": .string(subscriptionId)])
        )
    }

    private func start() {
        lock.lock()
        let alreadyStarted = consumeTask != nil
        if !alreadyStarted {
            consumeTask = Task { [client] in
                let events = await client.events()
                for await envelope in events {
                    guard envelope.kind == .event, envelope.event == "dashboard.updated" else {
                        continue
                    }
                    await self.apply(envelope: envelope)
                }
            }
        }
        lock.unlock()
    }

    /// Applies one `dashboard.updated` envelope to the state and fans the
    /// folded payload out to the subscribers.
    private func apply(envelope: Envelope) async {
        guard let data = envelope.data else { return }
        guard let event = try? JSONDecoder().decode(DashboardUpdatedEvent.self, from: Self.encoded(data)) else {
            return
        }
        lock.lock()
        // M8 A2 / REQ-032: a seq gap means events were lost on the wire —
        // resync from a snapshot instead of applying patches onto a hole.
        if event.seq != lastSeq + 1 && event.recovery != true {
            lock.unlock()
            await resync()
            return
        }
        let payload: DashboardPayload
        if let full = event.full {
            payload = full
        } else {
            payload = DashboardPayload(
                projects: applyDashboardPatches(projects, event.patches ?? []),
                sessions: nil
            )
        }
        projects = payload.projects
        lastSeq = event.seq
        let continuations = Array(updateContinuations.values)
        lock.unlock()
        // The wire flag is additive-optional (REQ-032): an absent flag is
        // "not a recovery", the same semantics the seq-gap check applies.
        let update = DashboardUpdate(seq: event.seq, recovery: event.recovery ?? false, payload: payload)
        for continuation in continuations {
            continuation.yield(update)
        }
    }

    /// Recovers from a seq gap: `dashboard.get` becomes the new truth with
    /// the honest `recovery` flag (INV-15) — a failed resync keeps the last
    /// good state (the next reconnect owns recovery).
    private func resync() async {
        guard let payload = try? await client.getDashboard() else {
            return
        }
        lock.lock()
        projects = payload.projects
        let continuations = Array(updateContinuations.values)
        lock.unlock()
        let update = DashboardUpdate(seq: lastSeq, recovery: true, payload: payload)
        for continuation in continuations {
            continuation.yield(update)
        }
    }

    private static func encoded(_ value: JSONValue) -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(value)) ?? Data()
    }
}
