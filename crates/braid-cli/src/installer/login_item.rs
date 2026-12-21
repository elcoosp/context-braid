//! M91 T1/T3 (`docs/milestones/M91.md`) — the `SMAppService`-managed daemon
//! agent plist.
//!
//! The installer no longer hand-writes
//! `~/Library/LaunchAgents/com.contextbraid.daemon.plist` (the v0.2.0
//! pattern with unthrottled `KeepAlive` and world-readable `/tmp` logs).
//! Instead every staged bundle embeds
//! `Contents/Library/LaunchAgents/`com.contextbraid.daemon.plist` — the
//! file `SMAppService.agent(plistName:)` registers (the Swift registrar in
//! `packages/swift-client/`BraidLaunch` pins the same name and compiles
//! against the real API on the CI macOS leg). Until the app registers the
//! agent, the installer bootstraps the same file through `launchctl`, so
//! supervision continues uninterrupted across the upgrade (T2's "keep
//! CLI/Raycast working during transition").
//!
//! The plist is fully deterministic and user-agnostic: the executable is
//! referenced through launchd's documented `BundleProgram` key (a path
//! relative to the bundle root), so the bytes are identical for every user
//! and every install path — the same byte-parity the M21 release bundle
//! requires. Logs are **not** routed by the plist at all: the daemon owns
//! the structured log pipeline (M15: private per-user dir, rotation,
//! redaction); stdout goes to the unified logging system instead of the
//! world-readable `/tmp/braidd.log` the v0.2.0 plist used.
//!
//! T3 tuning keys and the honest deviations:
//!
//! - `ThrottleInterval` (A3): launchd throttles the crash-restart loop to
//!   one restart per 10 s; together with the M18 crash-loop safe mode the
//!   daemon degrades instead of spinning.
//! - `ProcessType` `Background`: the daemon never competes with the UI.
//! - `AssociatedBundleIdentifiers`: the agent is attributed to
//!   `ContextBraid.app` in System Settings → Login Items (A1's "correct
//!   name/icon" comes from the app identity, not the agent plist).
//! - `SoftResourceLimits.NumberOfFiles` (INV-13): a bounded fd budget the
//!   supervisor enforces.
//! - **No CPU/RSS launchd keys**: `RLIMIT_CPU` is cumulative CPU time and
//!   would kill a healthy long-lived daemon; `RLIMIT_RSS` is unenforced on
//!   Darwin. Bounded resources are enforced in-process (INV-13, M13) and
//!   by the budgets gate (M27) instead — a deliberate, documented
//!   deviation from the T3 wording.

use std::path::Path;

/// The plist file name inside `Contents/Library/LaunchAgents/` — pinned by
/// the Swift `BraidLaunch.LoginItemService` constant (`plistName:` of
/// `SMAppService.agent`); the two sides must never drift.
pub const AGENT_PLIST_NAME: &str = "com.contextbraid.daemon.plist";

/// The launchd label — also the `launchctl bootout` service target the
/// migration and the uninstaller use.
pub const DAEMON_LABEL: &str = "com.contextbraid.daemon";

/// M91 A3: the crash-restart throttle launchd enforces between respawns.
pub const THROTTLE_INTERVAL_SECONDS: u32 = 10;

/// INV-13: the soft file-descriptor budget the supervisor enforces for the
/// daemon (raised above the launchd default so multi-root watchers fit).
pub const SOFT_FILE_LIMIT: u32 = 1024;

/// `Contents/Library/LaunchAgents/<AGENT_PLIST_NAME>` inside `bundle` —
/// the path `SMAppService.agent(plistName:)` registers and the installer
/// bootstraps through `launchctl`.
#[must_use]
pub fn embedded_agent_plist_path(bundle: &Path) -> std::path::PathBuf {
    bundle
        .join("Contents/Library/LaunchAgents")
        .join(AGENT_PLIST_NAME)
}

/// The byte-identical agent plist (A2 idempotency): relative program
/// reference, T3 tuning keys, no per-user paths, no `/tmp` log routing.
#[must_use]
pub fn agent_plist() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{DAEMON_LABEL}</string>
    <key>BundleProgram</key>
    <string>Contents/MacOS/braid</string>
    <key>ProgramArguments</key>
    <array>
        <string>daemon</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>RUST_LOG</key>
        <string>info</string>
    </dict>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ThrottleInterval</key>
    <integer>{THROTTLE_INTERVAL_SECONDS}</integer>
    <key>ProcessType</key>
    <string>Background</string>
    <key>AssociatedBundleIdentifiers</key>
    <array>
        <string>com.contextbraid.app</string>
    </array>
    <key>ExitTimeOut</key>
    <integer>15</integer>
    <key>SoftResourceLimits</key>
    <dict>
        <key>NumberOfFiles</key>
        <integer>{SOFT_FILE_LIMIT}</integer>
    </dict>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M91 T1/A1: the plist registers under the label every other seam
    /// (migration bootout, uninstaller, Swift registrar) targets.
    #[test]
    fn plist_carries_the_shared_label_and_program() {
        let plist = agent_plist();
        assert!(plist.contains(DAEMON_LABEL));
        // `BundleProgram` keeps the plist user-agnostic (byte-identical for
        // every install path — the M21 release-bundle parity requirement).
        assert!(plist.contains("<string>Contents/MacOS/braid</string>"));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(!plist.contains("/Users/"), "no per-user absolute paths");
    }

    /// M91 T3/A3: the tuning keys — throttle, `KeepAlive`, Background, app
    /// association, fd budget.
    #[test]
    fn plist_carries_the_t3_tuning_keys() {
        let plist = agent_plist();
        assert!(plist.contains("<key>ThrottleInterval</key>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("<string>Background</string>"));
        assert!(plist.contains("<key>AssociatedBundleIdentifiers</key>"));
        assert!(plist.contains("<key>SoftResourceLimits</key>"));
    }

    /// M91 why-this-matters: the plist never routes logs to world-readable
    /// `/tmp` — the M15 structured pipeline owns the log files.
    #[test]
    fn plist_never_routes_logs_to_tmp() {
        let plist = agent_plist();
        assert!(!plist.contains("/tmp/"));
        assert!(!plist.contains("StandardOutPath"));
        assert!(!plist.contains("StandardErrorPath"));
    }
}
