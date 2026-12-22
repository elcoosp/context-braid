//! The shortcuts family's routing and handlers (M98, `docs/milestones/M98.md`):
//! `shortcuts.describe` (the pane's honest read) and `shortcuts.set` (the
//! per-binding write seam). An own-file family router like the M96
//! `settings_router.rs` split, so the M1 A3 source budget holds without
//! growing `mod.rs`.

use crate::actors::daemon::RegistryHandle;
use crate::protocol_v2::{RouteOutcome, V2Error, params, result_envelope};
use anyhow::Context as _;
use braid_proto::v2::{
    ShortcutsDescribeParams, ShortcutsDescribeResult, ShortcutsSetParams, ShortcutsSetResult,
};
use std::path::PathBuf;

/// Routes the shortcuts family (M98): the describe read and the set write.
pub(crate) async fn route_shortcuts(
    v: u16,
    id: &str,
    method: &str,
    raw_params: &serde_json::Value,
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
) -> Result<RouteOutcome, V2Error> {
    match method {
        // M98 T1/T3 (`docs/milestones/M98.md`): the action catalogue with
        // its locale keys (A1) and Raycast instructions (T3), plus the
        // effective bindings. The file reads run off the actor (INV-01,
        // the `config.describe` convention).
        "shortcuts.describe" => {
            let _: ShortcutsDescribeParams = params(raw_params)?;
            let result = handle_shortcuts_describe(user_path).await?;
            result_envelope(v, id, &result)
        }
        // M98 T2/T3: the per-binding write — the edit validates and
        // conflict-checks before anything moves (A2), then lands through
        // the same document seam `config.import` persists through
        // (verbatim, live, no restart).
        "shortcuts.set" => {
            let p: ShortcutsSetParams = params(raw_params)?;
            let result = handle_shortcuts_set(registry, user_path, &p).await?;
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

/// `shortcuts.describe` (M98 T1/T3): the layered read over the
/// session-pinned user file (the same view `config.describe` renders) —
/// the catalogue, the effective bindings and the section's validation
/// problems.
pub(crate) async fn handle_shortcuts_describe(
    user_path: Option<&PathBuf>,
) -> Result<ShortcutsDescribeResult, V2Error> {
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let result = tokio::task::spawn_blocking(move || crate::shortcuts_describe::finalize(&user))
        .await
        .context("shortcuts.describe task failed")?
        .map_err(V2Error::from)?;
    Ok(result)
}

/// `shortcuts.set` (M98 T2/T3): upserts or removes one binding. The edit
/// runs off the actor (INV-01): the raw user document is read, the
/// binding lands comment-preservingly in canonical form, and the coded
/// rejections (`E3004` unknown action / grammar violation / duplicate
/// conflict, `E3003` unparseable document) fire before anything moves
/// (A2: conflicts flagged before saving). The accepted document rides the
/// M96 document seam — loader-parsed, persisted verbatim, applied live —
/// and the answer carries the read-back binding (INV-15).
pub(crate) async fn handle_shortcuts_set(
    registry: &RegistryHandle,
    user_path: Option<&PathBuf>,
    p: &ShortcutsSetParams,
) -> Result<ShortcutsSetResult, V2Error> {
    let user = user_path
        .cloned()
        .unwrap_or_else(crate::server::user_config_path);
    let action = p.action.clone();
    let accelerator = p.accelerator.clone();
    let (config, persisted, binding) = tokio::task::spawn_blocking(move || {
        let raw = std::fs::read_to_string(&user).unwrap_or_default();
        let edited =
            braid_model::config_v2::set_shortcut_binding(&raw, &action, accelerator.as_deref())?;
        let (config, persisted) = braid_model::config_v2::parse_config_document(&edited)?;
        // The edit rejected unknown ids before anything moved, so the
        // params' action string IS the map key here — the read-back is
        // the effective value for exactly the id the caller named.
        let binding = config.shortcuts.global.get(&action).cloned();
        anyhow::Ok((config, persisted, binding))
    })
    .await
    .context("shortcuts.set edit task failed")?
    .map_err(V2Error::from)?;
    registry
        .import_config_document(config, persisted, user_path.cloned())
        .await
        .map_err(V2Error::from)?;
    Ok(ShortcutsSetResult { binding })
}
