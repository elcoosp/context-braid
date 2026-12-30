// `FeedbackDoctorRunner.swift` — the real machine-inspection edge of the
// M126 feedback flow (`docs/milestones/M126.md`).
//
// The doctor stays CLI-side by design (M103's precedent: it inspects the
// machine — run dir, TCC, manifests — not daemon state), so the pane
// spawns the installed `braid` CLI: `doctor --json` for the opt-in
// summary and `doctor --bundle --out <path>` for the consent-gated
// diagnostics bundle. Untrusted output is data (INV-11): the spawn is
// argv-only, the output is bounded at parse time and never interpolated
// into anything. A missing or failing CLI is an honest state
// (`.cliMissing` / `.unavailable`), never a fabricated summary (INV-15).

import Foundation

/// The coded spawn/CLI failures the flow surfaces verbatim.
public enum FeedbackDoctorError: Error, Equatable, Sendable {
    /// The process could not be launched.
    case spawnFailed
    /// The CLI exited nonzero; the payload is the bounded stderr tail.
    case nonZeroExit(Int32, String)
    /// `doctor --bundle` reported success but wrote nothing.
    case bundleNotWritten
    /// The stdout was not UTF-8 text.
    case unreadableOutput

    /// The plain-English sentence the pane renders (the app's strings are
    /// plain English — the Lingui pipeline does not ride the native app).
    public var userMessage: String {
        switch self {
        case .spawnFailed: return "The braid CLI could not be launched."
        case let .nonZeroExit(code, detail):
            let tail = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            return tail.isEmpty
                ? "The braid doctor exited with code \(code)."
                : "The braid doctor exited with code \(code): \(tail)"
        case .bundleNotWritten: return "The doctor reported success but no bundle file was written."
        case .unreadableOutput: return "The braid doctor output was not readable text."
        }
    }
}

/// The runner seam: the real [`BraidDoctorRunner`] spawns the CLI; the
/// tests script it (M24's rule: fakes, not sleeps).
public protocol FeedbackDoctorRunning: Sendable {
    /// Runs `braid doctor --json` and parses the bounded answer.
    func runDoctorJSON() async throws -> DoctorSummary
    /// Runs `braid doctor --bundle --out <path>` and verifies the file.
    func writeBundle(to path: URL) async throws
}

public struct BraidDoctorRunner: FeedbackDoctorRunning {
    /// One doctor run is seconds of local work; a hung CLI is terminated
    /// instead of parking the pane (fakes, not hangs — M24).
    public static let timeoutSeconds: Int = 15

    /// The located `braid` executable.
    public let executable: URL

    public init(executable: URL) {
        self.executable = executable
    }

    /// Locates the installed CLI: the installer layout first (AGENTS.md
    /// §3 — `Application Support/ContextBraid/bin/braid`), then the
    /// conventional Homebrew prefixes. `nil` when no candidate is
    /// executable — the flow answers `.cliMissing` honestly, never a
    /// guessed path (INV-15).
    public static func locate(fileManager: FileManager = .default) -> URL? {
        var candidates: [URL] = []
        if let support = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            candidates.append(support.appendingPathComponent("ContextBraid/bin/braid"))
        }
        candidates.append(URL(fileURLWithPath: "/usr/local/bin/braid"))
        candidates.append(URL(fileURLWithPath: "/opt/homebrew/bin/braid"))
        return candidates.first { candidate in
            fileManager.isExecutableFile(atPath: candidate.path)
        }
    }

    public func runDoctorJSON() async throws -> DoctorSummary {
        let raw = try await Self.run(arguments: ["doctor", "--json"], executable: executable)
        return try DoctorSummary.parse(raw)
    }

    public func writeBundle(to path: URL) async throws {
        try await Self.run(
            arguments: ["doctor", "--bundle", "--out", path.path],
            executable: executable
        )
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path.path, isDirectory: &isDirectory),
            !isDirectory.boolValue
        else {
            throw FeedbackDoctorError.bundleNotWritten
        }
    }

    /// One bounded argv spawn: the pipes drain concurrently with
    /// `waitUntilExit` (a chatty CLI cannot deadlock the join), the
    /// watchdog terminates a hung run, and a nonzero exit carries the
    /// bounded stderr tail. The full output is bounded at parse time
    /// (`DoctorSummary.maxInputBytes`, INV-10) — the M103 parser's
    /// discipline.
    static func run(arguments: [String], executable: URL) async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let process = Process()
                process.executableURL = executable
                process.arguments = arguments
                process.standardInput = FileHandle.nullDevice
                let outputPipe = Pipe()
                let errorPipe = Pipe()
                process.standardOutput = outputPipe
                process.standardError = errorPipe
                do {
                    try process.run()
                } catch {
                    continuation.resume(throwing: FeedbackDoctorError.spawnFailed)
                    return
                }
                let watchdog = DispatchWorkItem {
                    if process.isRunning { process.terminate() }
                }
                DispatchQueue.global(qos: .utility).asyncAfter(
                    deadline: .now() + .seconds(Self.timeoutSeconds), execute: watchdog
                )
                let lock = NSLock()
                var outputData = Data()
                var stderrText = ""
                let readers = DispatchGroup()
                readers.enter()
                DispatchQueue.global(qos: .userInitiated).async {
                    defer { readers.leave() }
                    let data = outputPipe.fileHandleForReading.readDataToEndOfFile()
                    lock.lock()
                    outputData = data
                    lock.unlock()
                }
                readers.enter()
                DispatchQueue.global(qos: .userInitiated).async {
                    defer { readers.leave() }
                    let data = errorPipe.fileHandleForReading.readDataToEndOfFile()
                    let text = String(data: data, encoding: .utf8) ?? ""
                    lock.lock()
                    stderrText = text
                    lock.unlock()
                }
                process.waitUntilExit()
                readers.wait()
                watchdog.cancel()
                let status = process.terminationStatus
                if status != 0 {
                    lock.lock()
                    let tail = stderrText
                    lock.unlock()
                    continuation.resume(
                        throwing: FeedbackDoctorError.nonZeroExit(status, String(tail.suffix(2_000)))
                    )
                    return
                }
                lock.lock()
                let output = outputData
                lock.unlock()
                guard let text = String(data: output, encoding: .utf8) else {
                    continuation.resume(throwing: FeedbackDoctorError.unreadableOutput)
                    return
                }
                continuation.resume(returning: text)
            }
        }
    }
}
