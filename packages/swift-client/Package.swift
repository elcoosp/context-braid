// swift-tools-version:5.9
// The Swift twin of `packages/client` (M90 T1, `docs/milestones/M90.md`):
// the typed protocol v2 client over the daemon's Unix-domain socket plus
// the shared UI/design layers the `apps/ContextBraid` app builds on.
// ADR 0020 §5: SwiftPM for the package, `xcodebuild` for the app project.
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
        .library(name: "BraidLaunch", targets: ["BraidLaunch"])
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
        .testTarget(
            name: "BraidClientTests",
            dependencies: ["BraidClient", "BraidDesign"],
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
        )
    ]
)
