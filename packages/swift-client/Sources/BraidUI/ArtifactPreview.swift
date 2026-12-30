// `ArtifactPreview.swift` — the artifact preview model (M100 T2,
// `docs/milestones/M100.md`: "Quick Look generator for ZIPs (tree +
// safety summary), patches (diff) and context packs").
//
// The pure, testable decision layer the Quick Look preview extension
// (`apps/ContextBraid/ArtifactQL`, the system-level generator the plan
// names) renders: given one artifact file's bytes it produces an honest
// outline — the archive tree with a safety summary that mirrors the
// daemon's M134 inspection vocabulary (the same codes, severities and
// roll-up, so a preview never contradicts the store's report), the
// patch's file/add/delete counts, and the context pack's manifest
// (`PACK.md` + `manifest.json`, the M145 bundle shape).
//
// Everything is bounded (INV-13): a fixed entry cap, a name budget, a
// ratio/total bomb threshold at the daemon's default values, and one
// bounded inflate (≤ 256 KiB) for the pack manifest. Truncated or
// hostile bytes parse to `nil` / a flagged outline — never a crash and
// never a guessed answer (INV-11: untrusted content is data).
//
// The QuickLook interfaces compile in the appex and the CI macOS leg;
// this file is platform-neutral Foundation + Compression.

import Compression
import Foundation

// MARK: - Bounds-checked byte reader

/// A little-endian, bounds-checked reader over one buffer (every read
/// answers `nil` past the end — a truncated record fails the parse
/// honestly instead of trapping).
struct ByteReader {
    let data: [UInt8]
    private(set) var offset: Int

    init(_ data: Data) {
        self.data = [UInt8](data)
        offset = 0
    }

    init?(_ data: Data, at offset: Int) {
        guard offset >= 0 && offset <= data.count else { return nil }
        self.data = [UInt8](data)
        self.offset = offset
    }

    /// Moves to an absolute offset; `false` past the end (the position
    /// is left unchanged).
    mutating func seek(toOffset target: Int) -> Bool {
        guard target >= 0 && target <= data.count else { return false }
        offset = target
        return true
    }

    /// Reads a raw byte block bounded by both the requested length and
    /// the remaining bytes.
    mutating func bytes(_ length: Int, cap: Int) -> [UInt8]? {
        let bounded = min(length, cap)
        guard offset + bounded <= data.count else { return nil }
        let block = Array(data[offset..<(offset + bounded)])
        offset += bounded
        return block
    }

    mutating func uint16() -> UInt16? {
        guard offset + 2 <= data.count else { return nil }
        let value = UInt16(data[offset]) | (UInt16(data[offset + 1]) << 8)
        offset += 2
        return value
    }

    mutating func uint32() -> UInt32? {
        guard offset + 4 <= data.count else { return nil }
        let value = UInt32(data[offset])
            | (UInt32(data[offset + 1]) << 8)
            | (UInt32(data[offset + 2]) << 16)
            | (UInt32(data[offset + 3]) << 24)
        offset += 4
        return value
    }

    /// Reads a UTF-8 entry name, bounded by the name budget (a longer
    /// name decodes from the first `cap` bytes — the finding rides the
    /// classification, the decode never traps).
    mutating func name(_ length: Int, cap: Int) -> String {
        let bounded = min(length, cap)
        guard offset + bounded <= data.count else { return "" }
        let block = Array(data[offset..<(offset + bounded)])
        offset += length
        return String(decoding: block, as: UTF8.self)
    }
}

// MARK: - Bounded inflate (the pack manifest's engine)

enum Inflate {
    /// The manifest inflate cap (the M145 manifest is bounded metadata;
    /// a bigger stream is the honest "unreadable", not a memory risk).
    static let manifestCap = 256 * 1_024

    /// Inflates a raw DEFLATE stream (ZIP method 8) with a hard output
    /// cap. Apple's `COMPRESSION_ZLIB` is the raw deflate stream (no
    /// zlib header) — exactly the ZIP payload shape.
    static func deflate(_ payload: Data, cap: Int) -> Data? {
        guard !payload.isEmpty, cap > 0 else { return nil }
        // Some producers zlib-wrap the entry payload (0x78 header + a
        // 4-byte Adler-32 trailer); COMPRESSION_ZLIB decodes the raw
        // deflate stream inside, so strip the wrapper when present.
        let bytes = [UInt8](payload.prefix(2))
        let isZlib = payload.count > 6 && bytes.count == 2 && bytes[0] == 0x78
            && ((Int(bytes[0]) << 8 | Int(bytes[1])) % 31 == 0)
        let payload = isZlib
            ? payload.subdata(in: 2..<(payload.count - 4))
            : payload
        let chunkSize = 64 * 1_024
        let input = [UInt8](payload)
        let output = UnsafeMutablePointer<UInt8>.allocate(capacity: chunkSize)
        defer { output.deallocate() }
        var produced = Data()
        var stream = compression_stream(
            dst_ptr: output, dst_size: chunkSize, src_ptr: UnsafePointer(output), src_size: 0,
            state: nil
        )
        guard compression_stream_init(&stream, COMPRESSION_STREAM_DECODE, COMPRESSION_ZLIB)
            != COMPRESSION_STATUS_ERROR
        else { return nil }
        defer { compression_stream_destroy(&stream) }

        var status: compression_status = COMPRESSION_STATUS_OK
        input.withUnsafeBufferPointer { (source: UnsafeBufferPointer<UInt8>) in
            guard let base = source.baseAddress else {
                status = COMPRESSION_STATUS_ERROR
                return
            }
            var srcRemaining = input.count
            repeat {
                // Feed what fits; once the source is exhausted the
                // FINALIZE flag tells the decoder the stream ends here.
                let feed = min(srcRemaining, chunkSize)
                let finalize = srcRemaining == 0
                stream.src_size = feed
                stream.src_ptr = base.advanced(by: input.count - srcRemaining)
                var drained = false
                repeat {
                    stream.dst_size = chunkSize
                    stream.dst_ptr = output
                    status = compression_stream_process(
                        &stream,
                        finalize ? Int32(COMPRESSION_STREAM_FINALIZE.rawValue) : 0
                    )
                    if status == COMPRESSION_STATUS_ERROR { return }
                    let emitted = chunkSize - stream.dst_size
                    if emitted > 0 {
                        produced.append(contentsOf: UnsafeBufferPointer(
                            start: output, count: emitted
                        ))
                    }
                    if produced.count > cap {
                        status = COMPRESSION_STATUS_ERROR
                        return
                    }
                    // Drain while the output chunk filled completely.
                    drained = stream.dst_size == 0
                } while drained && status == COMPRESSION_STATUS_OK
                srcRemaining -= feed - stream.src_size
            } while status == COMPRESSION_STATUS_OK
        }
        guard status == COMPRESSION_STATUS_END else { return nil }
        return produced
    }
}

// MARK: - Safety summary (the M134 vocabulary)

/// One preview finding — the same codes, severities and wording the
/// daemon's `ArchiveInspector` emits, so the preview and the store's
/// report agree (INV-15).
public struct ArtifactPreviewFinding: Equatable, Sendable {
    /// The M134 code vocabulary (`zip_slip`, `encrypted`, …).
    public let code: String
    /// The M134 severity (`block` / `warn`).
    public let severity: String
    /// The entry the finding names, when one does.
    public let entry: String?
    /// The bounded detail line.
    public let detail: String

    public init(code: String, severity: String, entry: String?, detail: String) {
        self.code = code
        self.severity = severity
        self.entry = entry
        self.detail = detail
    }
}

/// The rolled-up verdict: any `block` finding blocks, else any `warn`
/// is suspicious, else clean (the daemon's `roll_up`).
public struct ArtifactSafetySummary: Equatable, Sendable {
    /// `clean` / `suspicious` / `blocked` — the M131 wire vocabulary.
    public let verdict: String
    public let findings: [ArtifactPreviewFinding]
    /// True when the entry cap or the byte budget cut the walk short.
    public let truncated: Bool

    public init(verdict: String, findings: [ArtifactPreviewFinding], truncated: Bool) {
        self.verdict = verdict
        self.findings = findings
        self.truncated = truncated
    }

    /// The daemon's roll-up: block > warn > clean.
    public static func rollUp(
        _ findings: [ArtifactPreviewFinding], truncated: Bool
    ) -> ArtifactSafetySummary {
        let verdict: String
        if findings.contains(where: { $0.severity == "block" }) {
            verdict = "blocked"
        } else if findings.contains(where: { $0.severity == "warn" }) {
            verdict = "suspicious"
        } else {
            verdict = "clean"
        }
        return ArtifactSafetySummary(verdict: verdict, findings: findings, truncated: truncated)
    }
}

// MARK: - ZIP outline

/// One central-directory entry (metadata only — no payload is inflated
/// for the tree).
public struct ZipEntryOutline: Equatable, Sendable {
    public let name: String
    public let uncompressedSize: UInt64
    public let compressedSize: UInt64
    public let isDirectory: Bool
    public let isEncrypted: Bool

    public init(
        name: String, uncompressedSize: UInt64, compressedSize: UInt64,
        isDirectory: Bool, isEncrypted: Bool
    ) {
        self.name = name
        self.uncompressedSize = uncompressedSize
        self.compressedSize = compressedSize
        self.isDirectory = isDirectory
        self.isEncrypted = isEncrypted
    }
}

/// The parsed ZIP tree + safety summary (T2's "tree + safety summary").
public struct ZipOutline: Equatable, Sendable {
    /// The preview caps (the daemon's M134 defaults; the walk stops at
    /// the entry cap and flags the truncation honestly).
    public static let maxEntries = 65_536
    public static let maxEntryNameBytes = 1_024
    public static let maxTotalUncompressed: UInt64 = 1_024 * 1_024 * 1_024
    public static let maxRatio: UInt64 = 200
    public static let maxRatioFloor: UInt64 = 4 * 1_024
    /// The EOCD scan never walks more than this much of the file tail.
    public static let maxEOCDScanBytes = 64 * 1_024
    /// The made-by UNIX upper byte (mode bits are meaningful only then).
    public static let madeByUnix: UInt16 = 3

    public let entries: [ZipEntryOutline]
    public let claimedEntries: Int
    public let safety: ArtifactSafetySummary
    /// The M145 bundle shape: `PACK.md` + `manifest.json` at the root.
    public let isContextPack: Bool

    public init(
        entries: [ZipEntryOutline], claimedEntries: Int,
        safety: ArtifactSafetySummary, isContextPack: Bool
    ) {
        self.entries = entries
        self.claimedEntries = claimedEntries
        self.safety = safety
        self.isContextPack = isContextPack
    }

    /// Parses the central directory and classifies every entry. Returns
    /// `nil` when the bytes are not a ZIP (no EOCD in the scanned tail) —
    /// the preview shows the honest "unsupported" state, never a guess.
    public static func parse(_ data: Data) -> ZipOutline? {
        guard let eocd = findEOCD(data) else { return nil }
        var reader = ByteReader(data)
        guard reader.seek(toOffset: Int(eocd.centralDirectoryOffset)) else { return nil }
        let eocdOffset = eocd.eocdOffset
        var names = NameLedger()
        var entries: [ZipEntryOutline] = []
        var findings: [ArtifactPreviewFinding] = []
        var truncated = false
        var totalUncompressed: UInt64 = 0
        let count = Int(eocd.totalEntries)
        while entries.count < count {
            guard reader.offset + 46 <= eocdOffset else {
                truncated = true
                break
            }
            guard let header = parseCentralHeader(&reader) else {
                truncated = true
                break
            }
            guard reader.offset <= eocdOffset else {
                truncated = true
                break
            }
            if entries.count >= Self.maxEntries {
                truncated = true
                break
            }
            let outline = ZipEntryOutline(
                name: header.name,
                uncompressedSize: header.uncompressedSize,
                compressedSize: header.compressedSize,
                isDirectory: header.isDirectory,
                isEncrypted: header.flags & 0x0001 != 0
            )
            entries.append(outline)
            classify(
                header, names: &names, findings: &findings,
                totalUncompressed: &totalUncompressed
            )
        }
        if entries.count < count {
            truncated = true
        }
        let pack = entries.contains { $0.name == "PACK.md" }
            && entries.contains { $0.name == "manifest.json" }
        return ZipOutline(
            entries: entries,
            claimedEntries: count,
            safety: ArtifactSafetySummary.rollUp(findings, truncated: truncated),
            isContextPack: pack
        )
    }

    /// Locates the EOCD record in the bounded file tail.
    static func findEOCD(_ data: Data) -> (
        centralDirectoryOffset: UInt32, totalEntries: UInt16, eocdOffset: Int
    )? {
        let start = max(0, data.count - Self.maxEOCDScanBytes)
        var cursor = data.count - 22
        while cursor >= start {
            var reader = ByteReader(data)
            if reader.seek(toOffset: cursor),
                reader.uint32() == 0x06054b50,
                reader.seek(toOffset: cursor + 10),
                let total = reader.uint16(),
                reader.seek(toOffset: cursor + 16),
                let offset = reader.uint32()
            {
                return (offset, total, cursor)
            }
            cursor -= 1
        }
        return nil
    }

    struct CentralHeader {
        let name: String
        let flags: UInt16
        let method: UInt16
        let madeBy: UInt16
        let mode: UInt32
        let compressedSize: UInt64
        let uncompressedSize: UInt64
        let localOffset: UInt32
        let isDirectory: Bool
    }

    /// Reads one fixed-size central-directory header (bounds-checked).
    static func parseCentralHeader(_ reader: inout ByteReader) -> CentralHeader? {
        guard reader.uint32() == 0x02014b50,
            let madeBy = reader.uint16(),
            let _ = reader.uint16(),
            let flags = reader.uint16(),
            let method = reader.uint16(),
            let _ = reader.uint16(),
            let _ = reader.uint16(),
            let _ = reader.uint32(),
            let compressed = reader.uint32(),
            let uncompressed = reader.uint32(),
            let nameLen = reader.uint16(),
            let _ = reader.uint16(),
            let _ = reader.uint16(),
            let _ = reader.uint16(),
            let _ = reader.uint16(),
            let external = reader.uint32(),
            let localOffset = reader.uint32()
        else { return nil }
        let name = reader.name(Int(nameLen), cap: Self.maxEntryNameBytes)
        let mode = external >> 16
        let isDirectory = name.hasSuffix("/")
            || (madeBy >> 8 == Self.madeByUnix && mode & 0o170_000 == 0o040_000)
        return CentralHeader(
            name: name, flags: flags, method: method, madeBy: madeBy, mode: mode,
            compressedSize: UInt64(compressed), uncompressedSize: UInt64(uncompressed),
            localOffset: localOffset,
            isDirectory: isDirectory
        )
    }

    /// The M134 classification (the same codes, severities and wording —
    /// `crates/braid-store/src/inspection.rs`). Symlink escape and secret
    /// scans need payload reads the preview does not do; symlink entries
    /// surface as the honest warn with the "not verified by the preview"
    /// detail instead of a guessed clean.
    static func classify(
        _ header: CentralHeader,
        names: inout NameLedger,
        findings: inout [ArtifactPreviewFinding],
        totalUncompressed: inout UInt64
    ) {
        let name = String(header.name.prefix(Self.maxEntryNameBytes))
        let normalized = header.name.replacingOccurrences(of: "\\", with: "/")
        let isUnix = header.madeBy >> 8 == Self.madeByUnix

        func push(_ code: String, _ severity: String, _ detail: String) {
            findings.append(ArtifactPreviewFinding(
                code: code, severity: severity, entry: name, detail: detail
            ))
        }

        if header.name.contains("\0") {
            push("zip_slip", "block", "NUL byte in entry name")
        }
        if normalized.split(separator: "/").contains("..") {
            push("zip_slip", "block", "traversal segment in path")
        }
        let bytes = Array(normalized.utf8)
        let driveLetter = bytes.count > 1
            && bytes[0].isAsciiLetter
            && bytes[1] == UInt8(ascii: ":")
        if normalized.hasPrefix("/") || driveLetter {
            push("absolute_path", "block", "absolute path in archive")
        }
        if header.name.count > Self.maxEntryNameBytes {
            push("name_too_long", "warn", "entry name exceeds the name budget")
        }
        if header.flags & 0x0001 != 0 {
            push("encrypted", "warn", "encrypted entry: content cannot be verified")
        }
        if isUnix && header.mode & 0o170_000 == 0o120_000 {
            push("symlink", "warn", "symlink entry: target not verified by the preview")
        }
        // The daemon's device-file set: character and block devices.
        if isUnix && (header.mode & 0o170_000 == 0o020_000 || header.mode & 0o170_000 == 0o060_000) {
            push("device_entry", "block", "device file in archive")
        }
        if !header.isDirectory && isUnix && header.mode & 0o111 != 0 {
            push("executable", "warn", "executable entry")
        }
        let lower = normalized.lowercased()
        if names.seenCaseInsensitive(lower) {
            push("case_duplicate", "warn", "duplicates an existing entry by case")
        }
        if normalized.split(separator: "/").contains(".git")
            || normalized.split(separator: "/").contains(".env")
            || lower == ".env"
        {
            push("hidden_path", "warn", "hidden control path in archive")
        }
        if [".zip", ".gz", ".tgz", ".tar", ".7z", ".rar", ".jar", ".xz"]
            .contains(where: { lower.hasSuffix($0) })
        {
            push("embedded_archive", "warn", "nested archive")
        }
        let expanded = header.uncompressedSize
        let base = header.compressedSize
        let ratioOverflow = base > UInt64.max / Self.maxRatio
        let ratio = ratioOverflow ? UInt64.max : base * Self.maxRatio
        if base > Self.maxRatioFloor && expanded > ratio {
            push("zip_bomb_ratio", "block", "expansion ratio exceeds \(Self.maxRatio)")
        }
        if !header.isDirectory && header.uncompressedSize == 0
            && (header.compressedSize > 0 || header.flags & 0x0008 != 0)
        {
            push(
                "unverified_sizes", "warn",
                "entry claims no payload: expansion caps unverifiable"
            )
        }
        let (sum, overflow) = totalUncompressed.addingReportingOverflow(header.uncompressedSize)
        totalUncompressed = overflow ? UInt64.max : sum
        if overflow || totalUncompressed > Self.maxTotalUncompressed {
            push(
                "zip_bomb_total", "block",
                "total expansion exceeds \(Self.maxTotalUncompressed) bytes"
            )
        }
    }

    /// Reads one entry's payload (bounded): the pack-manifest reader's
    /// engine. `nil` when the method is unsupported, the data-descriptor
    /// bit hides the size, or the result exceeds the cap.
    public static func entryPayload(
        _ data: Data, entryName: String, cap: Int
    ) -> Data? {
        guard let eocd = findEOCD(data) else { return nil }
        var reader = ByteReader(data)
        guard reader.seek(toOffset: Int(eocd.centralDirectoryOffset)) else { return nil }
        var method: UInt16?
        var flags: UInt16?
        var compressedSize: UInt64?
        var localOffset: UInt32?
        for _ in 0..<Int(eocd.totalEntries) {
            guard let header = parseCentralHeader(&reader) else { return nil }
            if header.name == entryName {
                method = header.method
                flags = header.flags
                compressedSize = header.compressedSize
                localOffset = header.localOffset
                break
            }
        }
        guard let method, let flags, let compressedSize, let localOffset else { return nil }
        guard flags & 0x0008 == 0 else { return nil }
        guard compressedSize <= UInt64(cap) else { return nil }
        var local = ByteReader(data)
        guard local.seek(toOffset: Int(localOffset)),
            local.uint32() == 0x04034b50,
            local.seek(toOffset: Int(localOffset) + 26),
            let nameLen = local.uint16(),
            let extraLen = local.uint16()
        else { return nil }
        let dataStart = Int(localOffset) + 30 + Int(nameLen) + Int(extraLen)
        let payloadEnd = dataStart + Int(compressedSize)
        guard payloadEnd <= data.count else { return nil }
        let payload = data.subdata(in: dataStart..<payloadEnd)
        switch method {
        case 0:
            return payload
        case 8:
            return Inflate.deflate(payload, cap: cap)
        default:
            return nil
        }
    }
}

/// Case-duplicate bookkeeping (the M134 `seen_lower` set).
struct NameLedger {
    private var seen: Set<String> = []

    /// Registers the name and answers whether a case-insensitive
    /// duplicate existed before it.
    mutating func seenCaseInsensitive(_ lower: String) -> Bool {
        if seen.contains(lower) {
            return true
        }
        seen.insert(lower)
        return false
    }
}

extension UInt8 {
    /// The ASCII letter test the daemon's drive-letter check uses.
    var isAsciiLetter: Bool {
        (0x41...0x5A).contains(self) || (0x61...0x7A).contains(self)
    }
}

// MARK: - Patch outline

/// The parsed unified diff (T2's patches preview): the files touched,
/// the per-file add/delete counts and the honest truncation flag.
public struct PatchOutline: Equatable, Sendable {
    /// One touched file.
    public struct PatchedFile: Equatable, Sendable {
        public let path: String
        public let added: Int
        public let deleted: Int
        public let isBinary: Bool

        public init(path: String, added: Int, deleted: Int, isBinary: Bool) {
            self.path = path
            self.added = added
            self.deleted = deleted
            self.isBinary = isBinary
        }
    }

    /// The per-file cap (INV-13: the preview never grows with the diff).
    public static let maxFiles = 4_096

    public let files: [PatchedFile]
    public let truncated: Bool

    public init(files: [PatchedFile], truncated: Bool) {
        self.files = files
        self.truncated = truncated
    }

    /// Parses a unified diff. `nil` when the text carries no diff at all
    /// (the preview shows "not a patch" honestly).
    public static func parse(_ text: String) -> PatchOutline? {
        var files: [PatchedFile] = []
        var truncated = false
        var currentPath: String?
        var added = 0
        var deleted = 0
        var binary = false
        var sawAny = false

        func flush() {
            if let path = currentPath {
                if files.count < Self.maxFiles {
                    files.append(PatchedFile(
                        path: path, added: added, deleted: deleted, isBinary: binary
                    ))
                } else {
                    truncated = true
                }
            }
            currentPath = nil
            added = 0
            deleted = 0
            binary = false
        }

        for rawLine in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(rawLine)
            if line.hasPrefix("diff --git ") {
                sawAny = true
                flush()
                currentPath = Self.gitPath(after: "diff --git ", line)
                continue
            }
            if line.hasPrefix("Binary files ") || line.hasPrefix("GIT binary patch") {
                binary = true
                continue
            }
            if line.hasPrefix("--- ") { continue }
            if line.hasPrefix("+++ ") {
                // `+++ b/<path>` names the file when `diff --git` did not.
                if currentPath == nil {
                    sawAny = true
                    currentPath = Self.headerPath(line.dropFirst(4))
                }
                continue
            }
            if line.hasPrefix("@@ ") { continue }
            if line.hasPrefix("+") {
                added += 1
            } else if line.hasPrefix("-") {
                deleted += 1
            }
        }
        flush()
        guard sawAny, !files.isEmpty else { return nil }
        return PatchOutline(files: files, truncated: truncated)
    }

    /// `diff --git a/<path> b/<path>` — take the b-side when present.
    private static func gitPath(after prefix: String, _ line: String) -> String? {
        let rest = line.dropFirst(prefix.count)
        let sides = rest.split(separator: " ")
        guard sides.count == 2 else { return Self.headerPath(rest) }
        return Self.headerPath(sides[1])
    }

    /// Strips the `a/` / `b/` prefix and surrounding quoting.
    private static func headerPath<S: StringProtocol>(_ side: S) -> String {
        var path = String(side).trimmingCharacters(in: .whitespaces)
        if path.hasPrefix("\"") && path.hasSuffix("\"") && path.count >= 2 {
            path = String(path.dropFirst().dropLast())
        }
        if path.hasPrefix("b/") {
            path = String(path.dropFirst(2))
        } else if path.hasPrefix("a/") {
            path = String(path.dropFirst(2))
        }
        return path
    }
}

// MARK: - Context pack outline

/// The M145 context-pack preview: the `manifest.json` the bundle ships
/// (`PACK.md` + `manifest.json` + `files/<path>`, the builder's
/// deterministic layout), decoded down to the fields the preview shows.
public struct ContextPackOutline: Equatable, Sendable {
    /// One included/excluded path row.
    public struct PackPath: Equatable, Sendable {
        public let path: String
        public let detail: String?

        public init(path: String, detail: String?) {
            self.path = path
            self.detail = detail
        }
    }

    /// The included path cap the preview renders (the manifest rows
    /// beyond it surface as `truncated` — INV-13).
    public static let maxPaths = 512

    public let repo: String
    public let estimatedTokens: UInt64
    public let budgetTokens: UInt64?
    public let included: [PackPath]
    public let excluded: [PackPath]
    public let budgetSkipped: UInt64
    public let truncated: Bool

    public init(
        repo: String, estimatedTokens: UInt64, budgetTokens: UInt64?,
        included: [PackPath], excluded: [PackPath], budgetSkipped: UInt64,
        truncated: Bool
    ) {
        self.repo = repo
        self.estimatedTokens = estimatedTokens
        self.budgetTokens = budgetTokens
        self.included = included
        self.excluded = excluded
        self.budgetSkipped = budgetSkipped
        self.truncated = truncated
    }

    /// The manifest DTO — the exact serde shapes the Rust builder writes
    /// (`ExclusionReason` is externally tagged: `{"TooLarge": {...}}`).
    private struct ManifestDTO: Decodable {
        let repo: String
        let budget_tokens: UInt64?
        let estimated_tokens: UInt64?
        let included: [EntryDTO]?
        let excluded: [EntryDTO]?
        let budget_skipped: UInt64?
        let truncated: Bool?

        struct EntryDTO: Decodable {
            let path: String
            let reason: [String: ReasonPayload]?
        }

        struct ReasonPayload: Decodable {
            let pattern: String?
            let rule_id: String?
            let detail: String?
        }
    }

    /// Parses the pack manifest out of the bundle bytes: inflate
    /// `manifest.json` (bounded) and decode. `nil` when the bytes are not
    /// a context pack (the preview's "not a pack" state).
    public static func parse(_ data: Data) -> ContextPackOutline? {
        guard let outline = ZipOutline.parse(data), outline.isContextPack,
            let raw = ZipOutline.entryPayload(
                data, entryName: "manifest.json", cap: Inflate.manifestCap
            )
        else { return nil }
        let manifest: ManifestDTO
        do {
            manifest = try JSONDecoder().decode(ManifestDTO.self, from: raw)
        } catch {
            return nil
        }
        let included = (manifest.included ?? []).map { PackPath(path: $0.path, detail: nil) }
        let excluded = (manifest.excluded ?? []).map { entry -> PackPath in
            // The externally-tagged reason renders as `Kind (payload)` —
            // the same information the daemon's manifest row carries.
            guard let reason = entry.reason, let kind = reason.keys.first else {
                return PackPath(path: entry.path, detail: nil)
            }
            let payload = reason[kind]
            let inner = payload?.pattern ?? payload?.rule_id ?? payload?.detail
            return PackPath(
                path: entry.path,
                detail: inner.map { "\(kind): \(String($0.prefix(80)))" } ?? kind
            )
        }
        let includedTruncated = included.count > Self.maxPaths
        let excludedTruncated = excluded.count > Self.maxPaths
        return ContextPackOutline(
            repo: manifest.repo,
            estimatedTokens: manifest.estimated_tokens ?? 0,
            budgetTokens: manifest.budget_tokens,
            included: Array(included.prefix(Self.maxPaths)),
            excluded: Array(excluded.prefix(Self.maxPaths)),
            budgetSkipped: manifest.budget_skipped ?? 0,
            truncated: includedTruncated || excludedTruncated
                || (manifest.truncated ?? false)
        )
    }
}

// MARK: - The preview entry point

/// The one entry point the Quick Look extension renders: classify the
/// artifact bytes and produce the outline (T2).
public enum ArtifactPreview {
    /// The preview's verdict for one file. `unsupported` answers the
    /// honest "this artifact type has no preview" state.
    public enum Outline: Equatable, Sendable {
        case archive(ZipOutline)
        case patch(PatchOutline)
        case contextPack(ContextPackOutline)
        case unsupported(reason: String)
    }

    /// Detects the shape from the bytes: a ZIP central directory (any
    /// archive — a context pack is a ZIP that answers `isContextPack`
    /// with its manifest), else a unified diff, else unsupported.
    public static func outline(forData data: Data, suggestedName: String?) -> Outline {
        if let zip = ZipOutline.parse(data) {
            if zip.isContextPack, let pack = ContextPackOutline.parse(data) {
                return .contextPack(pack)
            }
            return .archive(zip)
        }
        if let text = String(data: data, encoding: .utf8),
            let patch = PatchOutline.parse(text)
        {
            return .patch(patch)
        }
        let reason = suggestedName.map { "no preview for \($0)" } ?? "unsupported artifact"
        return .unsupported(reason: reason)
    }
}
