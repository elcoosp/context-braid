// `LoopbackIntegrationTests.swift` — the real-seam test (M90 A1/T2):
// `PosixSocketTransport` speaks the actual AF_UNIX byte stream to a real
// in-process socket server that implements the daemon's side of the
// contract (line-delimited JSON envelopes, ADR 0003). This is the strongest
// evidence CI can run for "the client connects to the daemon" without a
// live daemon binary, and the M90 A3 cold-start proxy runs against it.

import BraidClient
import Foundation
import XCTest

/// A minimal real AF_UNIX server: accepts one connection at a time and
/// answers `session.open` / `dashboard.get` / `dashboard.subscribe` with
/// the canonical frames. POSIX sockets + GCD, mirroring
/// `crates/braid-daemon`'s framing (`serve_v2`, REQ-041).
final class LoopbackDaemon {
    let path: String
    private var serverFd: Int32 = -1
    private let queue = DispatchQueue(label: "com.contextbraid.braidclient.loopback")
    private var acceptTask: DispatchWorkItem?
    private var buffer = Data()

    init(path: String) {
        self.path = path
    }

    func start() throws {
        try? FileManager.default.removeItem(atPath: path)
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw NSError(domain: "loopback", code: 1)
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8CString)
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            bytes.withUnsafeBufferPointer { buffer in
                memcpy(pointer, buffer.baseAddress!, bytes.count)
            }
        }
        let bound = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockaddrPointer in
                bind(fd, sockaddrPointer, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0 else {
            close(fd)
            throw NSError(domain: "loopback", code: 2)
        }
        guard listen(fd, 4) == 0 else {
            close(fd)
            throw NSError(domain: "loopback", code: 3)
        }
        serverFd = fd
        let work = DispatchWorkItem { [weak self] in
            self?.acceptLoop()
        }
        acceptTask = work
        queue.async(execute: work)
    }

    func stop() {
        acceptTask?.cancel()
        if serverFd >= 0 {
            close(serverFd)
            serverFd = -1
        }
        try? FileManager.default.removeItem(atPath: path)
    }

    /// Accepts connections until cancelled; each connection is served
    /// synchronously: read lines, answer the known methods.
    private func acceptLoop() {
        var buffer = Data()
        while !acceptTask!.isCancelled {
            var clientAddress = sockaddr()
            var length = socklen_t(MemoryLayout<sockaddr>.size)
            let clientFd = accept(serverFd, &clientAddress, &length)
            guard clientFd >= 0 else { return }
            serve(fd: clientFd)
            close(clientFd)
        }
    }

    private func serve(fd: Int32) {
        var chunk = [UInt8](repeating: 0, count: 16_384)
        while true {
            let received = recv(fd, &chunk, chunk.count, 0)
            guard received > 0 else { return }
            buffer.append(contentsOf: chunk[0..<received])
            while let newline = buffer.firstIndex(of: UInt8(ascii: "\n")) {
                let line = buffer[buffer.startIndex..<newline]
                buffer.removeSubrange(buffer.startIndex...newline)
                answer(line: Data(line), fd: fd)
            }
        }
    }

    private func answer(line: Data, fd: Int32) {
        guard
            let object = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
            let id = object["id"] as? String,
            let method = object["method"] as? String
        else { return }
        let result: [String: Any]
        switch method {
        case "session.open":
            result = [
                "protocol": "v2",
                "heartbeat_ms": 15_000,
                "max_frame": 4_194_304,
                "events": ["dashboard.updated"],
                "features": [],
                "daemon_version": "0.5.0-beta.1",
                "server_time_ms": 1,
                "compatibility": ["status": "ok", "degraded_features": [], "reason": "ok"],
            ]
        case "dashboard.get", "dashboard.subscribe":
            result = method == "dashboard.subscribe"
                ? ["subscription_id": "sub-loop", "snapshot": ["projects": []]]
                : ["projects": []]
        default:
            result = [:]
        }
        let reply: [String: Any] = ["v": 2, "id": id, "kind": "response", "result": result]
        guard let data = try? JSONSerialization.data(withJSONObject: reply) else { return }
        var framed = data
        framed.append(UInt8(ascii: "\n"))
        framed.withUnsafeBytes { raw in
            var offset = 0
            while offset < framed.count {
                let sent = write(fd, raw.baseAddress!.advanced(by: offset), framed.count - offset)
                if sent <= 0 { return }
                offset += sent
            }
        }
    }
}

final class LoopbackIntegrationTests: XCTestCase {
    /// The real seam end to end: POSIX socket → framing → envelope routing
    /// → handshake → subscription. Runs the `swift test` leg on macOS CI
    /// (`ci.yml` swift-client job, M90 T3).
    func testClientSpeaksTheRealSocket() async throws {
        let daemon = LoopbackDaemon(path: "/tmp/braid-loopback-\(Int.random(in: 1_000...9_999)).sock")
        try daemon.start()
        defer { daemon.stop() }
        let transport = PosixSocketTransport()
        let client = BraidClient(transport: transport)
        let capabilities = try await client.connect(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: daemon.path, maxAttempts: 3
        )
        XCTAssertEqual(capabilities.protocol, "v2")
        let updates = try await client.subscribeDashboard(includeSnapshot: true)
        var received: [DashboardUpdate] = []
        for await update in updates {
            received.append(update)
            break
        }
        XCTAssertEqual(received.count, 1)
        XCTAssertTrue(received[0].payload.projects.isEmpty)
        await client.close()
    }

    /// M90 A3's CI-measurable proxy: cold start to connected state (socket
    /// open + handshake) must stay under the 400 ms budget; the loopback
    /// daemon adds real syscall latency, the reference-Mac number rides the
    /// completion notes.
    func testColdStartToConnectedStaysUnderBudget() async throws {
        let daemon = LoopbackDaemon(path: "/tmp/braid-budget-\(Int.random(in: 1_000...9_999)).sock")
        try daemon.start()
        defer { daemon.stop() }
        let transport = PosixSocketTransport()
        let client = BraidClient(transport: transport)
        let started = Date()
        _ = try await client.openSession(
            role: .app, component: "app", clientVersion: "0.5.0-beta.1",
            socketPath: daemon.path
        )
        let elapsedMs = UInt64(Date().timeIntervalSince(started) * 1_000)
        XCTAssertLessThan(
            elapsedMs, 400,
            "M90 A3: cold start to connected state < 400 ms (measured \(elapsedMs) ms)"
        )
        await client.close()
    }
}
