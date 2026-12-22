//! The permissions family's routing and handler (M97, `docs/milestones/M97.md`):
//! `permissions.describe` — the permissions center's honest read over the
//! M60 permission seam. A own-file family router like the M96
//! `settings_router.rs` split, so the M1 A3 source budget holds without
//! growing `mod.rs`. One read today; the family grows with the
//! permission surface (the JIT request policy stays platform-side — the
//! daemon probes preflight-only, it never prompts).

use crate::actors::daemon::RegistryHandle;
use crate::protocol_v2::{RouteOutcome, V2Error, params, result_envelope};
use anyhow::Context as _;
use braid_proto::v2::{PermissionsDescribeParams, PermissionsDescribeResult};

/// Routes the permissions family (M97): the center's one read.
pub(crate) async fn route_permissions(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
) -> Result<RouteOutcome, V2Error> {
    match method {
        // M97 T1 (`docs/milestones/M97.md`): "Show per-permission status,
        // why needed, what stops working, a 'Grant' button with the right
        // System Settings deep link, and live re-check on return." — the
        // fresh probe rides the actor; the run-dir ledger + update state
        // are the router's blocking work (INV-01, the `config.export`
        // convention).
        "permissions.describe" => {
            let _: PermissionsDescribeParams = params(raw_params)?;
            let result = handle_permissions_describe(registry).await?;
            result_envelope(v, id, &result)
        }
        // The family router only ever sees its own methods (the mod.rs
        // arm dispatches the family list); anything else is the coded
        // `E3002` rejection — same answer as the catch-all, no panic.
        other => Err(V2Error::new(
            crate::protocol_v2::codes::UNKNOWN_METHOD,
            format!("unknown method '{other}' (see docs/protocol/v2.md §5)"),
        )),
    }
}

/// `permissions.describe` (M97 T1/T2): the fresh probe answer finalized
/// with the staleness rule — a grant observed before the latest applied
/// update is flagged for re-grant guidance, and the run re-confirms
/// still-held grants into the ledger (the flag clears on the next
/// answer, positive evidence only). The file reads run off the actor
/// (INV-01); the run dir rides the probe answer (the daemon's socket
/// parent, the doctor `fix.rs` convention).
pub(crate) async fn handle_permissions_describe(
    registry: &RegistryHandle,
) -> Result<PermissionsDescribeResult, V2Error> {
    let answer = registry.permissions_probe().await.map_err(V2Error::from)?;
    let run_dir = answer.run_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::permissions_describe::finalize(&answer, &run_dir)
    })
    .await
    .context("permissions.describe task failed")?
    .map_err(V2Error::from)?;
    Ok(result)
}
