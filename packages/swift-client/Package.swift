// swift-tools-version:6.0
// The Swift twin of `packages/client` (M90 T1, `docs/milestones/M90.md`):
// the typed protocol v2 client over the daemon's Unix-domain socket plus
// the shared UI/design layers the `apps/ContextBraid` app builds on.
// ADR 0020 §5: SwiftPM for the package, `xcodebuild` for the app project.
//
// M118 drift fix: the manifest header said 5.9 while every target used
// `.swiftLanguageMode(.v5)` — a PackageDescription 6.0-only API — so any
// Swift 6 toolchain refused the manifest outright. The header now states
// the version the settings were written for; the targets keep the v5
// language mode.
import PackageDescription

let package = Package(
    name: "swift-client",
    platforms: [
        // ADR 0020 §3: macOS 14 Sonoma is the minimum OS floor.
        .macOS(.v14)
    ],
    products: [
        .library(name: "BraidClient", targets: ["BraidClient"]),
        .library(name: "BraidUI", targets: ["BraidUI"]),
        .library(name: "BraidDesign", targets: ["BraidDesign"]),
        // M91 T1 (`docs/milestones/M91.md`): the login-item service — the
        // app-side SMAppService registrar the installer's embedded agent
        // plist pairs with.
        .library(name: "BraidLaunch", targets: ["BraidLaunch"]),
        // M118 T1 (`docs/milestones/M118.md`): the App Group snapshot the
        // app writes and the widget timelines read — the sans-WidgetKit
        // core (snapshot fold, store, timeline policy, redaction) the
        // `ContextBraidWidgets` extension builds on (ADR 0020 App targets:
        // widgets never open the socket; the snapshot cache is the seam).
        .library(name: "BraidWidgets", targets: ["BraidWidgets"]),
        // M118 T1: the App Intents the interactive widget buttons and the
        // Control Center pause control embed — shared by the app target
        // (the M117 Focus Filter keeps its system discovery) and the
        // widget extension (the same intent types, no duplication).
        .library(name: "BraidIntents", targets: ["BraidIntents"])
    ],
    targets: [
        .target(
            name: "BraidClient",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "BraidDesign",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "BraidUI",
            dependencies: ["BraidClient", "BraidDesign"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "BraidLaunch",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "BraidWidgets",
            dependencies: ["BraidClient"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .target(
            name: "BraidIntents",
            dependencies: ["BraidClient", "BraidWidgets"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        // The scripted-transport doubles the wire tests share (M24's fake
        // rule) — a package-internal target so the client suite and the
        // M118 widget suite script the same fake daemon.
        .target(
            name: "BraidTestSupport",
            dependencies: ["BraidClient"],
            path: "Tests/TestSupport",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .testTarget(
            name: "BraidClientTests",
            dependencies: ["BraidClient", "BraidDesign", "BraidUI", "BraidTestSupport"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        // M92 T1–T4 (`docs/milestones/M92.md`): the menu-bar derivation and
        // view-model tests — the off-AppKit core the `MenuBarExtra` renders.
        .testTarget(
            name: "BraidUITests",
            dependencies: ["BraidClient", "BraidUI", "BraidDesign"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        .testTarget(
            name: "BraidLaunchTests",
            dependencies: ["BraidLaunch"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        // M118 (`docs/milestones/M118.md`): the snapshot fold, store,
        // timeline policy and privacy redaction tests — the A1 budget and
        // T2 privacy rules pinned off-WidgetKit.
        .testTarget(
            name: "BraidWidgetsTests",
            dependencies: ["BraidClient", "BraidWidgets", "BraidTestSupport"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        // M118 T1: the widget action decisions (focus route, ack, mute
        // dialogs) the AppIntents `perform()` bodies execute.
        .testTarget(
            name: "BraidIntentsTests",
            dependencies: ["BraidClient", "BraidWidgets", "BraidIntents"],
            swiftSettings: [.swiftLanguageMode(.v5)]
        )
    ]
)
