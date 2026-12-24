// `Transport.swift` — the testable transport seam and its real
// AF_UNIX implementation (M90 T2, `docs/milestones/M90.md`: "the UDS client
// with … a testable transport protocol").
//
// The client speaks protocol v2's line-delimited JSON framing (ADR 0003,
// REQ-041): every frame is one `Envelope` JSON object followed by a single
// `\n`. `BraidTransport` is the seam the golden and reconnect tests script;
// `PosixSocketTransport` is the real socket the app ships with.

import Foundation

#if canImport(Darwin)
import Darwin
/// The POSIX socket shims (M118 repair: the Linux leg of the client —
/// CI's AF_UNIX loopback — needs the module-qualified globals; the
/// class's own `close`/`connect` methods shadow the bare glibc names).
private typealias BraidSocketDomain = Int32
private let braidSocketStream: Int32 = SOCK_STREAM
private func braidClose(_ fd: Int32) -> Int32 { Darwin.close(fd) }
private func braidConnect(
    _ fd: Int32, _ addr: UnsafePointer<sockaddr>, _ len: socklen_t
) -> Int32 { Darwin.connect(fd, addr, len) }
#elseif canImport(Glibc)
import Glibc
private typealias BraidSocketDomain = Int32
private let braidSocketStream: Int32 = Int32(SOCK_STREAM.rawValue)
private func braidClose(_ fd: Int32) -> Int32 { Glibc.close(fd) }
private func braidConnect(
    _ fd: Int32, _ addr: UnsafePointer<sockaddr>, _ len: socklen_t
) -> Int32 { Glibc.connect(fd, addr, len) }
#endif

/// One line-delimited JSON connection to the daemon.
///
/// Implementations own the byte stream; the client owns the envelope
/// routing on top. All methods are async so a blocking POSIX
/// implementation can run off the caller's thread (INV-01's client-side
/// twin: nothing blocks the Swift concurrency pool).
public protocol BraidTransport: AnyObject, Sendable {
    /// Opens the connection. Throws when the socket cannot be reached.
    func connect(path: String) async throws

    /// Sends one already-framed line (bytes including the trailing `\n`).
    func send(_ data: Data) async throws

    /// The received lines (without the trailing `\n`). The stream finishes
    /// when the connection closes; subscribe before or after `connect`.
    func lines() -> AsyncStream<Data>

    /// Closes the connection; `lines()` finishes afterwards.
    func close() async
}

/// The real transport: an `AF_UNIX` stream socket drained by a
/// readability dispatch source on a dedicated queue, so reads never block
/// the caller's thread.
public final class PosixSocketTransport: BraidTransport, @unchecked Sendable {
    /// Guards the socket state; every fd touch happens under it.
    private let stateQueue = DispatchQueue(label: "com.contextbraid.braidclient.state")
    private let readQueue = DispatchQueue(
        label: "com.contextbraid.braidclient.read", qos: .userInitiated
    )
    private var fileDescriptor: Int32 = -1
    private var readSource: DispatchSourceRead?
    private var buffer = Data()
    private var stream: AsyncStream<Data>?
    private var continuation: AsyncStream<Data>.Continuation?

    public init() {}

    public func connect(path: String) async throws {
        let fd = try Self.openSocket(path: path)
        // Reuse the stream a `lines()` subscriber already holds when there
        // is one; otherwise create the pair this connection feeds.
        stateQueue.sync {
            if stream == nil || continuation == nil {
                let pair = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .unbounded)
                self.stream = pair.stream
                self.continuation = pair.continuation
            }
        }
        let resumedSource: DispatchSourceRead? = stateQueue.sync {
            guard fileDescriptor < 0 else {
                // Already connected (a second open wins nothing): drop the
                // duplicate fd and keep the first connection.
                braidClose(fd)
                return nil
            }
            fileDescriptor = fd
            buffer = Data()
            let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: readQueue)
            source.setEventHandler { [weak self] in
                self?.drainAvailableBytes(fd: fd)
            }
            // The cancel handler owns the fd close so `recv` can never race
            // a closed (and potentially reused) descriptor.
            source.setCancelHandler { [weak self] in
                braidClose(fd)
                self?.finishStream()
            }
            readSource = source
            return source
        }
        resumedSource?.resume()
    }

    public func send(_ data: Data) async throws {
        let fd = stateQueue.sync { fileDescriptor }
        guard fd >= 0 else {
            throw BraidClientError.transport("the socket is not open")
        }
        var offset = 0
        while offset < data.count {
            let sent = data.withUnsafeBytes { raw -> Int in
                guard let base = raw.baseAddress else { return -1 }
                return write(fd, base + offset, data.count - offset)
            }
            if sent < 0 {
                if errno == EINTR { continue }
                throw BraidClientError.transport("write failed: errno \(errno)")
            }
            offset += sent
        }
    }

    public func lines() -> AsyncStream<Data> {
        stateQueue.sync {
            if let stream {
                return stream
            }
            // Subscribe-before-connect: build the stream now and hand the
            // continuation to `connect` when it runs.
            let (stream, continuation) = AsyncStream.makeStream(of: Data.self, bufferingPolicy: .unbounded)
            self.stream = stream
            self.continuation = continuation
            return stream
        }
    }

    public func close() async {
        let source: DispatchSourceRead? = stateQueue.sync {
            guard fileDescriptor >= 0 else { return nil }
            fileDescriptor = -1
            let source = readSource
            readSource = nil
            return source
        }
        source?.cancel()
    }

    /// Opens a blocking `AF_UNIX` stream socket and connects it to `path`.
    private static func openSocket(path: String) throws -> Int32 {
        let fd = socket(AF_UNIX, braidSocketStream, 0)
        guard fd >= 0 else {
            throw BraidClientError.transport("socket() failed: errno \(errno)")
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(path.utf8CString)
        let capacity = MemoryLayout.size(ofValue: address.sun_path)
        guard pathBytes.count <= capacity else {
            braidClose(fd)
            throw BraidClientError.transport("socket path exceeds sockaddr_un capacity")
        }
        withUnsafeMutablePointer(to: &address.sun_path) { pointer in
            pathBytes.withUnsafeBufferPointer { bytes in
                memcpy(pointer, bytes.baseAddress!, pathBytes.count)
            }
        }
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockaddrPointer in
                braidConnect(fd, sockaddrPointer, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else {
            let failure = errno
            braidClose(fd)
            throw BraidClientError.transport("connect(\(path)) failed: errno \(failure)")
        }
        return fd
    }

    /// Drains whatever the socket currently has buffered, emitting complete
    /// lines (REQ-041: one JSON envelope per `\n`-terminated frame).
    private func drainAvailableBytes(fd: Int32) {
        var chunk = [UInt8](repeating: 0, count: 65_536)
        let received = recv(fd, &chunk, chunk.count, 0)
        if received <= 0 {
            // 0 = peer closed, -1 = transport error: either way the
            // connection is done and the honest signal is a finished stream.
            stateQueue.sync {
                readSource?.cancel()
                readSource = nil
            }
            return
        }
        let pendingLines: [Data] = stateQueue.sync {
            buffer.append(contentsOf: chunk[0..<received])
            var lines: [Data] = []
            while let newline = buffer.firstIndex(of: UInt8(ascii: "\n")) {
                let line = buffer[buffer.startIndex..<newline]
                buffer.removeSubrange(buffer.startIndex...newline)
                if !line.isEmpty {
                    lines.append(Data(line))
                }
            }
            return lines
        }
        stateQueue.sync {
            for line in pendingLines {
                continuation?.yield(line)
            }
        }
    }

    /// Finishes the outbound stream once the read source cancels.
    private func finishStream() {
        stateQueue.sync {
            continuation?.finish()
            continuation = nil
            stream = nil
        }
    }
}
