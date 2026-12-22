// `SettingsState.swift` — the pure derivation behind the settings window
// (M96 T1, `docs/milestones/M96.md`).
//
// The state carries the daemon's honest layered answer: every v2 section
// with its supplying layer, the exact validation problems and the live
// values the editable controls bind to. Nothing here guesses (INV-15): a
// section the describe did not answer stays out of the rows, a pane the
// daemon cannot serve renders the honest empty state, and the layer names
// render raw (`default`/`system`/`user`/`runtime`) so a new layer cannot
// silently desync the UI copy.

import BraidClient
import Foundation

/// The panes the settings window ships: slice 1 landed General,
/// Repositories, Privacy and Advanced; slice 2 adds the Agents & Sites,
/// Browsers, Editors & Terminals and Notifications panes over their owning
/// seams (`platforms.catalogue`, `notifications.policies`). Shortcuts stays
/// out until M98's owning seam — the pane list never pretends a surface
/// exists before its seam does (INV-15).
public enum SettingsPane: String, CaseIterable, Identifiable, Sendable {
    case general
    case repositories
    case agentsSites
    case browsers
    case editorsTerminals
    case notifications
    case privacy
    case advanced

    public var id: String { rawValue }

    /// The sidebar label (the app's strings are plain English, the
    /// Raycast Lingui pipeline does not ride the native app).
    public var title: String {
        switch self {
        case .general: "General"
        case .repositories: "Repositories"
        case .agentsSites: "Agents & Sites"
        case .browsers: "Browsers"
        case .editorsTerminals: "Editors & Terminals"
        case .notifications: "Notifications"
        case .privacy: "Privacy"
        case .advanced: "Advanced"
        }
    }
}

/// One described config section: the name, the layer that supplied the
/// effective value and that value (raw JSON — known sections decode
/// against their typed mirrors in the pane render, unknown ones stay
/// honest raw data in the Advanced pane).
public struct SettingsSectionRow: Identifiable, Equatable, Sendable {
    /// The section name as the config document spells it (`repos`).
    public let section: String
    /// The layer the effective value came from (raw wire name).
    public let layer: String
    /// The effective section value.
    public let value: JSONValue

    public var id: String { section }

    /// The roots the Repositories pane lists (`sections["repos"].roots`),
    /// decoded leniently; `nil` when the value is not the expected shape.
    public var repoRoots: [String]? {
        guard case let .array(entries)? = value.objectValue?["roots"] else { return nil }
        return entries.compactMap { entry in
            if case let .string(text) = entry { return text }
            return nil
        }
    }

    /// The pinned repositories (`sections["repos"].pinned`).
    public var pinnedRepos: [String]? {
        guard case let .array(entries)? = value.objectValue?["pinned"] else { return nil }
        return entries.compactMap { entry in
            if case let .string(text) = entry { return text }
            return nil
        }
    }

    /// The ignore globs (`sections["repos"].ignore`).
    public var ignoreGlobs: [String]? {
        guard case let .array(entries)? = value.objectValue?["ignore"] else { return nil }
        return entries.compactMap { entry in
            if case let .string(text) = entry { return text }
            return nil
        }
    }

    /// The per-root options the Repositories pane edits (M96 T2 slice 2:
    /// `sections["repos"].root_options`), decoded leniently; `nil` when the
    /// value is not the expected shape.
    public var rootOptions: [SettingsRootOption]? {
        guard case let .array(entries)? = value.objectValue?["root_options"] else { return nil }
        return entries.compactMap { entry in
            guard let map = entry.objectValue,
                case let .string(path)? = map["path"]
            else { return nil }
            let depth: UInt32?
            if case let .int(number)? = map["depth"], number >= 0 {
                depth = UInt32(exactly: number)
            } else {
                depth = nil
            }
            let ignore: [String]
            if case let .array(globs)? = map["ignore"] {
                ignore = globs.compactMap { glob in
                    if case let .string(text) = glob { return text }
                    return nil
                }
            } else {
                ignore = []
            }
            return SettingsRootOption(path: path, depth: depth, ignore: ignore)
        }
    }
}

/// One per-root discovery option the Repositories pane edits (M96 T2 slice
/// 2): the walk depth (`nil` = unbounded, the M66 default) and the
/// `.gitignore`-style ignore globs, matched by the root's configured path.
public struct SettingsRootOption: Identifiable, Equatable, Sendable {
    /// The configured root path this option applies to.
    public let path: String
    /// Maximum walk depth below the root; `nil` = unbounded.
    public let depth: UInt32?
    /// The root's ignore glob patterns.
    public let ignore: [String]

    public var id: String { path }

    /// The honest depth label (`unbounded` for the M66 default).
    public var depthLabel: String {
        depth.map { "\($0)" } ?? "unbounded"
    }
}

/// The state the settings window renders.
public struct SettingsState: Equatable, Sendable {
    /// The selected pane.
    public let pane: SettingsPane
    /// Every described section, in the daemon's stable (sorted) order.
    public let sections: [SettingsSectionRow]
    /// The exact validation problems the daemon answered (live validation,
    /// M96 T1); empty when the layered view is clean.
    public let problems: [String]
    /// The live values the editable controls bind to (`config.get`
    /// projection); `nil` when the describe has not landed yet.
    public let live: ConfigGetResult?
    /// The discovered repos preview (the M66 `repo.list` catalogue).
    public let repos: [RepoEntry]
    /// The user config file the panes edit (`nil` degrades read-only).
    public let userPath: String?
    /// The M35 platform catalogue (`platforms.catalogue`, M96 T2 slice 2);
    /// `nil` when the catalogue has not landed yet.
    public let catalogue: PlatformCatalogueResult?
    /// The M110 policy preview (`notifications.policies`, M96 T2 slice 2);
    /// `nil` when the preview has not landed yet.
    public let policies: NotificationPoliciesResult?

    /// The honest empty state: nothing described, nothing edited yet.
    public static let empty = SettingsState(
        pane: .general,
        sections: [],
        problems: [],
        live: nil,
        repos: [],
        userPath: nil,
        catalogue: nil,
        policies: nil
    )

    /// The described row for `section` (the panes' typed decoders use it).
    public func sectionRow(_ section: String) -> SettingsSectionRow? {
        sections.first { $0.section == section }
    }

    /// The raw layer name `section` reported — `"—"` when the daemon did
    /// not describe it yet (never a guessed layer, INV-15).
    public func layerName(_ section: String) -> String {
        sectionRow(section)?.layer ?? "—"
    }
}

/// The pure derivation: fold a describe + discovery + catalogue + preview
/// answer into the state the window renders. Synchronous and total — the
/// view model calls it in the same turn the answers land (no timers, no
/// polling).
public enum SettingsStateDerivation {
    /// Builds the pane state from the daemon's answers. `pane` rides the
    /// user's selection; everything else is the daemon's honest state.
    public static func derive(
        pane: SettingsPane,
        describe: ConfigDescribeResult?,
        repos: [RepoEntry],
        catalogue: PlatformCatalogueResult? = nil,
        policies: NotificationPoliciesResult? = nil
    ) -> SettingsState {
        guard let describe else { return .empty }
        return SettingsState(
            pane: pane,
            sections: describe.sections.map { row in
                SettingsSectionRow(
                    section: row.section,
                    layer: row.layer.rawValue,
                    value: row.value
                )
            },
            problems: describe.problems,
            live: describe.live,
            repos: repos,
            userPath: describe.user_path,
            catalogue: catalogue,
            policies: policies
        )
    }
}
