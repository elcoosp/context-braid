//
//  EnvelopeBridgeTests.swift
//  ContextBraid ExtensionTests
//
//  M48 T1 (`docs/milestones/M48.md`) — the Swift half of the envelope
//  golden vectors. The same vectors are pinned on the Rust side
//  (`crates/braid-host/src/host_link/envelope.rs` `#[cfg(test)]`); the
//  two sides must stay in lockstep because the wire catalogue has no
//  shared type (M51 T1's deliberate decision).
//
//  The transport test is real: a listening AF_UNIX socket in a temp
//  directory, a real `daemon.endpoint` rendezvous file, the production
//  `DaemonLink` path (M24: deterministic, no sleeps — deadlines are
//  poll timeouts).
//

import XCTest

final class EnvelopeBridgeTests: XCTestCase {

    // MARK: Hello (M51 T1)

    /// `envelope.rs` `hello_envelope_declares_host_identity`.
    func testHelloDeclaresHostIdentity() throws {
        let hello = EnvelopeBridge.hello(clientVersion: "0.5.0-beta.1")
        let data = try XCTUnwrap(hello.data(using: .utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(value["v"] as? Int, 2)
        XCTAssertEqual(value["kind"] as? String, "request")
        XCTAssertEqual(value["method"] as? String, "session.open")
        let params = try XCTUnwrap(value["params"] as? [String: Any])
        XCTAssertEqual(params["component"] as? String, "host", "M23 T1: the container declares the `host` component")
        XCTAssertEqual(params["role"] as? String, "extension")
        let accept = try XCTUnwrap(params["accept"] as? [String])
        XCTAssertTrue(accept.contains("v2"))
        XCTAssertTrue(accept.contains("v1-shim"))
        XCTAssertEqual(params["protocol_min"] as? String, "v1")
        XCTAssertEqual(params["protocol_max"] as? String, "v2")
    }

    /// `envelope.rs` `parse_hello_reply_maps_error_envelopes_to_daemon_refused`.
    func testParseHelloReplyMapsErrorEnvelopesToDaemonRefused() {
        let refusal = #"{"v":2,"id":"host-hello","kind":"error","error":{"code":2004,"message":"client requires protocol v3"}}"#
        if case .failure(let error) = EnvelopeBridge.parseHelloReply(refusal) {
            XCTAssertEqual(error.code, 2004)
        } else {
            XCTFail("expected DaemonRefused")
        }
    }

    func testParseHelloReplyReadsSessionCapabilities() {
        let reply = #"{"v":2,"id":"host-hello","kind":"response","result":{"daemon_version":"0.5.0-beta.1","heartbeat_ms":15000,"max_frame":1048576,"protocol":"v2"}}"#
        if case .success(let outcome) = EnvelopeBridge.parseHelloReply(reply) {
            XCTAssertEqual(outcome.daemonVersion, "0.5.0-beta.1")
            XCTAssertEqual(outcome.heartbeatMs, 15_000)
            XCTAssertEqual(outcome.maxFrame, 1_048_576)
        } else {
            XCTFail("expected capabilities")
        }
    }

    // MARK: Wrap (M51 T1/T2 + M48 T3)

    /// `envelope.rs` `wrap_request_passes_the_idempotency_key_through`.
    func testWrapPassesTheIdempotencyKeyThrough() throws {
        let payload: [String: Any] = [
            "type": "sync_tabs",
            "browser": "safari",
            "id": "m1",
            "idempotency_key": "safari/default",
            "tabs": [[String: Any]](),
        ]
        let line = try XCTUnwrap(EnvelopeBridge.wrap(requestId: "h1", payload: payload).get())
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: line.data(using: .utf8)!) as? [String: Any])
        XCTAssertEqual(value["method"] as? String, "tab.sync")
        let params = try XCTUnwrap(value["params"] as? [String: Any])
        XCTAssertEqual(params["idempotency_key"] as? String, "safari/default", "M51 T2: the batch key rides into tab.sync")
        XCTAssertNil(params["type"], "the v1 tag is stripped")
        XCTAssertNil(params["id"], "the id stays on the envelope")
    }

    /// `envelope.rs` `zip_fetch_maps_the_v2_catalogue_round_trip` (M48 T3).
    func testZipFetchMapsTheCatalogueRoundTrip() throws {
        let payload: [String: Any] = [
            "type": "zip_fetch",
            "url": "https://chat.z.ai/api/v1/files/report.zip",
            "platform_id": "zai",
            "conversation_id": "c7f3b2a9d8e4",
            "artifact_id": "https://chat.z.ai/api/v1/files/report.zip",
            "browser": "safari",
            "profile_id": "default",
        ]
        let line = try XCTUnwrap(EnvelopeBridge.wrap(requestId: "cb-1-abc", payload: payload).get())
        let envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: line.data(using: .utf8)!) as? [String: Any])
        XCTAssertEqual(envelope["method"] as? String, "artifact.zip_fetch")
        let params = try XCTUnwrap(envelope["params"] as? [String: Any])
        XCTAssertEqual(params["platform_id"] as? String, "zai", "the allow-list key rides through untouched")
        XCTAssertNil(params["type"])

        // The receipt result unwraps into an honest ack (INV-15).
        let daemonReply = #"{"v":2,"id":"daemon-1","kind":"response","result":{"accepted":true,"receipt":{"path":"/Downloads/zai--1--abc.zip","sha256":"aa","bytes":8,"already_present":false}}}"#
        let unwrapped = try XCTUnwrap(EnvelopeBridge.unwrap(requestId: "cb-1-abc", replyLine: daemonReply))
        XCTAssertEqual(unwrapped["type"] as? String, "ack")
        XCTAssertEqual(unwrapped["id"] as? String, "cb-1-abc")
        XCTAssertEqual((unwrapped["accepted"] as? NSNumber)?.boolValue, true)
        XCTAssertNotNil(unwrapped["receipt"], "the receipt rides the ack for the awaiting capture")

        // A decline unwraps just as honestly (INV-15): reason on the ack.
        let declined = #"{"v":2,"id":"daemon-2","kind":"response","result":{"accepted":false,"declined":"host_not_allowed"}}"#
        let honest = try XCTUnwrap(EnvelopeBridge.unwrap(requestId: "cb-2", replyLine: declined))
        XCTAssertEqual((honest["accepted"] as? NSNumber)?.boolValue, false)
        XCTAssertEqual(honest["declined"] as? String, "host_not_allowed")
    }

    /// `envelope.rs` `wrap_request_maps_the_popup_actions_to_the_catalogue`.
    func testWrapMapsThePopupActionsToTheCatalogue() throws {
        let pin = try EnvelopeBridge.wrap(requestId: "h9", payload: ["type": "repo_add", "path": "/code/parser"]).get()
        let pinEnvelope = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(pin.utf8)) as? [String: Any])
        XCTAssertEqual(pinEnvelope["method"] as? String, "repo.add")
        let pinParams = try XCTUnwrap(pinEnvelope["params"] as? [String: Any])
        XCTAssertEqual(pinParams["path"] as? String, "/code/parser")

        let toggle = try EnvelopeBridge.wrap(requestId: "h10", payload: ["type": "update_config", "auto_download_zip": false]).get()
        let toggleEnvelope = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(toggle.utf8)) as? [String: Any])
        XCTAssertEqual(toggleEnvelope["method"] as? String, "config.set")
        let toggleParams = try XCTUnwrap(toggleEnvelope["params"] as? [String: Any])
        XCTAssertEqual(toggleParams["auto_download_zip"] as? Bool, false)
    }

    /// An unknown type is the honest E3002 (M51 A2).
    func testUnknownTypeIsUnsupportedLocally() {
        if case .failure(let error) = EnvelopeBridge.wrap(requestId: "x", payload: ["type": "subscribe_host"]) {
            XCTAssertEqual(error.code, 3002)
        } else {
            XCTFail("expected UnsupportedType")
        }
    }

    // MARK: Unwrap (M51 T2)

    /// `envelope.rs` `unwrap_reply_skips_events_and_stamps_the_request_id`.
    func testUnwrapSkipsEventsAndStampsTheRequestId() throws {
        let heartbeat = #"{"v":2,"id":"e0","kind":"event","event":"session.heartbeat","data":{"uptime_ms":1}}"#
        XCTAssertNil(EnvelopeBridge.unwrap(requestId: "m1", replyLine: heartbeat), "events are skipped")

        let response = #"{"v":2,"id":"h1","kind":"response","result":{"accepted":1}}"#
        let unwrapped = try XCTUnwrap(EnvelopeBridge.unwrap(requestId: "m7", replyLine: response))
        XCTAssertEqual(unwrapped["type"] as? String, "ack")
        XCTAssertEqual(unwrapped["id"] as? String, "m7")
        XCTAssertTrue(EnvelopeBridge.isIdempotent(["type": "sync_tabs"]))
        XCTAssertFalse(EnvelopeBridge.isIdempotent(["type": "get_dashboard"]))
    }

    /// The outage reply is an honest error (H-062), never a fake ack.
    func testUnreachableReplyIsAnHonestError() throws {
        let reply = EnvelopeBridge.unreachableReply(requestId: "cb-9", queued: false)
        XCTAssertEqual(reply["type"] as? String, "error")
        XCTAssertEqual(reply["id"] as? String, "cb-9")
        XCTAssertEqual(reply["code"] as? Int, 1000)
    }

    // MARK: Transport (the real seam)

    /// The rendezvous → AF_UNIX → newline-framed envelope round trip,
    /// driven through the production `DaemonLink` path: a temp "group
    /// container" holds a real `daemon.endpoint`, the socket is a real
    /// listening socket served by a test daemon echoing the M7
    /// conformance shapes.
    func testDaemonLinkExchangesThroughTheRendezvousAndSocket() throws {
        let container = URL(fileURLWithPath: "/tmp/braid-m48-tests-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: container) }

        let socketPath = container.appendingPathComponent("braid.sock").path
        let endpoint = #"{"socket_path":"\#(socketPath)","protocol":"v2","daemon_version":"0.5.0-beta.1"}"#
        try endpoint.data(using: .utf8)!.write(to: container.appendingPathComponent(DaemonLink.endpointFileName))

        // The test daemon: one hello reply, one reply for the wrapped
        // request — the same shapes the M7 conformance suite pins.
        let server = try TestSocketServer(path: socketPath)
        server.enqueue(
            #"{"v":2,"id":"host-hello","kind":"response","result":{"daemon_version":"0.5.0-beta.1","heartbeat_ms":15000,"max_frame":1048576}}"#
        )
        server.enqueue(
            #"{"v":2,"id":"cb-1","kind":"event","event":"session.heartbeat","data":{}}"# + "\n" +
            #"{"v":2,"id":"cb-1","kind":"response","result":{"accepted":true,"receipt":{"path":"/tmp/x.zip","sha256":"aa","bytes":1,"already_present":false}}}"#
        )
        try server.acceptInBackground()

        let link = DaemonLink(endpointSource: {
            let data = try? Data(contentsOf: container.appendingPathComponent(DaemonLink.endpointFileName))
            guard let data, let endpoint = GroupEndpoint.decode(data) else {
                return .failure(.io("no rendezvous"))
            }
            return .success(endpoint)
        })
        let hello = EnvelopeBridge.hello(clientVersion: "0.5.0-beta.1")
        let request = try XCTUnwrap(
            EnvelopeBridge.wrap(
                requestId: "cb-1",
                payload: ["type": "zip_fetch", "url": "https://chat.z.ai/f.zip", "platform_id": "zai"]
            ).get()
        )
        let exchange = try XCTUnwrap(link.exchange(hello: hello, requestLine: request, requestId: "cb-1").get())
        XCTAssertEqual(exchange.helloReply.daemonVersion, "0.5.0-beta.1")

        // The event line was skipped (INV-14); the unwrap yields the ack.
        let reply = try XCTUnwrap(EnvelopeBridge.unwrap(requestId: "cb-1", replyLine: exchange.replyLine))
        XCTAssertEqual(reply["type"] as? String, "ack")
        XCTAssertEqual(reply["id"] as? String, "cb-1")

        server.stop()
    }

    /// A missing rendezvous is the honest E1005, never a guessed socket.
    func testMissingRendezvousIsAnHonestIoError() {
        let link = DaemonLink(endpointSource: { .failure(.io("no daemon.endpoint published in the app group container")) })
        if case .failure(let error) = link.exchange(hello: "{}", requestLine: "{}", requestId: "x") {
            XCTAssertEqual(error.code, 1005)
        } else {
            XCTFail("expected Io")
        }
    }
}

/// A minimal AF_UNIX test daemon: accept one connection, then serve the
/// queued reply lines with newline framing (one line per `.enqueue`).
final class TestSocketServer {

    private let path: String
    private var serverFD: Int32 = -1
    private let queue = DispatchQueue(label: "braid-m48-test-server")
    private var replies: [String] = []

    init(path: String) throws {
        self.path = path
        try? FileManager.default.removeItem(atPath: path)
        serverFD = socket(AF_UNIX, SOCK_STREAM, 0)
        guard serverFD >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        var noSigPipe: Int32 = 1
        setsockopt(
            serverFD, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe,
            socklen_t(MemoryLayout<Int32>.size)
        )
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count <= 103 else { throw POSIXError(.EIO) }
        withUnsafeMutableBytes(of: &addr.sun_path) { dest in
            bytes.copyBytes(to: dest.assumingMemoryBound(to: UInt8.self), count: bytes.count)
            dest[bytes.count] = 0
        }
        let bound = withUnsafePointer(to: &addr) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                bind(serverFD, sa, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        guard listen(serverFD, 1) == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
    }

    func enqueue(_ line: String) {
        queue.sync { replies.append(line) }
    }

    /// Accepts on a background queue and serves every queued reply as one
    /// framed line; done before the client's poll deadline expires.
    func acceptInBackground() throws {
        let fd = serverFD
        let lines = queue.sync { replies }
        DispatchQueue.global().async {
            let client = accept(fd, nil, nil)
            guard client >= 0 else { return }
            var noSigPipe: Int32 = 1
            setsockopt(
                client, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe,
                socklen_t(MemoryLayout<Int32>.size)
            )
            for line in lines {
                var scratch = [UInt8](repeating: 0, count: 4096)
                _ = Darwin.read(client, &scratch, scratch.count)
                var payload = line.utf8.map { UInt8($0) } + [UInt8(ascii: "\n")]
                var sent = 0
                while sent < payload.count {
                    let written = payload.withUnsafeBufferPointer { buffer in
                        write(client, buffer.baseAddress! + sent, payload.count - sent)
                    }
                    if written <= 0 { break }
                    sent += written
                }
            }
            close(client)
        }
    }

    func stop() {
        if serverFD >= 0 {
            close(serverFD)
            serverFD = -1
        }
        try? FileManager.default.removeItem(atPath: path)
    }
}
