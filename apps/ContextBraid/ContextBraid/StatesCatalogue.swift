import AppKit
import Foundation

/// M125 A1 (`docs/milestones/M125.md`): the states-catalogue matrix — the
/// doc link every honest empty/error/denied state carries (T1: "link to
/// docs"; A2: no dead end).
enum StatesCatalogue {
    static let url = URL(
        string:
            "https://github.com/elcoosp/context-braid/blob/main/docs/milestones/M125-states-matrix.md"
    )

    /// Opens the catalogue (the shared remedy action).
    static func open() {
        guard let url else { return }
        NSWorkspace.shared.open(url)
    }
}
