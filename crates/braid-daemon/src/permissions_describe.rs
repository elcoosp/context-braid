//! The permissions center's describe assembly (M97, `docs/milestones/M97.md`):
//! turns one fresh probe run into the `permissions.describe` answer — the
//! T1 per-permission catalogue (status, why, what stops working, the
//! System Settings deep link), the T2 stale-grant flag against the M22
//! update state, and the ledger re-confirmation that clears the flag.
//!
//! Seam ownership: the probe states come from the M60 `PermissionProbe`
//! (the platform bundle's real probe on macOS, the scripted fake
//! elsewhere), the remediation from the M60 `PermissionManager::remediation`
//! map (one deep-link source of truth), the staleness from the run dir's
//! grant ledger + `update-state.json`. Every `permissions.describe` call
//! re-probes — the app's on-return refresh (A1) is served live state,
//! never a cache.

use crate::permissions_ledger::{PermissionsLedger, read_ledger, record_grants};
use anyhow::Context as _;
use braid_proto::v2::{
    PermissionEntry, PermissionKind, PermissionState, PermissionsDescribeResult,
};
use std::path::{Path, PathBuf};

/// Maps the platform probe's tri-state onto the wire enum (a plain match
/// — both types are foreign to this crate, so no `From` impl exists).
fn wire_state(state: braid_platform::PermissionState) -> PermissionState {
    match state {
        braid_platform::PermissionState::Granted => PermissionState::Granted,
        braid_platform::PermissionState::Denied => PermissionState::Denied,
        braid_platform::PermissionState::Unknown => PermissionState::Unknown,
    }
}

/// The raw probe answer the registry arm hands the router (cheap syscall
/// reads on the actor; the run-dir file work happens in the router's
/// blocking task — INV-01).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeAnswer {
    /// Epoch millis of the probe run (the platform clock).
    pub checked_at_ms: u64,
    /// One state per tracked kind, in kind order.
    pub states: Vec<(PermissionKind, PermissionState)>,
    /// The private run dir the ledger and the M22 update state live in —
    /// derived on the actor from the daemon's socket path (the doctor
    /// `fix.rs` convention), so the router's blocking task never touches
    /// actor state.
    pub run_dir: PathBuf,
}

/// The actor-side probe step: re-probes every tracked kind now (A1's live
/// re-check — `permissions.describe` never serves cached state). The run
/// dir derives from the socket path the daemon config pins.
#[must_use]
pub fn permissions_probe(
    probe: &dyn braid_platform::PermissionProbe,
    clock: &dyn braid_platform::Clock,
    socket_path: &str,
) -> ProbeAnswer {
    let kinds = [
        (
            PermissionKind::Accessibility,
            braid_platform::PermissionKind::Accessibility,
        ),
        (
            PermissionKind::ScreenRecording,
            braid_platform::PermissionKind::ScreenRecording,
        ),
        // M111 T3: the notification-authorization row rides the same
        // catalogue — the center is the "clear UI" half of the milestone's
        // authorization-state handling.
        (
            PermissionKind::Notifications,
            braid_platform::PermissionKind::Notifications,
        ),
    ];
    ProbeAnswer {
        checked_at_ms: clock.now_millis(),
        states: kinds
            .into_iter()
            .map(|(wire, platform)| (wire, wire_state(probe.state(platform))))
            .collect(),
        run_dir: run_dir_from_socket(socket_path),
    }
}

/// The private run directory from the daemon's socket path — the doctor
/// `fix.rs` convention (`run/braid.sock` → the run dir), so the ledger
/// and the M22 update state land beside the socket the doctor reads.
#[must_use]
pub fn run_dir_from_socket(socket_path: &str) -> PathBuf {
    Path::new(socket_path)
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

/// Why the cockpit needs each permission (M97 T1: "why needed").
const WHY: &[(PermissionKind, &str)] = &[
    (
        PermissionKind::Accessibility,
        "Window-title reads map agent tabs to repositories and drive window focus.",
    ),
    (
        PermissionKind::ScreenRecording,
        "Window enumeration reads other apps' window names during discovery.",
    ),
    // M111 T3: the alert delivery path explains itself in the center.
    (
        PermissionKind::Notifications,
        "Agent alerts (attention needed, task finished, CI failed) are delivered as system notifications.",
    ),
];

/// What stops working without each permission (M97 A2: the documented
/// reduced-mode behaviour, one sentence per degraded surface).
const DEGRADES: &[(PermissionKind, &[&str])] = &[
    (
        PermissionKind::Accessibility,
        &[
            "Tab-to-repo matching falls back to browser-tab signals only — no editor-window evidence.",
            "Window focus and cycling cannot target editor windows.",
        ],
    ),
    (
        PermissionKind::ScreenRecording,
        &[
            "Editor window titles are unavailable; matching degrades to process names only.",
            "The cockpit cannot cycle across project windows reliably.",
        ],
    ),
    // M111 T3/A1: the honest reduced-mode answer — delivery keeps trying
    // (the daemon's routing never crashes), but nothing reaches the user.
    (
        PermissionKind::Notifications,
        &[
            "Agent alerts are not delivered; the session surfaces stay quiet about finished work.",
            "The M110 policy engine's escalations have no user-visible channel.",
        ],
    ),
];

/// The router-side finalize: ledger + update state are read (and fresh
/// grants are re-confirmed) here — run-dir file work off the actor
/// (INV-01), exactly like the `config.*` file reads.
///
/// # Errors
///
/// Returns an error when the ledger or the update state exists but is
/// unreadable — a corrupted staleness input is surfaced, never silently
/// ignored (INV-15: the flag is evidence; corrupted evidence is not the
/// same as no evidence).
pub fn finalize(answer: &ProbeAnswer, run_dir: &Path) -> anyhow::Result<PermissionsDescribeResult> {
    let update_applied_ms = crate::update::read_update_state(run_dir)
        .context("update state unreadable")?
        .filter(|state| state.status == crate::update::UpdateOutcome::Applied)
        .map(|state| u64::try_from(state.epoch_ms).unwrap_or(u64::MAX));
    let ledger: PermissionsLedger = read_ledger(run_dir)
        .context("permission ledger unreadable")?
        .unwrap_or_default();

    let mut permissions = Vec::with_capacity(answer.states.len());
    let mut granted = Vec::new();
    for (kind, state) in &answer.states {
        let remediation = braid_platform::PermissionManager::remediation(match kind {
            PermissionKind::Accessibility => braid_platform::PermissionKind::Accessibility,
            PermissionKind::ScreenRecording => braid_platform::PermissionKind::ScreenRecording,
            PermissionKind::Notifications => braid_platform::PermissionKind::Notifications,
        });
        // T2: positive evidence only — a grant observed before the latest
        // applied update is stale until this run re-confirms it; unknown
        // and denied are never stale (INV-15).
        let stale = *state == PermissionState::Granted
            && update_applied_ms.is_some_and(|applied| {
                ledger
                    .last_confirmed_granted_ms
                    .get(kind_id(*kind))
                    .is_some_and(|confirmed| *confirmed < applied)
            });
        if *state == PermissionState::Granted {
            granted.push(kind_id(*kind).to_string());
        }
        // The TCC re-grant remedy text names window tracking — only the
        // TCC kinds take it; the notification row keeps its own grant
        // remedy (M111 T3).
        let guidance_key = if stale
            && matches!(
                kind,
                PermissionKind::Accessibility | PermissionKind::ScreenRecording
            ) {
            "remedy.tcc.stale".to_string()
        } else {
            remediation.guidance_key.to_string()
        };
        permissions.push(PermissionEntry {
            kind: *kind,
            state: *state,
            why: why(*kind).to_string(),
            degrades: degrades(*kind).iter().map(|s| (*s).to_string()).collect(),
            guidance_key,
            deep_link: remediation.deep_link.to_string(),
            stale,
        });
    }
    record_grants(run_dir, &granted, answer.checked_at_ms)
        .context("permission ledger write failed")?;
    Ok(PermissionsDescribeResult {
        checked_at_ms: answer.checked_at_ms,
        permissions,
    })
}

/// The wire id for a kind (the ledger key — stable across releases).
#[must_use]
pub fn kind_id(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Accessibility => "accessibility",
        PermissionKind::ScreenRecording => "screen_recording",
        PermissionKind::Notifications => "notifications",
    }
}

/// The kind's why-sentence.
#[must_use]
pub fn why(kind: PermissionKind) -> &'static str {
    WHY.iter()
        .find(|(candidate, _)| candidate == &kind)
        .map_or("", |(_, why)| why)
}

/// The kind's reduced-mode sentences (A2).
#[must_use]
pub fn degrades(kind: PermissionKind) -> &'static [&'static str] {
    DEGRADES
        .iter()
        .find(|(candidate, _)| candidate == &kind)
        .map_or(&[] as &[&str], |(_, list)| list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_platform::FakePermissionProbe;

    #[test]
    fn catalogue_is_complete_for_every_kind() {
        for (wire, platform) in [
            (
                PermissionKind::Accessibility,
                braid_platform::PermissionKind::Accessibility,
            ),
            (
                PermissionKind::ScreenRecording,
                braid_platform::PermissionKind::ScreenRecording,
            ),
            // M111 T3: the notification row joins the catalogue with the
            // same completeness bar as the TCC kinds.
            (
                PermissionKind::Notifications,
                braid_platform::PermissionKind::Notifications,
            ),
        ] {
            assert!(!why(wire).is_empty(), "every kind says why it is needed");
            assert!(
                !degrades(wire).is_empty(),
                "A2: every kind documents its reduced-mode behaviour"
            );
            let remediation = braid_platform::PermissionManager::remediation(platform);
            assert!(
                remediation
                    .deep_link
                    .starts_with("x-apple.systempreferences:")
            );
            assert!(
                remediation.guidance_key.starts_with("remedy.tcc.")
                    || remediation
                        .guidance_key
                        .starts_with("remedy.notifications."),
                "the guidance key rides the localized remedy catalogue: {}",
                remediation.guidance_key
            );
        }
    }

    #[test]
    fn staleness_needs_grant_and_predates_update() -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("braid-m97-finalize-")
            .tempdir()?;
        let run_dir = dir.path().to_path_buf();
        let socket = run_dir.join("braid.sock").to_string_lossy().into_owned();
        let probe = FakePermissionProbe::default();
        probe.set_state(
            braid_platform::PermissionKind::Accessibility,
            braid_platform::PermissionState::Granted,
        );
        // No update state → never stale.
        let answer = permissions_probe(&probe, &FixedClock(7_000), &socket);
        assert_eq!(
            answer.run_dir, run_dir,
            "the run dir derives from the socket"
        );
        let described = finalize(&answer, &run_dir)?;
        assert!(!described.permissions[0].stale);
        // The grant was re-confirmed by the describe above.
        let ledger = read_ledger(&run_dir)?.expect("the grant was recorded");
        assert_eq!(
            ledger.last_confirmed_granted_ms.get("accessibility"),
            Some(&7_000)
        );
        // An update applied after the confirmation → the next probe run
        // flags the grant stale (granted + predates the update).
        crate::update::write_update_state(
            &run_dir,
            &crate::update::UpdateState {
                status: crate::update::UpdateOutcome::Applied,
                version: "0.5.0-beta.2".to_string(),
                epoch_ms: 9_000,
            },
        )?;
        let answer = permissions_probe(&probe, &FixedClock(10_000), &socket);
        let described = finalize(&answer, &run_dir)?;
        assert!(
            described.permissions[0].stale,
            "granted at 7_000, update applied at 9_000 → stale until re-confirmed"
        );
        assert_eq!(described.permissions[0].guidance_key, "remedy.tcc.stale");
        // This run re-confirmed at 10_000 — the next answer is fresh.
        let answer = permissions_probe(&probe, &FixedClock(11_000), &socket);
        let described = finalize(&answer, &run_dir)?;
        assert!(!described.permissions[0].stale);
        Ok(())
    }

    struct FixedClock(u64);

    impl braid_platform::Clock for FixedClock {
        fn now_millis(&self) -> u64 {
            self.0
        }
    }
}
