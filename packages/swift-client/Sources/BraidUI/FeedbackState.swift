// `FeedbackState.swift` — the M126 feedback decision core
// (`docs/milestones/M126.md`): the pure, daemon-independent state behind
// the settings Feedback pane.
//
// Telemetry is intentionally absent (INV-08), so the pane composes an
// explicit, user-reviewed report locally: the draft the user typed, the
// always-shared environment (versions, OS — no repository paths, no
// conversation content — there is no field that could carry any) and the
// doctor summary only when the user opts in (A1: the preview shows
// exactly what will be shared). The doctor itself is the M16 CLI's
// machine inspection (`braid doctor --json` / `--bundle`) — deliberately
// not a wire method (M103's precedent) — so the flow works with the
// daemon unreachable (A2: the draft saves to disk on every change).

import BraidClient
import Foundation

/// One feedback flow (M126 T1/T2): the report-a-problem path and the two
/// request flows, each prefilling its own GitHub issue template
/// (`.github/ISSUE_TEMPLATE/<template>`).
public enum FeedbackKind: String, CaseIterable, Identifiable, Sendable, Codable {
    /// "Report a problem" — the bug-report template with the doctor summary.
    case reportProblem = "report_problem"
    /// "Suggest an adapter" — the adapter-request template (M33's
    /// declarative-adapter programme).
    case suggestAdapter = "suggest_adapter"
    /// "Request a platform" — the platform-request template (browsers,
    /// editors, terminals the registry does not know yet).
    case requestPlatform = "request_platform"

    public var id: String { rawValue }

    /// The GitHub issue template this flow prefills (the file name under
    /// `.github/ISSUE_TEMPLATE/`).
    public var template: String {
        switch self {
        case .reportProblem: "bug_report.yml"
        case .suggestAdapter: "adapter_request.yml"
        case .requestPlatform: "platform_request.yml"
        }
    }

    /// The pane's label (the app's strings are plain English — the
    /// Raycast Lingui pipeline does not ride the native app).
    public var title: String {
        switch self {
        case .reportProblem: "Report a problem"
        case .suggestAdapter: "Suggest an adapter"
        case .requestPlatform: "Request a platform"
        }
    }
}

/// The environment lines every report shares (M126 T1: "version/OS"). No
/// repository path, tab title or conversation snippet exists here — the
/// struct has no field that could carry one (A1: no content by default).
public struct FeedbackEnvironment: Equatable, Sendable, Codable {
    /// The app bundle's short version (`CFBundleShortVersionString`),
    /// `unknown` outside a bundle (tests).
    public let appVersion: String
    /// The operating system description (the app renders
    /// `ProcessInfo.operatingSystemVersionString`).
    public let osVersion: String
    /// The daemon version the session's handshake answered, `nil` when
    /// the flow runs with the daemon unreachable — rendered honestly as
    /// "not answered" (INV-15), never a guess.
    public let daemonVersion: String?

    public init(appVersion: String, osVersion: String, daemonVersion: String?) {
        self.appVersion = appVersion
        self.osVersion = osVersion
        self.daemonVersion = daemonVersion
    }
}

/// One doctor check line (`crates/braid-daemon/src/doctor/mod.rs`
/// `CheckResult`: `{id, status, evidence, remedy_id}`, serde lowercase).
public struct DoctorCheckLine: Equatable, Sendable, Codable {
    /// The serde statuses the daemon's `--json` output emits.
    public enum Status: String, Sendable, Codable {
        case pass
        case warn
        case fail
        case skipped
    }

    public let id: String
    public let status: Status
    /// Concrete, non-sensitive evidence (paths relative where possible —
    /// the daemon already redacts; the summary shares it verbatim).
    public let evidence: String

    public init(id: String, status: Status, evidence: String) {
        self.id = id
        self.status = status
        self.evidence = evidence
    }
}

/// A parsed doctor run: the checks plus the derived verdict. Green means
/// zero failures; warns stay visible (INV-15, the Raycast precedent).
public struct DoctorSummary: Equatable, Sendable, Codable {
    /// Hard input bound (INV-10): a doctor report is a few KB; anything
    /// larger is hostile (the M103 parser's `DOCTOR_JSON_MAX_BYTES`).
    public static let maxInputBytes = 512 * 1024
    /// INV-13 bound: the real suite is ~19 checks; a longer answer is
    /// truncated before anything renders or shares.
    public static let maxChecks = 64

    /// The check lines, bounded to [`maxChecks`].
    public let checks: [DoctorCheckLine]

    /// Zero failures; warns stay visible (INV-15).
    public var green: Bool { !checks.contains(where: { $0.status == .fail }) }

    public var failedIDs: [String] {
        checks.filter({ $0.status == .fail }).map(\.id)
    }

    public var warnedIDs: [String] {
        checks.filter({ $0.status == .warn }).map(\.id)
    }

    public init(checks: [DoctorCheckLine]) {
        self.checks = Array(checks.prefix(Self.maxChecks))
    }

    /// The one-line-per-check text the report shares. Every line is
    /// bounded (INV-13); `remedy_id` stays out — the remedy catalogue is
    /// locale-rendered daemon-side, not report content.
    public var sharedText: String {
        checks.map { line in
            Self.bounded("\(line.id): \(line.status.rawValue) — \(line.evidence)")
        }
        .joined(separator: "\n")
    }

    private static func bounded(_ text: String, limit: Int = 240) -> String {
        text.count <= limit ? text : String(text.prefix(limit))
    }
}

/// The parse errors the doctor answer can raise — coded, never a stack
/// trace (INV-11: the CLI's output is untrusted data).
public enum DoctorSummaryError: Error, Equatable, Sendable {
    case empty
    case tooLarge
    case notUTF8
    case notJSON
    case unknownStatus(String)
    case malformedEntry
}

extension DoctorSummary {
    /// Parses `braid doctor --json` stdout (an array of `CheckResult`
    /// objects, serde lowercase). Bounded and total: every deviation from
    /// the documented shape is a coded error, never a guess (INV-11).
    public static func parse(_ raw: String) throws -> DoctorSummary {
        guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw DoctorSummaryError.empty
        }
        guard raw.utf8.count <= maxInputBytes else { throw DoctorSummaryError.tooLarge }
        guard let data = raw.data(using: .utf8) else { throw DoctorSummaryError.notUTF8 }
        let wire: [[String: JSONValue]]
        do {
            wire = try JSONDecoder().decode([[String: JSONValue]].self, from: data)
        } catch {
            throw DoctorSummaryError.notJSON
        }
        var lines: [DoctorCheckLine] = []
        for entry in wire {
            guard case let .string(id)? = entry["id"],
                case let .string(status)? = entry["status"],
                case let .string(evidence)? = entry["evidence"]
            else { throw DoctorSummaryError.malformedEntry }
            guard let parsed = DoctorCheckLine.Status(rawValue: status) else {
                throw DoctorSummaryError.unknownStatus(status)
            }
            lines.append(DoctorCheckLine(id: id, status: parsed, evidence: evidence))
            if lines.count == maxChecks { break }
        }
        return DoctorSummary(checks: lines)
    }
}

/// The user-owned report draft (M126 A2: it saves on every change and
/// restores on reopen — offline first). Nothing here is shared without
/// the user's submit action.
public struct FeedbackDraft: Equatable, Sendable, Codable {
    /// The user's one-line subject, bounded before composing.
    public static let maxTitleLength = 120
    /// The user's description, bounded before composing (INV-13: the
    /// draft file and the prefilled URL stay small).
    public static let maxDetailLength = 4_000

    public var kind: FeedbackKind
    public var title: String
    public var detail: String
    /// The doctor summary rides the report only with this opt-in
    /// (A1: reports include no content by default — and no machine data
    /// either until the user asks).
    public var includeDoctorSummary: Bool
    /// The doctor summary snapshot the load filled (persisted with the
    /// draft so an offline reopen keeps the report complete); rendered
    /// only when [`includeDoctorSummary`] is set.
    public var doctorSummary: DoctorSummary?

    public init(
        kind: FeedbackKind = .reportProblem,
        title: String = "",
        detail: String = "",
        includeDoctorSummary: Bool = false,
        doctorSummary: DoctorSummary? = nil
    ) {
        self.kind = kind
        self.title = title
        self.detail = detail
        self.includeDoctorSummary = includeDoctorSummary
        self.doctorSummary = doctorSummary
    }
}

/// The composed report: the exact text the preview renders and the
/// prefilled issue URL the submit action opens. Pure and total — the pane
/// renders what this answers, never a different text (A1).
public enum FeedbackReportComposer {
    /// The GitHub repository the issue prefills into (the project's
    /// published contact surface — PRIVACY.md §4).
    public static let issueBase = "https://github.com/elcoosp/context-braid/issues/new"

    /// The exact body text the issue prefill (and the preview) carries.
    public static func body(draft: FeedbackDraft, environment: FeedbackEnvironment) -> String {
        var lines: [String] = []
        lines.append("## Environment")
        lines.append("- ContextBraid: \(environment.appVersion)")
        lines.append("- OS: \(environment.osVersion)")
        if let daemon = environment.daemonVersion {
            lines.append("- Daemon: \(daemon)")
        } else {
            lines.append("- Daemon: not answered")
        }
        lines.append("")
        lines.append("## What happened")
        lines.append(draft.detail.isEmpty ? "(no description given)" : draft.detail)
        if draft.includeDoctorSummary, let summary = draft.doctorSummary {
            lines.append("")
            lines.append("## Doctor summary (opted in)")
            lines.append(summary.sharedText)
        }
        return lines.joined(separator: "\n")
    }

    /// The exact text the preview shows and the copy action shares.
    public static func preview(draft: FeedbackDraft, environment: FeedbackEnvironment) -> String {
        "Title: \(subject(draft: draft))\n\n\(body(draft: draft, environment: environment))"
    }

    /// The bounded subject line: the user's title, or the kind's honest
    /// placeholder when they typed none.
    public static func subject(draft: FeedbackDraft) -> String {
        let trimmed = draft.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let base = trimmed.isEmpty ? draft.kind.title : trimmed
        return String(base.prefix(FeedbackDraft.maxTitleLength))
    }

    /// The prefilled GitHub issue URL: the flow's template plus the
    /// composed title and body. `nil` when the components cannot build —
    /// the pane surfaces the copy fallback instead of opening nothing.
    public static func issueURL(draft: FeedbackDraft, environment: FeedbackEnvironment) -> URL? {
        var components = URLComponents(string: issueBase)
        components?.queryItems = [
            URLQueryItem(name: "template", value: draft.kind.template),
            URLQueryItem(name: "title", value: subject(draft: draft)),
            URLQueryItem(name: "body", value: body(draft: draft, environment: environment)),
        ]
        return components?.url
    }
}

/// One rate-limit verdict (M126 T3): `allowed`, or `blocked` with the
/// seconds the user should wait — surfaced verbatim, never a silent drop.
public enum FeedbackRateVerdict: Equatable, Sendable {
    case allowed
    case blocked(retryAfterSeconds: Int)
}

/// The local submission ledger (M126 T3: rate-limit and spam-safe): a
/// rolling one-day window over user-initiated submits. Pure core — the
/// view model owns the persisted copy (INV-13: the ledger prunes itself
/// to the window's entries, it never grows unbounded).
public struct FeedbackRateLimiter: Equatable, Sendable, Codable {
    /// Submissions per window.
    public let limit: Int
    /// The rolling window in seconds (one day).
    public let windowSeconds: Int

    /// The recorded submit timestamps (bounded to the window's entries).
    public private(set) var submissions: [Date]

    public init(
        limit: Int = 5,
        windowSeconds: Int = 86_400,
        submissions: [Date] = []
    ) {
        self.limit = limit
        self.windowSeconds = windowSeconds
        self.submissions = submissions
    }

    /// The verdict for a submit at `now` — nothing mutates.
    public func verdict(now: Date) -> FeedbackRateVerdict {
        let windowStart = now.addingTimeInterval(-TimeInterval(windowSeconds))
        let recent = submissions.filter({ $0 > windowStart })
        if recent.count >= limit {
            // The oldest entry in the window is the one whose expiry
            // frees a slot.
            let oldest = recent.min() ?? now
            let retry = oldest.addingTimeInterval(TimeInterval(windowSeconds)).timeIntervalSince(now)
            return .blocked(retryAfterSeconds: max(Int(retry.rounded(.up)), 1))
        }
        return .allowed
    }

    /// Records a submit at `now` and prunes the window (call only after
    /// an `allowed` verdict — the caller owns that ordering).
    public mutating func record(now: Date) {
        let windowStart = now.addingTimeInterval(-TimeInterval(windowSeconds))
        submissions.append(now)
        submissions.removeAll(where: { $0 <= windowStart })
        if submissions.count > limit {
            submissions.removeFirst(submissions.count - limit)
        }
    }
}
