#!/bin/bash
set -euo pipefail

# M31 T3 (`docs/milestones/M31.md`): the banner import is the optional,
# scripted release step (`just banner vX.Y.Z`). The first argument is the
# expected version (vX.Y.Z): banners whose OCR-detected version does not
# match are left in place, and a run that imports nothing stays a no-op —
# the step never blocks the release train. The second argument overrides
# the scan directory (default ~/Downloads).
EXPECTED_VERSION="${1:-}"
DOWNLOADS_DIR="${2:-$HOME/Downloads}"
OUT_DIR="$(cd "$(dirname "$0")/.." && pwd)/docs/releases"

if [ -n "$EXPECTED_VERSION" ]; then
  if ! [[ "$EXPECTED_VERSION" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "usage: import-release-banner.sh [expected-version vX.Y.Z] [downloads-dir] (got '$EXPECTED_VERSION')" >&2
    exit 1
  fi
fi

mkdir -p "$OUT_DIR"

swift - "$DOWNLOADS_DIR" "$OUT_DIR" "$EXPECTED_VERSION" << 'SWIFT'
import Foundation
import Vision
import AppKit

let args = CommandLine.arguments
let downloadsURL = URL(fileURLWithPath: args[1])
let outDirURL = URL(fileURLWithPath: args[2])
let expectedVersion = args.count > 3 ? args[3].lowercased() : ""
let fm = FileManager.default

let cutoff = Date().addingTimeInterval(-3600)
let files = (try? fm.contentsOfDirectory(
    at: downloadsURL,
    includingPropertiesForKeys: [.creationDateKey, .contentModificationDateKey],
    options: [.skipsHiddenFiles]
)) ?? []

let pngs = files.filter { url in
    guard url.pathExtension.lowercased() == "png" else { return false }
    let vals = try? url.resourceValues(forKeys: [.creationDateKey, .contentModificationDateKey])
    let date = vals?.contentModificationDate ?? vals?.creationDate ?? .distantPast
    return date >= cutoff
}.sorted { a, b in
    let da = (try? a.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
    let db = (try? b.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
    return da > db
}

let versionRegex = try! NSRegularExpression(pattern: #"\bv\d+\.\d+\.\d+\b"#, options: [.caseInsensitive])
var imported = 0

for png in pngs {
    guard let image = NSImage(contentsOf: png),
          let cgImage = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
        continue
    }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false

    let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
    try? handler.perform([request])

    let observations = request.results ?? []
    let fullText = observations.compactMap { $0.topCandidates(1).first?.string }.joined(separator: " ")

    let range = NSRange(fullText.startIndex..<fullText.endIndex, in: fullText)
    if let match = versionRegex.firstMatch(in: fullText, options: [], range: range),
       let swiftRange = Range(match.range, in: fullText) {
        let version = fullText[swiftRange].lowercased()
        // M31 T3: an explicit `just banner vX.Y.Z` only imports the banner
        // for that version — mismatching PNGs stay where they are.
        if !expectedVersion.isEmpty && version != expectedVersion {
            continue
        }
        let dest = outDirURL.appendingPathComponent("banner-\(version).png")
        try? fm.removeItem(at: dest)
        try fm.moveItem(at: png, to: dest)
        print("✅ OCR detected \(version) in \(png.lastPathComponent) -> docs/releases/banner-\(version).png")
        imported += 1
    }
}

if imported == 0 {
    if expectedVersion.isEmpty {
        print("No recent Stitch release banners with a vX.Y.Z label found in \(downloadsURL.path)")
    } else {
        print("No banner labeled \(expectedVersion) found in \(downloadsURL.path) — nothing imported (the step is optional and never blocks the release)")
    }
}
SWIFT
