// `InteractionLatency.swift` — the interaction-latency recorder (M124 T3,
// `docs/milestones/M124.md`).
//
// "Measure interaction latency (input → paint) with a UI test harness and
// set budgets." The cockpit's input → rendered-state path is the
// synchronous view-model pipeline: an input (`moveSelection`, an action)
// re-derives the state the window projects in the same turn (the M93 T3
// design), so the span this recorder measures — dispatch to the applied
// `@Published` state — is the app-owned half of input → paint. The
// budgets are the A1 numbers, pinned in `design/tokens.json`
// (`motion.latencyBudgets`: p95 < 50 ms list navigation, < 100 ms
// actions) and surfaced through `BraidMotion`; the test harness in
// `InteractionLatencyTests` measures the real pipeline against them on
// CI's macOS leg, and the SwiftUI commit itself stays outside the
// measured span (documented deviation: paint timing needs an in-process
// UI test, which the `ContextBraid` scheme owns on macOS).
//
// Bounded by construction: a rolling window per kind, spans of one kind
// never nest (a second `begin` replaces the open span), and the monotonic
// clock is injected so tests script spans exactly.

import BraidDesign
import Foundation

/// The interaction classes the cockpit measures (M124 T3/A1).
public enum CockpitInteractionKind: String, CaseIterable, Sendable {
    /// Selection moves and filter toggles — the outline's navigation.
    case listNavigation
    /// The T2 actions (focus, open, terminal, mute, pin).
    case action
    /// The ⌘/ cheat sheet opening (M127 A1: "opens in < 100 ms") — the
    /// span covers the button dispatch through the overlay's rows being
    /// derived (the same input → applied-state shape the other kinds
    /// measure; the sheet renders the derived rows synchronously).
    case cheatSheet

    /// The A1 budget this interaction is judged against (ms).
    public var budgetMs: Int {
        switch self {
        case .listNavigation: BraidMotion.listNavigationBudgetMs
        case .action: BraidMotion.actionBudgetMs
        case .cheatSheet: BraidMotion.cheatSheetBudgetMs
        }
    }

    /// The stable name the budget report renders.
    public var title: String {
        switch self {
        case .listNavigation: "list navigation"
        case .action: "action"
        case .cheatSheet: "cheat sheet"
        }
    }
}

/// One measured span. `endedMs == 0` marks a still-open span.
public struct LatencySample: Equatable, Sendable {
    public let startedMs: UInt64
    public var endedMs: UInt64

    /// The span duration in milliseconds.
    public var durationMs: UInt64 { endedMs - startedMs }

    public init(startedMs: UInt64, endedMs: UInt64 = 0) {
        self.startedMs = startedMs
        self.endedMs = endedMs
    }
}

/// Records input → state-applied spans per interaction kind and reports
/// the rolling p95 against the A1 budgets. Thread-safe (the view model
/// and the debug surfaces run on the main actor, but the recorder does
/// not assume it).
public final class InteractionLatency: @unchecked Sendable {
    private let lock = NSLock()
    private let window: Int
    private let nowMs: @Sendable () -> UInt64
    private var samplesByKind: [CockpitInteractionKind: [LatencySample]] = [:]
    private var openSpans: [CockpitInteractionKind: LatencySample] = [:]

    /// - Parameters:
    ///   - window: the rolling sample cap per kind (the default 32 keeps
    ///     the p95 recent and the memory bounded).
    ///   - nowMs: the monotonic millisecond clock (injected so tests
    ///     script spans deterministically — M24's fake rule).
    public init(
        window: Int = 32,
        nowMs: @escaping @Sendable () -> UInt64 = {
            DispatchTime.now().uptimeNanoseconds / 1_000_000
        }
    ) {
        self.window = window
        self.nowMs = nowMs
    }

    /// Opens a span for the kind. A still-open span of the same kind is
    /// replaced (one interaction of a kind runs at a time).
    public func begin(_ kind: CockpitInteractionKind) {
        lock.lock()
        defer { lock.unlock() }
        openSpans[kind] = LatencySample(startedMs: nowMs())
    }

    /// Closes the kind's open span and records the sample. A missing span
    /// is a no-op (an ended action never records twice).
    public func end(_ kind: CockpitInteractionKind) {
        lock.lock()
        defer { lock.unlock() }
        guard var sample = openSpans.removeValue(forKey: kind) else { return }
        sample.endedMs = nowMs()
        var samples = samplesByKind[kind] ?? []
        samples.append(sample)
        if samples.count > window {
            samples.removeFirst(samples.count - window)
        }
        samplesByKind[kind] = samples
    }

    /// The recorded samples for the kind, oldest first.
    public func samples(for kind: CockpitInteractionKind) -> [LatencySample] {
        lock.lock()
        defer { lock.unlock() }
        return samplesByKind[kind] ?? []
    }

    /// The nearest-rank p95 over the kind's rolling window; `nil` until a
    /// span has been recorded.
    public func p95Ms(for kind: CockpitInteractionKind) -> UInt64? {
        let durations = samples(for: kind).map(\.durationMs).sorted()
        guard !durations.isEmpty else { return nil }
        let index = max(0, Int(ceil(0.95 * Double(durations.count))) - 1)
        return durations[index]
    }

    /// `true` while every kind with samples sits within its A1 budget
    /// (kinds without samples neither pass nor fail).
    public func withinBudget() -> Bool {
        for kind in CockpitInteractionKind.allCases {
            if let p95 = p95Ms(for: kind), Int(p95) > kind.budgetMs {
                return false
            }
        }
        return true
    }

    /// The per-kind budget lines the test harness and debug surfaces
    /// render, e.g. "list navigation p95 12 ms / budget 50 ms — ok".
    public func budgetReport() -> [String] {
        CockpitInteractionKind.allCases.compactMap { kind in
            guard let p95 = p95Ms(for: kind) else { return nil }
            let ok = Int(p95) <= kind.budgetMs
            return "\(kind.title) p95 \(p95) ms / budget \(kind.budgetMs) ms — \(ok ? "ok" : "over")"
        }
    }
}
