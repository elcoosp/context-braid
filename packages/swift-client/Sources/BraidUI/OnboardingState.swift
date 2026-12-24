// `OnboardingState.swift` — the pure step machine behind the native
// onboarding flow (M119, `docs/milestones/M119.md`: "A first-run experience
// that gets a new user to a working, trusted setup quickly").
//
// The acceptance criteria the machine pins (verbatim from the milestone):
// A1 "Time-to-first-notification < 5 minutes for a new user in usability
// tests" — every step before the notification test is skippable, so the
// tap budget to the first real notification stays bounded
// ([`touchesFromFreshTo(_:)`]); A2 "Every step is skippable and
// re-enterable from Settings" — [`skip(_:)`] records any step and
// [`reenter(_:)`] flips a settled one back to pending; T3
// "Accessible, localized, resumable" — the whole state round-trips
// through [`OnboardingSnapshot`] (the persisted resume the store owns).
//
// Nothing here guesses (INV-15): a step the user has not acted on stays
// pending, an unknown future step in a persisted snapshot is dropped, and
// the demo mode's demo-ness lives in the client staging
// ([`OnboardingViewModel.demo()`]), never in a faked state.

import BraidClient
import Foundation

/// The steps the first-run flow walks, in display order. The order is the
/// plan's own: welcome + privacy promise, repo roots, browsers/extension
/// install links, platform opt-ins, the permissions center, the
/// notification test, the CLI agent integrations and the summary with
/// `doctor`.
public enum OnboardingStep: String, CaseIterable, Codable, Sendable, Identifiable {
    case welcome
    case privacy
    case repoRoots
    case browsers
    case platformOptIns
    case permissions
    case notificationTest
    case cliAgents
    case summary

    public var id: String { rawValue }

    /// Zero-based position in the flow (the stable order the step rows
    /// render in and [`touchesFromFreshTo(_:)`] counts).
    public var orderIndex: Int {
        OnboardingStep.allCases.firstIndex(of: self) ?? 0
    }
}

/// The settled state of one step: untouched steps stay pending, a user
/// action completes a step and a skip records the skip — an explicit,
/// honest record, never an inferred one (INV-15).
public enum OnboardingStepState: String, Codable, Sendable {
    case pending
    case completed
    case skipped
}

/// One settled step's record.
public struct OnboardingStepRecord: Codable, Sendable, Equatable {
    /// How the step settled (pending steps carry no record).
    public var state: OnboardingStepState

    public init(state: OnboardingStepState) {
        self.state = state
    }
}

/// The persisted shape of the flow's progress (T3's resumability): the
/// records keyed by step raw value, versioned for future migrations. The
/// decoder is lenient by construction — unknown keys (from a newer or
/// older writer) are dropped, never guessed into state (INV-15).
public struct OnboardingSnapshot: Codable, Sendable, Equatable {
    /// The snapshot schema version (`1`).
    public var version: Int
    /// The settled records, keyed by the step's raw value.
    public var records: [String: OnboardingStepRecord]

    public init(version: Int = 1, records: [String: OnboardingStepRecord] = [:]) {
        self.version = version
        self.records = records
    }
}

/// The flow's step machine: which steps settled and how. Pure — the
/// persistence rides the [`OnboardingProgressStore`] the view model owns,
/// the daemon reads ride the client; this type only decides.
public struct OnboardingState: Sendable, Equatable {
    /// The display order the flow walks (the plan's step list).
    public static let steps: [OnboardingStep] = OnboardingStep.allCases

    /// The settled records; pending steps are absent.
    public private(set) var records: [OnboardingStep: OnboardingStepRecord]

    /// A fresh first-run flow: every step pending.
    public static let fresh = OnboardingState()

    /// The demo flow's steps are a real fresh flow — the demo-ness is the
    /// staged client data, never a faked state (INV-15).
    public static let demo = OnboardingState.fresh

    /// Restores from a persisted snapshot; `nil` (or an empty one) is a
    /// fresh flow. Records naming unknown steps are dropped — a future
    /// writer's steps never resurrect as ghosts (INV-15).
    public init(snapshot: OnboardingSnapshot? = nil) {
        var restored: [OnboardingStep: OnboardingStepRecord] = [:]
        for (key, record) in snapshot?.records ?? [:] {
            guard let step = OnboardingStep(rawValue: key) else { continue }
            restored[step] = record
        }
        self.records = restored
    }

    /// The first pending step, in display order; `nil` when the flow is
    /// complete (or every step was skipped).
    public var currentStep: OnboardingStep? {
        OnboardingState.steps.first { records[$0] == nil }
    }

    /// The flow is done: every step carries a settled record.
    public var isComplete: Bool {
        records.count == OnboardingState.steps.count
    }

    /// One step's record (`nil` = pending).
    public func record(for step: OnboardingStep) -> OnboardingStepRecord? {
        records[step]
    }

    /// A2: records the step as completed (the step's own action
    /// succeeded). Completing any step is allowed — the flow is a
    /// checklist, not a pager with hidden steps.
    public mutating func complete(_ step: OnboardingStep) {
        records[step] = OnboardingStepRecord(state: .completed)
    }

    /// A2: records the step as skipped. Every step is skippable — nothing
    /// in the flow is a hard gate, so a first run can never be trapped.
    public mutating func skip(_ step: OnboardingStep) {
        records[step] = OnboardingStepRecord(state: .skipped)
    }

    /// A2 ("re-enterable from Settings"): flips a settled step back to
    /// pending so the flow re-serves it. The other records stay put.
    public mutating func reenter(_ step: OnboardingStep) {
        records.removeValue(forKey: step)
    }

    /// The snapshot the store persists (T3's resume).
    public var snapshot: OnboardingSnapshot {
        OnboardingSnapshot(
            version: 1,
            records: Dictionary(
                uniqueKeysWithValues: records.map { ($0.key.rawValue, $0.value) }
            )
        )
    }

    /// The A1 bound: how many user touches separate a fresh flow from the
    /// named step (the step position — every earlier step is skippable,
    /// so the walk is: tap through the welcome, skip the rest, act).
    /// The < 5-minute stopwatch claim is the usability test this bound
    /// makes reachable.
    public static func touchesFromFreshTo(_ step: OnboardingStep) -> Int {
        step.orderIndex + 1
    }
}

/// T1 ("browsers/extension install links per detected browser"): the
/// per-family store links the browsers step renders. Chromium-family
/// browsers ride the Chrome Web Store, Firefox forks ride AMO, Edge and
/// Opera their own stores; Safari ships the extension natively (the
/// Safari app conversion) and answers `nil` — the step renders guidance
/// instead of a dead external link. The links are the stores' real
/// family roots (the repo carries no public listing slug yet — the step
/// copy says "search for ContextBraid"), never invented listing ids.
public enum OnboardingInstallLinks {
    /// The Chrome Web Store the Chromium-family browsers install through.
    public static let chromeWebStore = URL(
        string: "https://chromewebstore.google.com"
    )

    /// AMO, the store the Firefox family installs through.
    public static let firefoxAddons = URL(
        string: "https://addons.mozilla.org"
    )

    /// The Edge Add-ons store.
    public static let edgeAddons = URL(
        string: "https://microsoftedge.microsoft.com/addons"
    )

    /// The Opera add-ons store.
    public static let operaAddons = URL(
        string: "https://addons.opera.com"
    )

    /// The store link for one registry browser id; `nil` when the browser
    /// needs no external install (Safari) or the id is unknown.
    public static func extensionInstallLink(forBrowserId id: String) -> URL? {
        switch id {
        case "safari":
            return nil
        case "firefox", "firefox-esr", "firefox-developer", "firefox-nightly":
            return firefoxAddons
        case "edge", "edge-beta", "edge-dev", "edge-canary":
            return edgeAddons
        case "opera":
            return operaAddons
        case "chrome", "chrome-beta", "chrome-dev", "chrome-canary", "chromium",
            "brave", "brave-beta", "brave-nightly", "arc", "vivaldi":
            return chromeWebStore
        default:
            return nil
        }
    }
}
