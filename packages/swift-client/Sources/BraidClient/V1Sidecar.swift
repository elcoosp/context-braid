// `V1Sidecar.swift` — the one-shot legacy v1 wire client (M92 T2/T3,
// `docs/milestones/M92.md`).
//
// The "Pause `ContextBraid`" toggle only rides the v1 `update_config` line:
// the v2 `config.set` params stay schema-frozen (M6/M23 drift gates, the
// M91 note), and §8 of `docs/protocol/v2.md` pins the shim contract —
// the **first line decides** the protocol, so the toggle opens its own
// short-lived connection, sends one catalogued v1 line and reads one
// reply. `braid daemon quit` drives the same seam
// (`crates/braid-cli/src/cli_run.rs` `run_daemon_quit`).
//
// Read-back stays honest (INV-15): the toggle never guesses its outcome —
// the caller refreshes through `config.get`, whose additive `paused` field
// the M92 read side carries (`crates/braid-proto/src/v2.rs`).

import Foundation

/// One catalogued v1 line over a fresh connection (§8 shim). The transport
/// is injected: the production client builds a real `PosixSocketTransport`
/// per toggle; tests script the frames.
public struct V1Sidecar: Sendable {
    /// The transport the sidecar owns for exactly one line (connected,
    /// answered and closed inside [`sendLine`]).
    public let transport: BraidTransport

    public init(transport: BraidTransport) {
        self.transport = transport
    }

    /// Sends one v1 `type`-tagged line and awaits the shim's reply.
    /// Throws when the shim answers an error or the connection dies before
    /// a reply (INV-15: failures surface, never collapse into "ok").
    public func sendLine(_ line: String, socketPath: String) async throws {
        try await transport.connect(path: socketPath)
        do {
            var frame = Data(line.utf8)
            frame.append(UInt8(ascii: "\n"))
            try await transport.send(frame)
            var iterator = transport.lines().makeAsyncIterator()
            guard let reply = await iterator.next() else {
                throw BraidClientError.disconnected
            }
            try Self.validate(reply)
        } catch {
            await transport.close()
            throw error
        }
        await transport.close()
    }

    /// The shim's reply vocabulary: `{"type":"ack"}` (REQ-040) on success,
    /// `{"type":"error","code":…,"message":…}` on a refusal (REQ-010:
    /// unknown types are explicit errors, never silent acks).
    static func validate(_ reply: Data) throws {
        guard
            let object = (try? JSONSerialization.jsonObject(
                with: reply, options: [.fragmentsAllowed]
            )) as? [String: Any]
        else {
            throw BraidClientError.transport("v1 shim answered a non-JSON reply")
        }
        switch object["type"] as? String {
        case "ack":
            return
        case "error":
            let message = (object["message"] as? String) ?? "\(object)"
            throw BraidClientError.transport("v1 shim refused: \(message)")
        default:
            throw BraidClientError.transport("v1 shim answered without an ack: \(reply.count) bytes")
        }
    }
}
