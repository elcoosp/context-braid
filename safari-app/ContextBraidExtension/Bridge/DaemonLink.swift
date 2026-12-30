//
//  DaemonLink.swift
//  ContextBraid Extension
//
//  M48 T1 (`docs/milestones/M48.md`) — the App Group + UDS bridge. The
//  sandboxed extension process cannot see the daemon's private run dir
//  (INV-10), so it resolves the socket through the rendezvous file the
//  daemon publishes into the App Group container
//  (`crates/braid-daemon/src/app_group.rs`, `daemon.endpoint`), then
//  speaks the unchanged braid-host framing: newline-delimited v2
//  envelopes over an `AF_UNIX` stream socket (ADR 0003).
//
//  Per-connection shape: hello → request → reply. `sendNativeMessage` is
//  one-shot, the handler process can be torn down at any moment and the
//  extension has no long-lived push channel — so each request carries its
//  own handshake and the honest error mapping (never a fabricated ack,
//  H-062 / INV-15).
//

import Foundation

/// The endpoint record `daemon.endpoint` holds (the decoding twin of
/// `braid_daemon::app_group::GroupEndpoint`).
struct GroupEndpoint: Equatable {
    let socketPath: String
    let protocolName: String
    let daemonVersion: String

    static func decode(_ data: Data) -> GroupEndpoint? {
        guard
            let object = try? JSONSerialization.jsonObject(with: data),
            let dict = object as? [String: Any],
            let socketPath = dict["socket_path"] as? String,
            let protocolName = dict["protocol"] as? String,
            let daemonVersion = dict["daemon_version"] as? String
        else { return nil }
        return GroupEndpoint(socketPath: socketPath, protocolName: protocolName, daemonVersion: daemonVersion)
    }
}

/// One request's full round trip through the daemon, in lines.
struct DaemonExchange: Equatable {
    let helloReply: HelloOutcome
    let replyLine: String
}

/// The UDS transport. The endpoint source is injectable so the XCTest
/// suite drives the exact production path over a temp directory (M24:
/// deterministic tests, no sleeps — the deadline is a `poll(2)` timeout).
final class DaemonLink {

    /// The default rendezvous reader: the App Group container the app
    /// family shares (`group.com.contextbraid`, ADR 0020).
    static let appGroupID = "group.com.contextbraid"

    /// `crates/braid-daemon/src/app_group.rs` `ENDPOINT_FILE_NAME`.
    static let endpointFileName = "daemon.endpoint"

    private let endpointSource: () -> Result<GroupEndpoint, LinkError>
    private let timeoutMs: Int32

    /// - Parameters:
    ///   - endpointSource: reads the rendezvous (production: the App Group
    ///     container; tests: a temp directory).
    ///   - timeoutMs: the per-socket-operation deadline, mirroring the
    ///     worker's `AckLink` `ackTimeoutMs` (8 s).
    init(
        endpointSource: @escaping () -> Result<GroupEndpoint, LinkError>,
        timeoutMs: Int32 = 8_000
    ) {
        self.endpointSource = endpointSource
        self.timeoutMs = timeoutMs
    }

    /// The production link: reads `daemon.endpoint` out of the shared
    /// container. A missing/unreadable endpoint is the honest
    /// `E1005`-shaped failure — "no daemon advertised here" (INV-15),
    /// never a guessed socket path.
    static func production() -> DaemonLink {
        DaemonLink(endpointSource: { readAppGroupEndpoint() })
    }

    /// Reads the rendezvous from the App Group container.
    static func readAppGroupEndpoint() -> Result<GroupEndpoint, LinkError> {
        guard
            let container = FileManager.default.containerURL(
                forSecurityApplicationGroupIdentifier: appGroupID
            )
        else {
            return .failure(.io("the app group container \(appGroupID) is unavailable"))
        }
        let path = container.appendingPathComponent(endpointFileName).path
        guard let data = FileManager.default.contents(atPath: path) else {
            return .failure(.io("no daemon.endpoint published in the app group container"))
        }
        guard let endpoint = GroupEndpoint.decode(data) else {
            return .failure(.io("daemon.endpoint is not a decodable GroupEndpoint"))
        }
        return .success(endpoint)
    }

    /// One full request round trip: resolve → connect → hello → wrapped
    /// request → reply (skipping event envelopes, INV-14).
    func exchange(hello: String, requestLine: String, requestId: String) -> Result<DaemonExchange, LinkError> {
        let endpoint: GroupEndpoint
        switch endpointSource() {
        case .success(let resolved): endpoint = resolved
        case .failure(let error): return .failure(error)
        }
        guard endpoint.protocolName == "v2" else {
            return .failure(.malformedReply(detail: "daemon.endpoint advertises \(endpoint.protocolName), the bridge speaks v2 only"))
        }

        var stream = DaemonSocket()
        do {
            try stream.connect(path: endpoint.socketPath, timeoutMs: timeoutMs)
            defer { stream.close() }

            try stream.writeLine(hello + "\n", timeoutMs: timeoutMs)
            let helloLine = try readReplyLine(&stream, requestId: "host-hello")
            let outcome: HelloOutcome
            switch EnvelopeBridge.parseHelloReply(helloLine) {
            case .success(let parsed): outcome = parsed
            case .failure(let error): return .failure(error)
            }

            try stream.writeLine(requestLine + "\n", timeoutMs: timeoutMs)
            let replyLine = try readReplyLine(&stream, requestId: requestId)
            return .success(DaemonExchange(helloReply: outcome, replyLine: replyLine))
        } catch let error as LinkError {
            return .failure(error)
        } catch {
            return .failure(.io("\(error)"))
        }
    }

    /// Reads the next non-event envelope line for `requestId` (events
    /// fall through — commands ride the push subscription on the long-
    /// lived clients; the container only forwards replies, INV-14).
    private func readReplyLine(_ stream: inout DaemonSocket, requestId: String) throws -> String {
        var deadline = monotonicMs() + Int64(timeoutMs)
        while true {
            let remaining = deadline - monotonicMs()
            if remaining <= 0 {
                throw LinkError.io("timeout waiting for the reply to \(requestId)")
            }
            guard let line = try stream.readLine(timeoutMs: Int32(clamping: remaining)) else {
                throw LinkError.io("the daemon closed the connection before replying")
            }
            if EnvelopeBridge.isEventLine(line) { continue }
            return line
        }
    }
}

/// A minimal blocking `AF_UNIX` stream client with poll-deadline I/O.
/// POSIX sockets are the transport the container actually has; Network
/// framework's UDS endpoint would add nothing but indirection here.
struct DaemonSocket {

    private var fd: Int32 = -1

    /// Connects to the Unix socket at `path` with a connect deadline.
    mutating func connect(path: String, timeoutMs: Int32) throws {
        let result = path.withCString { cPath -> Int32 in
            guard strlen(cPath) <= 103 else {
                // sockaddr_un.sun_path cap: the run dir keeps the path well
                // under it; a longer path is an honest configuration error.
                return -2
            }
            let sock = socket(AF_UNIX, SOCK_STREAM, 0)
            if sock < 0 { return -2 }
            var noSigPipe: Int32 = 1
            setsockopt(
                sock, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe,
                socklen_t(MemoryLayout<Int32>.size)
            )
            var addr = sockaddr_un()
            addr.sun_family = sa_family_t(AF_UNIX)
            withUnsafeMutableBytes(of: &addr.sun_path) { dest in
                strncpy(dest.baseAddress!.assumingMemoryBound(to: CChar.self), cPath, 103)
            }
            let connected = withUnsafePointer(to: &addr) { pointer in
                pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    Darwin.connect(sock, sa, socklen_t(MemoryLayout<sockaddr_un>.size))
                }
            }
            if connected == 0 {
                return sock
            }
            Darwin.close(sock)
            return -2
        }
        fd = result
        guard fd >= 0 else {
            throw LinkError.io("connect to \(path) failed")
        }
        // The daemon's socket is 0600 to our uid (H-003); a poll-timeout
        // guard keeps a wedged accept queue from hanging the handler.
        try awaitWritable(timeoutMs: timeoutMs)
    }

    /// Writes the whole line; short writes loop, failures are honest.
    mutating func writeLine(_ line: String, timeoutMs: Int32) throws {
        let bytes = Array(line.utf8)
        var offset = 0
        while offset < bytes.count {
            let written = bytes.withUnsafeBufferPointer { buffer -> Int in
                let start = buffer.baseAddress! + offset
                return write(fd, start, bytes.count - offset)
            }
            if written <= 0 {
                if errno == EINTR { continue }
                throw LinkError.io("write failed: errno \(errno)")
            }
            offset += written
            try awaitWritable(timeoutMs: timeoutMs)
        }
    }

    /// Reads one newline-terminated line. Returns `nil` on clean EOF at a
    /// frame boundary; a mid-frame EOF is an honest I/O error.
    mutating func readLine(timeoutMs: Int32) throws -> String? {
        var line = ""
        var byte: UInt8 = 0
        while true {
            let available = readableWithin(timeoutMs: timeoutMs)
            if available == 0 {
                throw LinkError.io("read timed out")
            }
            let count = read(fd, &byte, 1)
            if count == 0 {
                if line.isEmpty { return nil }
                throw LinkError.io("the daemon closed the connection mid-frame")
            }
            if count < 0 {
                if errno == EINTR { continue }
                throw LinkError.io("read failed: errno \(errno)")
            }
            if byte == UInt8(ascii: "\n") { return line }
            line.unicodeScalars.append(UnicodeScalar(byte))
        }
    }

    mutating func close() {
        if fd >= 0 {
            Darwin.close(fd)
            fd = -1
        }
    }

    private func awaitWritable(timeoutMs: Int32) throws {
        if pollWritable(timeoutMs: timeoutMs) == 0 {
            throw LinkError.io("write timed out")
        }
    }

    private func readableWithin(timeoutMs: Int32) -> Int {
        pollReadable(timeoutMs: timeoutMs) ? 1 : 0
    }

    private func pollWritable(timeoutMs: Int32) -> Int32 {
        pollWith(events: Int32(POLLOUT), timeoutMs: timeoutMs)
    }

    private func pollReadable(timeoutMs: Int32) -> Bool {
        pollWith(events: Int32(POLLIN), timeoutMs: timeoutMs) > 0
    }

    private func pollWith(events: Int32, timeoutMs: Int32) -> Int32 {
        var fds = pollfd(fd: fd, events: Int16(events), revents: 0)
        let result = Darwin.poll(&fds, 1, timeoutMs)
        if result < 0 && errno == EINTR {
            return pollWith(events: events, timeoutMs: timeoutMs)
        }
        return result
    }
}

/// Monotonic milliseconds for the reply deadline (testable, no wall clock).
func monotonicMs() -> Int64 {
    var ts = timespec()
    clock_gettime(CLOCK_MONOTONIC, &ts)
    return Int64(ts.tv_sec) * 1_000 + Int64(ts.tv_nsec) / 1_000_000
}
