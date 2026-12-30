// `BraidTestSupport.swift` — deterministic test doubles (M24's rule: fakes, not
// sleeps) plus the sample payloads the golden tests assert against.

import BraidClient
import Foundation

/// A scripted transport whose `send` answers through per-method handlers —
/// an in-process fake daemon (REQ-020: the response reuses the request id).
/// All frame flow is ordered through a serial queue so no test needs a
/// sleep.
final class FakeDaemonTransport: BraidTransport, @unchecked Sendable {
    typealias Handler = @Sendable (String, JSONValue) -> JSONValue?

    private let lock = NSLock()
    private var sentFrames: [Data] = []
    private var stream: AsyncStream<Data>?
    private var continuation: AsyncStream<Data>.Continuation?
    /// The per-method response builder (the fake daemon's routing table).
    let handlers: [String: Handler]
    /// When set, the next `connect` fails once with this error, then
    /// succeeds (the reconnect test drives it).
    var connectFailure: Error?
    /// When set, every `connect` fails with this error (the give-up test).
    var persistentConnectFailure: Error?
    private var connectCount = 0

    init(handlers: [String: Handler]) {
        self.handlers = handlers
    }

    var framesSent: [Data] {
        lock.lock()
        defer { lock.unlock() }
        return sentFrames
    }

    var connectAttempts: Int {
        lock.lock()
        defer { lock.unlock() }
        return connectCount
    }

    func connect(path: String) async throws {
        lock.lock()
        connectCount += 1
        let failure = connectFailure
        connectFailure = nil
        let persistent = persistentConnectFailure
        lock.unlock()
        if let failure {
            throw failure
        }
        if let persistent {
            throw persistent
        }
    }

    func send(_ data: Data) async throws {
        guard let envelope = try? JSONDecoder().decode(Envelope.self, from: data) else {
            return
        }
        lock.lock()
        sentFrames.append(data)
        lock.unlock()
        guard envelope.kind == .request, let method = envelope.method else { return }
        let handler = handlers[method]
        let params = envelope.params ?? JSONValue([:])
        let reply = handler?(method, params)
        guard let reply else { return }
        // A reply in the coded-error shape (REQ-007: `{code, message, …}`)
        // rides a `kind: "error"` envelope on the real daemon — REQ-011's
        // rejection path. The fake speaks the same wire, so a coded
        // rejection reaches the client as a typed error, never as a
        // result-shape transport failure.
        if let error = Self.codedError(reply) {
            let response = Envelope(
                data: nil,
                error: error,
                event: nil,
                id: envelope.id,
                kind: .error,
                method: nil,
                params: nil,
                result: nil,
                ts: nil,
                v: 2
            )
            yieldFrame(response)
            return
        }
        let response = Envelope(
            data: nil,
            error: nil,
            event: nil,
            id: envelope.id,
            kind: .response,
            method: nil,
            params: nil,
            result: reply,
            ts: nil,
            v: 2
        )
        yieldFrame(response)
    }

    /// The `ProtocolError` behind a handler reply in the REQ-007 coded
    /// error shape (`code` + `message`), `nil` for ordinary results.
    private static func codedError(_ reply: JSONValue) -> ProtocolError? {
        guard let object = reply.objectValue,
              case .int(let code)? = object["code"],
              code >= 0, code <= Int64(UInt16.max),
              case .string(let message)? = object["message"]
        else {
            return nil
        }
        func optionalString(_ key: String) -> String? {
            if case .string(let text)? = object[key] { return text }
            return nil
        }
        return ProtocolError(
            code: UInt16(code), data: object["data"], doc: optionalString("doc"),
            message: message,
            remedy: optionalString("remedy"), title: optionalString("title")
        )
    }

    /// Pushes one event envelope to the client (the fake daemon's push leg).
    func emitEvent(event: String, data: JSONValue) {
        let envelope = Envelope(
            data: data,
            error: nil,
            event: event,
            id: "e\(UUID().uuidString)",
            kind: .event,
            method: nil,
            params: nil,
            result: nil,
            ts: 1,
            v: 2
        )
        yieldFrame(envelope)
    }

    func lines() -> AsyncStream<Data> {
        lock.lock()
        defer { lock.unlock() }
        if let stream {
            return stream
        }
        let pair = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .unbounded)
        stream = pair.stream
        continuation = pair.continuation
        return pair.stream
    }

    func close() async {
        lock.lock()
        let continuation = self.continuation
        self.continuation = nil
        stream = nil
        lock.unlock()
        continuation?.finish()
    }

    private func yieldFrame(_ envelope: Envelope) {
        lock.lock()
        let continuation = self.continuation
        lock.unlock()
        var encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        var data = (try? encoder.encode(envelope)) ?? Data()
        data.append(UInt8(ascii: "\n"))
        continuation?.yield(data)
    }
}

/// The canonical capabilities answer (`session.open`, REQ-013 + M23 T1),
/// shaped exactly like the daemon's reply in
/// `crates/braid-daemon/src/protocol_v2/mod.rs` `capabilities`.
func sampleCapabilitiesJSON() -> JSONValue {
    JSONValue([
        "protocol": .string("v2"),
        "heartbeat_ms": .int(15_000),
        "max_frame": .int(4_194_304),
        "events": .array([.string("dashboard.updated"), .string("tab.focus")]),
        "features": .array([]),
        "daemon_version": .string("0.5.0-beta.1"),
        "server_time_ms": .int(1_766_000_000_000),
        "compatibility": JSONValue([
            "status": .string("ok"),
            "degraded_features": .array([]),
            "reason": .string("app 0.5.0-beta.1 speaks v2 within the shipped window"),
        ]),
    ])
}

/// One live project payload the golden and feed tests fold patches onto.
func sampleProject(name: String, alert: Bool = false) -> ProjectWorkspace {
    ProjectWorkspace(
        repo_name: name,
        repo_path: "/repos/\(name)",
        tabs: [
            TabContextPayload(
                browser: "chrome",
                window_id: 1,
                tab_id: 2,
                url: "https://example.agent/chat/\(name)",
                title: "Working on \(name)",
                context_snippet: "",
                status: alert ? .needsAttention : .working,
                updated_at_ms: 1
            )
        ],
        has_alert: alert,
        git_branch: "feat/\(name)"
    )
}
