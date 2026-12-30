// `ToastCenter.swift` — the non-blocking toast queue (M124 T1,
// `docs/milestones/M124.md`).
//
// "Non-blocking toasts" replace the cockpit's persistent error-caption
// line as the action-feedback surface: an outcome appears at the window's
// bottom edge, never takes focus, and dismisses itself after the
// `toastDismissAfterMs` token. This file owns the decision core only —
// the queue policy, the dismiss schedule and the outcome vocabulary — so
// the view (`CockpitToastOverlayView`) stays a 1:1 projection (ADR 0020
// §4) and tests sweep the queue deterministically with the injected
// clock (M24's fake rule, no sleeps).

import BraidDesign
import Foundation

/// One toast's outcome class. The word rides with the kind (M120: meaning
/// never rides the tint alone — the overlay renders the word, not just a
/// color chip).
public enum CockpitToastKind: Equatable, Sendable {
    /// The action succeeded.
    case confirmed
    /// An honest-but-not-fatal outcome (the M57 terminal-app fallback).
    case notice
    /// The action mutated local state and was undone after the daemon
    /// refused it (the M124 T2 rollback visual's text half).
    case rolledBack
    /// The action failed; nothing changed.
    case failed

    /// The stable outcome word the overlay renders (the M92 stable-English
    /// precedent for the Swift state cores).
    public var word: String {
        switch self {
        case .confirmed: "done"
        case .notice: "note"
        case .rolledBack: "rolled back"
        case .failed: "failed"
        }
    }
}

/// One toast: the outcome kind + word, the title line and the optional
/// detail. Identifiable so SwiftUI diffs the queue instead of rebuilding
/// it (INV-04's presentation rule).
public struct CockpitToast: Equatable, Identifiable, Sendable {
    public let id: UUID
    public let kind: CockpitToastKind
    public let title: String
    public let detail: String?
    /// The post time (epoch ms, from the center's injected clock); the
    /// dismiss deadline is `createdAtMs + dismissAfterMs`.
    public let createdAtMs: UInt64

    public init(
        kind: CockpitToastKind, title: String, detail: String? = nil,
        createdAtMs: UInt64, id: UUID = UUID()
    ) {
        self.kind = kind
        self.title = title
        self.detail = detail
        self.createdAtMs = createdAtMs
        self.id = id
    }
}

/// The toast queue behind the cockpit's non-blocking feedback (M124 T1):
/// the newest toast leads, the queue holds at most [`capacity`], and
/// entries auto-dismiss after the token interval. Main-actor like the
/// view models it serves.
@MainActor
public final class ToastCenter: ObservableObject {
    /// The visible queue, newest first.
    @Published public private(set) var toasts: [CockpitToast] = []

    /// The queue never holds more than this many toasts; posting beyond
    /// the capacity drops the oldest (an action storm cannot wall-paper
    /// the window).
    public static let capacity = 3

    /// The dismiss interval the center was built with (ms). Defaults to
    /// the `toastDismissAfterMs` design token.
    public let dismissAfterMs: UInt64

    private let nowMs: @Sendable () -> UInt64

    public init(
        dismissAfterMs: UInt64 = UInt64(BraidDesign.toastDismissAfterMs),
        nowMs: @escaping @Sendable () -> UInt64 = {
            UInt64(Date().timeIntervalSince1970 * 1000)
        }
    ) {
        self.dismissAfterMs = dismissAfterMs
        self.nowMs = nowMs
    }

    /// Posts one toast (newest first), trimming the queue to capacity.
    public func post(kind: CockpitToastKind, title: String, detail: String? = nil) {
        toasts.insert(
            CockpitToast(kind: kind, title: title, detail: detail, createdAtMs: nowMs()),
            at: 0
        )
        if toasts.count > Self.capacity {
            toasts.removeLast(toasts.count - Self.capacity)
        }
    }

    /// Drops every toast past its dismiss deadline. The overlay's sweeper
    /// task calls this on a cadence; tests call it directly with the
    /// injected clock — no sleeps.
    public func sweep() {
        let now = nowMs()
        toasts.removeAll { now >= $0.createdAtMs + dismissAfterMs }
    }

    /// Dismisses one toast immediately (the user's close tap).
    public func dismiss(_ id: UUID) {
        toasts.removeAll { $0.id == id }
    }
}
