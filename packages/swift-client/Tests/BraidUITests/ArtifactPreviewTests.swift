// `ArtifactPreviewTests.swift` — the M100 T2 artifact preview model
// (`docs/milestones/M100.md`). Pinned here, quoting the plan:
// > **T2.** Quick Look generator for ZIPs (tree + safety summary),
// > patches (diff) and context packs; artifact types are wired in once
// > the artifact store (M131) lands.
//
// The fixtures are hand-built real ZIP structures (local headers +
// central directory + EOCD, stored and raw-deflate methods) so the
// parser is exercised against the actual on-disk bytes, and the pack
// manifest rides the exact serde shapes the Rust M145 builder writes.
// The safety classifications mirror the daemon's M134 vocabulary
// (`crates/braid-store/src/inspection.rs`), so a preview never
// contradicts the store's report (INV-15).

import Foundation
import XCTest

@testable import BraidUI

/// Builds real ZIP byte structures for the fixtures (stored method,
/// fixed timestamps — the M145 builder's deterministic discipline).
private enum ZipFixture {
    struct Entry {
        let name: String
        let data: [UInt8]
        let method: UInt16
        let flags: UInt16
        let mode: UInt32

        init(
            _ name: String, _ text: String = "",
            method: UInt16 = 0, flags: UInt16 = 0, mode: UInt32 = 0o100_644
        ) {
            self.name = name
            self.data = Array(text.utf8)
            self.method = method
            self.flags = flags
            self.mode = mode
        }

        init(raw name: String, bytes: [UInt8], method: UInt16 = 0, flags: UInt16 = 0, mode: UInt32 = 0o100_644) {
            self.name = name
            self.data = bytes
            self.method = method
            self.flags = flags
            self.mode = mode
        }
    }

    private static func crc32(_ bytes: [UInt8]) -> UInt32 {
        var crc: UInt32 = 0xFFFF_FFFF
        for byte in bytes {
            crc ^= UInt32(byte)
            for _ in 0..<8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >>= 1
                }
            }
        }
        return ~crc
    }

    private static func localHeader(_ entry: Entry) -> [UInt8] {
        var out: [UInt8] = []
        func le32(_ value: UInt32) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        func le16(_ value: UInt16) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        let name = Array(entry.name.utf8)
        le32(0x0403_4b50)
        le16(20) // version needed
        le16(entry.flags)
        le16(entry.method)
        le16(0) // time
        le16(0x0021) // date (1980-01-01)
        le32(crc32(entry.data))
        le32(UInt32(entry.data.count))
        le32(UInt32(entry.data.count))
        le16(UInt16(name.count))
        le16(0) // extra len
        out.append(contentsOf: name)
        out.append(contentsOf: entry.data)
        return out
    }

    private static func centralHeader(_ entry: Entry, localOffset: UInt32) -> [UInt8] {
        var out: [UInt8] = []
        func le32(_ value: UInt32) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        func le16(_ value: UInt16) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        let name = Array(entry.name.utf8)
        le32(0x0201_4b50)
        le16((3 << 8) | 20) // made by: unix, spec 2.0
        le16(20) // version needed
        le16(entry.flags)
        le16(entry.method)
        le16(0) // time
        le16(0x0021) // date
        le32(crc32(entry.data))
        le32(UInt32(entry.data.count))
        le32(UInt32(entry.data.count))
        le16(UInt16(name.count))
        le16(0) // extra
        le16(0) // comment
        le16(0) // disk
        le16(0) // internal attrs
        le32(entry.mode << 16) // external attrs: the unix mode
        le32(localOffset)
        out.append(contentsOf: name)
        return out
    }

    /// The full archive bytes (local records, central directory, EOCD).
    static func archive(_ entries: [Entry]) -> Data {
        var out: [UInt8] = []
        var central: [UInt8] = []
        var offset: UInt32 = 0
        for entry in entries {
            let local = localHeader(entry)
            out.append(contentsOf: local)
            central.append(contentsOf: centralHeader(entry, localOffset: offset))
            offset += UInt32(local.count)
        }
        let centralOffset = UInt32(out.count)
        out.append(contentsOf: central)
        func le32(_ value: UInt32) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        func le16(_ value: UInt16) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        le32(0x0605_4b50)
        le16(0) // disk
        le16(0) // cd disk
        le16(UInt16(entries.count)) // entries on disk
        le16(UInt16(entries.count)) // entries total
        le32(UInt32(central.count))
        le32(centralOffset)
        le16(0) // comment len
        return Data(out)
    }
}

final class ArtifactPreviewTests: XCTestCase {
    // MARK: T2 — the ZIP tree + safety summary

    /// A plain source archive parses to the honest clean tree.
    func testCleanArchiveParsesWithACleanVerdict() {
        let data = ZipFixture.archive([
            ZipFixture.Entry("src/main.rs", "fn main() {}\n"),
            ZipFixture.Entry("README.md", "# demo\n"),
        ])
        let outline = ArtifactPreview.outline(forData: data, suggestedName: "demo.zip")
        guard case let .archive(zip) = outline else {
            return XCTFail("a ZIP parses to the archive outline: \(outline)")
        }
        XCTAssertEqual(zip.entries.map(\.name), ["src/main.rs", "README.md"])
        XCTAssertEqual(zip.safety.verdict, "clean")
        XCTAssertTrue(zip.safety.findings.isEmpty)
        XCTAssertFalse(zip.safety.truncated)
        XCTAssertFalse(zip.isContextPack)
    }

    /// The tree counts: sizes and directory flags ride the outline.
    func testTreeCarriesSizesAndDirectoryFlags() {
        let data = ZipFixture.archive([
            ZipFixture.Entry("docs/", "", mode: 0o040_755),
            ZipFixture.Entry("docs/readme.md", "hello\n"),
        ])
        guard case let .archive(zip) = ArtifactPreview.outline(
            forData: data, suggestedName: nil
        ) else {
            return XCTFail("the archive parses")
        }
        XCTAssertTrue(zip.entries[0].isDirectory)
        XCTAssertFalse(zip.entries[1].isDirectory)
        XCTAssertEqual(zip.entries[1].uncompressedSize, 6)
    }

    /// `..` traversal and absolute paths block — the daemon's zip-slip
    /// and absolute-path findings at block severity.
    func testZipSlipAndAbsolutePathsBlock() {
        let data = ZipFixture.archive([
            ZipFixture.Entry("../escape.sh", "rm -rf /\n", mode: 0o100_644),
            ZipFixture.Entry("/etc/passwd", "root\n", mode: 0o100_644),
        ])
        guard case let .archive(zip) = ArtifactPreview.outline(
            forData: data, suggestedName: nil
        ) else {
            return XCTFail("the archive parses")
        }
        XCTAssertEqual(zip.safety.verdict, "blocked")
        XCTAssertEqual(
            Set(zip.safety.findings.map(\.code)),
            ["zip_slip", "absolute_path"]
        )
        XCTAssertEqual(zip.safety.findings[0].severity, "block")
    }

    /// Warn-severity classifications: encrypted, executable (unix mode
    /// bits), case duplicates, hidden control paths, nested archives and
    /// symlinks all surface with the daemon's codes.
    func testWarnFindingsMirrorTheM134Vocabulary() {
        let data = ZipFixture.archive([
            ZipFixture.Entry("secret.txt", "", flags: 0x0001),
            ZipFixture.Entry("run.sh", "#!/bin/sh\n", mode: 0o100_755),
            ZipFixture.Entry("README.md", "one\n"),
            ZipFixture.Entry("readme.md", "two\n"),
            ZipFixture.Entry("src/.git/config", ""),
            ZipFixture.Entry("bundle.jar", "", mode: 0o100_644),
            ZipFixture.Entry("link", "", mode: 0o120_777),
        ])
        guard case let .archive(zip) = ArtifactPreview.outline(
            forData: data, suggestedName: nil
        ) else {
            return XCTFail("the archive parses")
        }
        XCTAssertEqual(zip.safety.verdict, "suspicious")
        let codes = zip.safety.findings.map(\.code)
        XCTAssertTrue(codes.contains("encrypted"))
        XCTAssertTrue(codes.contains("executable"))
        XCTAssertTrue(codes.contains("case_duplicate"))
        XCTAssertTrue(codes.contains("hidden_path"))
        XCTAssertTrue(codes.contains("embedded_archive"))
        XCTAssertTrue(codes.contains("symlink"))
        for code in ["encrypted", "executable", "case_duplicate", "hidden_path",
                     "embedded_archive", "symlink"] {
            let finding = zip.safety.findings.first { $0.code == code }
            XCTAssertEqual(finding?.severity, "warn", "\(code) is a warn finding")
        }
    }

    /// The bomb checks: a ratio beyond 200× with a compressed payload
    /// above the 4 KiB floor blocks, and a claimed total beyond 1 GiB
    /// blocks.
    func testBombRatioAndTotalBlock() {
        // 5 000 claimed compressed bytes (above the floor) from 1 005 000
        // claimed uncompressed bytes = 201× > 200×.
        let big = ZipFixture.Entry(
            raw: "bomb.bin", bytes: [UInt8](repeating: 0, count: 100),
            mode: 0o100_644
        )
        var ratioArchive = ZipFixture.archive([big])
        ratioArchive = Self.withClaimedSizes(
            ratioArchive, compressed: 5_000, uncompressed: 1_005_000
        )
        guard case let .archive(zip) = ArtifactPreview.outline(
            forData: ratioArchive, suggestedName: nil
        ) else {
            return XCTFail("the archive parses")
        }
        XCTAssertTrue(
            zip.safety.findings.contains { $0.code == "zip_bomb_ratio" },
            "the 201× claim surfaces the ratio finding"
        )

        // The same claim at 2 GiB uncompressed → the total crosses 1 GiB.
        var totalArchive = ZipFixture.archive([big])
        totalArchive = Self.withClaimedSizes(
            totalArchive, compressed: 5_000,
            uncompressed: 2 * 1_024 * 1_024 * 1_024
        )
        guard case let .archive(zip2) = ArtifactPreview.outline(
            forData: totalArchive, suggestedName: nil
        ) else {
            return XCTFail("the archive parses")
        }
        XCTAssertTrue(
            zip2.safety.findings.contains { $0.code == "zip_bomb_total" },
            "the 2 GiB claim crosses the total budget"
        )
    }

    /// Non-ZIP bytes answer the honest unsupported state.
    func testNonZipBytesAreUnsupported() {
        let outline = ArtifactPreview.outline(
            forData: Data([0x00, 0x01, 0x02, 0x03]), suggestedName: "blob.bin"
        )
        guard case let .unsupported(reason) = outline else {
            return XCTFail("garbage is unsupported: \(outline)")
        }
        XCTAssertTrue(reason.contains("blob.bin"))
    }

    /// A truncated central directory flags the truncation instead of a
    /// guessed verdict: the EOCD stays intact, one central record is cut.
    func testTruncatedCentralDirectoryFlagsTruncation() {
        let full = ZipFixture.archive([
            ZipFixture.Entry("src/main.rs", "fn main() {}\n"),
            ZipFixture.Entry("src/lib.rs", "pub fn f() {}\n"),
        ])
        // The zero-comment EOCD is the final 22 bytes; cutting 8 bytes
        // before it truncates the second central record while the EOCD's
        // claimed count still says two.
        let cut = full.prefix(full.count - 22 - 8) + full.suffix(22)
        guard case let .archive(zip) = ArtifactPreview.outline(
            forData: Data(cut), suggestedName: nil
        ) else {
            return XCTFail("a truncated tail still parses from the records it has")
        }
        XCTAssertTrue(zip.safety.truncated)
        XCTAssertEqual(zip.entries.count, 1, "the parse stops at the cut")
    }

    // MARK: T2 — the context pack

    /// The M145 bundle (`PACK.md` + `manifest.json` + files/) parses to
    /// the pack outline: the manifest rides the exact serde shapes the
    /// Rust builder writes, inflated from a real raw-deflate stream.
    func testContextPackParsesTheManifest() {
        let manifestDeflate: [UInt8] = [
            120, 218, 165, 80, 65, 78, 195, 48, 16, 252, 74, 228, 99, 85, 53, 174,
            161, 8, 250, 6, 142, 220, 170, 10, 173, 237, 109, 106, 37, 177, 173, 181,
            83, 64, 81, 254, 142, 215, 128, 16, 136, 158, 72, 78, 51, 179, 59, 51,
            222, 89, 16, 198, 32, 246, 141, 208, 4, 206, 138, 117, 35, 78, 129, 70,
            200, 76, 141, 64, 189, 13, 47, 158, 89, 61, 217, 14, 243, 115, 14, 61,
            250, 84, 68, 117, 43, 165, 44, 60, 166, 236, 202, 56, 218, 111, 105, 183,
            85, 172, 36, 52, 217, 133, 202, 28, 142, 5, 59, 111, 134, 201, 162, 101,
            60, 139, 8, 249, 204, 25, 137, 76, 59, 130, 243, 27, 74, 53, 230, 45,
            35, 111, 20, 139, 43, 238, 55, 74, 46, 235, 230, 167, 193, 224, 244, 175,
            253, 251, 107, 235, 106, 43, 23, 110, 131, 175, 127, 181, 185, 160, 183, 129,
            90, 237, 186, 141, 118, 245, 221, 132, 144, 130, 47, 218, 44, 158, 66, 120,
            4, 234, 176, 130, 175, 160, 7, 89, 191, 50, 105, 32, 114, 241, 15, 188,
            44, 53, 229, 243, 106, 169, 119, 49, 214, 44, 197, 135, 232, 124, 160, 186,
            124, 16, 153, 13, 115, 187, 90, 9, 30, 207, 52, 121, 195, 125, 139, 118,
            130, 33, 33, 159, 241, 12, 106, 119, 199, 229, 64, 255, 239, 23, 203, 59,
            74, 41, 156, 231,
        ]
        let data = ZipFixture.archive([
            ZipFixture.Entry("PACK.md", "# Context pack: braid\n"),
            ZipFixture.Entry(raw: "manifest.json", bytes: manifestDeflate, method: 8),
            ZipFixture.Entry("files/src/main.rs", "fn main() {}\n"),
        ])
        let outline = ArtifactPreview.outline(forData: data, suggestedName: "pack.zip")
        guard case let .contextPack(pack) = outline else {
            return XCTFail("the bundle answers the pack outline: \(outline)")
        }
        XCTAssertEqual(pack.repo, "braid")
        XCTAssertEqual(pack.estimatedTokens, 5_120)
        XCTAssertEqual(pack.budgetTokens, 24_000)
        XCTAssertEqual(pack.included.map(\.path), ["src/main.rs", "src/lib.rs"])
        XCTAssertEqual(pack.excluded.count, 1)
        XCTAssertEqual(pack.excluded[0].path, "vendor/big.bin")
        XCTAssertEqual(pack.excluded[0].detail, "TooLarge", "the externally-tagged reason renders its kind")
        XCTAssertEqual(pack.budgetSkipped, 2)
        XCTAssertFalse(pack.truncated)
    }

    /// A ZIP without the pack marker stays a plain archive (the honest
    /// kind distinction rides the bundle shape, not the file name).
    func testPlainZipIsNotAPack() {
        let data = ZipFixture.archive([ZipFixture.Entry("a.txt", "x\n")])
        let outline = ArtifactPreview.outline(forData: data, suggestedName: nil)
        if case let .archive(zip) = outline {
            XCTAssertFalse(zip.isContextPack)
        } else {
            XCTFail("the archive parses: \(outline)")
        }
    }

    // MARK: T2 — the patch

    /// A unified diff parses to the per-file add/delete counts.
    func testPatchOutlineCountsTheDiff() {
        let diff = """
        diff --git a/src/main.rs b/src/main.rs
        index 1111..2222 100644
        --- a/src/main.rs
        +++ b/src/main.rs
        @@ -1,3 +1,4 @@
        fn main() {
        +    let added = 1;
        -    let removed = 2;
             other();
        }
        diff --git a/docs/readme.md b/docs/readme.md
        Binary files a/docs/readme.md and b/docs/readme.md differ
        """
        guard case let .patch(outline) = ArtifactPreview.outline(
            forData: Data(diff.utf8), suggestedName: "turn-1.patch"
        ) else {
            return XCTFail("the diff answers the patch outline")
        }
        XCTAssertEqual(outline.files.count, 2)
        XCTAssertEqual(outline.files[0].path, "src/main.rs")
        XCTAssertEqual(outline.files[0].added, 1)
        XCTAssertEqual(outline.files[0].deleted, 1)
        XCTAssertFalse(outline.files[0].isBinary)
        XCTAssertEqual(outline.files[1].path, "docs/readme.md")
        XCTAssertTrue(outline.files[1].isBinary)
        XCTAssertFalse(outline.truncated)
    }

    /// Text without diff structure answers the honest unsupported state.
    func testNonDiffTextIsUnsupported() {
        let outline = ArtifactPreview.outline(
            forData: Data("just a sentence\n".utf8), suggestedName: "notes.txt"
        )
        guard case .unsupported = outline else {
            return XCTFail("plain text has no preview: \(outline)")
        }
    }

    // MARK: bounds helpers

    /// Rewrites the claimed uncompressed size for one entry (both the
    /// local header and the central header — the honest hostile-claim
    /// fixture the bomb checks exist for).
    private static func withClaimedSizes(
        _ data: Data, compressed: UInt32, uncompressed: UInt32
    ) -> Data {
        var bytes = [UInt8](data)
        func firstOffset(_ signature: UInt32) -> Int {
            for cursor in 0...(bytes.count - 4) {
                let value = UInt32(bytes[cursor])
                    | (UInt32(bytes[cursor + 1]) << 8)
                    | (UInt32(bytes[cursor + 2]) << 16)
                    | (UInt32(bytes[cursor + 3]) << 24)
                if value == signature { return cursor }
            }
            return -1
        }
        // Local header: compressed at +18, uncompressed at +22.
        let local = firstOffset(0x0403_4b50)
        for (at, value) in [(local + 18, compressed), (local + 22, uncompressed)] {
            for offset in 0..<4 {
                bytes[at + offset] = UInt8((value >> (8 * offset)) & 0xFF)
            }
        }
        // Central header: compressed at +20, uncompressed at +24.
        let central = firstOffset(0x0201_4b50)
        for (at, value) in [(central + 20, compressed), (central + 24, uncompressed)] {
            for offset in 0..<4 {
                bytes[at + offset] = UInt8((value >> (8 * offset)) & 0xFF)
            }
        }
        return Data(bytes)
    }
}
