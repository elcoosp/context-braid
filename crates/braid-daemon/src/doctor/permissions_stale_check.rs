//! The M97 stale-grant doctor check (T2, `docs/milestones/M97.md`:
//! "Detect 'granted but stale after update' and guide re-grant; link into
//! `doctor`."). Split from `checks.rs` (source-file budget), the
//! `drop_transports_check.rs` convention.

use super::checks::result;
use super::{CheckResult, CheckStatus, DoctorContext};
use braid_platform::{PermissionKind, PermissionState};

/// M97 T2 (`docs/milestones/M97.md`: "Detect 'granted but stale after
/// update' and guide re-grant; link into `doctor`."): the grant ledger
/// against the M22 update state — a still-granted permission whose last
/// probe confirmation predates the latest applied update may have been
/// reset by the re-sign (the M0 ad-hoc signature finding). The center's
/// `permissions.describe` re-confirms grants on every read, so a stale
/// flag here means the daemon has not re-probed since the update. The
/// evidence lives in the private run dir (the socket's parent, the fix
/// convention); a corrupted ledger or update state is surfaced, never
/// silently ignored (INV-15: evidence, not guesses).
pub(super) fn permissions_stale(context: &DoctorContext) -> CheckResult {
    let run_dir = super::fix::run_dir(context);
    let kinds = [
        PermissionKind::Accessibility,
        PermissionKind::ScreenRecording,
    ];
    let update = match crate::update::read_update_state(&run_dir) {
        Ok(update) => update,
        Err(error) => {
            return result(
                "tcc.stale",
                CheckStatus::Warn,
                format!("the update state is unreadable: {error}"),
            );
        }
    };
    let ledger = match crate::permissions_ledger::read_ledger(&run_dir) {
        Ok(ledger) => ledger,
        Err(error) => {
            return result(
                "tcc.stale",
                CheckStatus::Warn,
                format!("the permission grant ledger is unreadable: {error}"),
            );
        }
    };
    // A stale grant needs positive evidence on both sides: the probe still
    // answers granted AND the last confirmation predates the applied
    // update. Nothing granted → nothing to check (honest Skip). The ledger
    // keys are the describe's `kind_id` vocabulary (the wire ids), not the
    // doctor check ids.
    let ledger_key = |kind: PermissionKind| -> &'static str {
        let wire = match kind {
            PermissionKind::Accessibility => braid_proto::v2::PermissionKind::Accessibility,
            PermissionKind::ScreenRecording => braid_proto::v2::PermissionKind::ScreenRecording,
            // M111 T3: the ledger key exists for every catalogue kind; the
            // audit itself stays TCC-scoped (the check id is `tcc.stale` —
            // re-sign resets, not notification re-prompts).
            PermissionKind::Notifications => braid_proto::v2::PermissionKind::Notifications,
        };
        crate::permissions_describe::kind_id(wire)
    };
    let mut stale = Vec::new();
    let mut granted = Vec::new();
    let applied = update
        .filter(|state| state.status == crate::update::UpdateOutcome::Applied)
        .map(|state| u64::try_from(state.epoch_ms).unwrap_or(u64::MAX));
    for kind in kinds {
        if probe_state(context, kind) != PermissionState::Granted {
            continue;
        }
        granted.push(kind.check_id());
        let confirmed = ledger
            .as_ref()
            .and_then(|ledger| ledger.last_confirmed_granted_ms.get(ledger_key(kind)));
        if let (Some(applied_ms), Some(confirmed_ms)) = (applied, confirmed)
            && *confirmed_ms < applied_ms
        {
            stale.push(kind.check_id());
        }
    }
    if granted.is_empty() {
        return result(
            "tcc.stale",
            CheckStatus::Skipped,
            "no granted permission to check for staleness",
        );
    }
    if stale.is_empty() {
        return result(
            "tcc.stale",
            CheckStatus::Pass,
            format!(
                "{} confirmed after the latest applied update (or none applied)",
                granted.join(", ")
            ),
        );
    }
    result(
        "tcc.stale",
        CheckStatus::Warn,
        format!(
            "{} last confirmed before the latest applied update — re-grant if window \
             tracking misbehaves (the center re-confirms on its next read)",
            stale.join(", ")
        ),
    )
}

/// The probe answer for one kind (the doctor context's handle).
fn probe_state(context: &DoctorContext, kind: PermissionKind) -> PermissionState {
    context.handles.permissions.state(kind)
}
