// `ArtifactQLPreviewController.swift` — the Quick Look preview extension's
// principal class (M100 T2, `docs/milestones/M100.md`: "Quick Look
// generator for ZIPs (tree + safety summary), patches (diff) and context
// packs"). The system hands the preview one file URL (a Drop Inbox
// archive in Downloads, an exported artifact, a `.patch`/`.braidpack`);
// the outline is the pure BraidUI model and the safety summary mirrors
// the daemon's M134 inspection vocabulary, so the preview never
// contradicts the store's report (INV-15). Untrusted bytes are data —
// the render is text rows, nothing is executed (INV-11).

import AppKit
import BraidUI
import Quartz
import SwiftUI

final class ArtifactQLPreviewController: NSViewController, QLPreviewingController {
    override func loadView() {
        view = NSView(frame: NSRect(x: 0, y: 0, width: 640, height: 480))
    }

    func preparePreviewOfFile(at url: URL) async throws {
        // Bounded by the parse itself (the entry cap, the name budget,
        // the 256 KiB manifest inflate cap) — a hostile file renders an
        // honest outline, never an unbounded read.
        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        let outline = ArtifactPreview.outline(
            forData: data, suggestedName: url.lastPathComponent
        )
        let model = ArtifactPreviewModel(name: url.lastPathComponent, outline: outline)
        let hosting = NSHostingView(rootView: ArtifactPreviewView(model: model))
        hosting.frame = view.bounds
        hosting.autoresizingMask = [.width, .height]
        view.addSubview(hosting)
    }
}
