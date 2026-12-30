//! Mechanical M1 A3 split: the M96 slice-3 config-document helpers moved
//! out of `actors/registry_asp.rs` so both files stay under the 600-line
//! source budget (`braid-model/tests/source_file_budget.rs`). Public paths
//! are unchanged: `registry.rs` imports these helpers from here.

use crate::actors::effects::Effect;
use crate::state::DaemonState;
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

/// Applies one reloaded `BraidConfig` the way the M14 watcher arm does
/// (M14 T3/A2): deduplicate self-writes, apply, wake subscribers with the
/// authoritative `config.changed` push. Returns whether the live config
/// changed. Shared by the watcher arm and the M96 slice-3 document seam
/// (`config.import`/`config.reset` apply the same way — live, no restart).
pub(crate) async fn apply_reloaded_config(
    st: &mut DaemonState,
    effects: &mpsc::Sender<Effect>,
    config: braid_model::BraidConfig,
) -> bool {
    let changed = st.config != config;
    if changed {
        st.config = config;
        st.invalidate_discovery_cache();
        st.mark_dashboard_changed();
        // M51 T3 (`docs/milestones/M51.md`): `config.changed` is the
        // authoritative push; it carries the auto-download flag so
        // the extension can act without the deprecated payload-less
        // shape. Field layout mirrors the v2 shim's event data
        // (`shim.rs`: keys + auto_download_zip), so the v1 line and
        // the v2 envelope agree.
        let event = serde_json::json!({
            "type": "config.changed",
            "keys": ["auto_download_zip", "spotlight_indexing"],
            "auto_download_zip": st.config.auto_download_zip,
            // M100 T3 (`docs/milestones/M100.md`): the app's Spotlight
            // indexer re-syncs on a reload/import flip through this push.
            "spotlight_indexing": st.config.spotlight_indexing,
        });
        if let Ok(json) = serde_json::to_string(&event) {
            let _ = effects.send(Effect::PushJson(json)).await;
        }
    }
    changed
}

/// M96 slice 3 (`docs/milestones/M96.md` T4: "Import/export settings;
/// reset."): the document write seam's actor arm. The handler layer
/// already parsed and validated the document through the loader, so the
/// actor (1) computes the honest changed-keys answer against the live
/// state, (2) persists the document verbatim through the executor — the
/// file keeps its own shape and comments, and v2-only sections survive
/// where the whole-document projection would drop them — and (3) applies
/// the projection exactly like the M14 reload does (self-write-safe, live,
/// no restart — A2), answering the caller once the durable write landed.
pub(crate) async fn config_document_arm(
    st: &mut DaemonState,
    effects: &mpsc::Sender<Effect>,
    config: braid_model::config_v2::ConfigV2,
    document: String,
    path: Option<PathBuf>,
    reply: oneshot::Sender<Result<Vec<String>, String>>,
) {
    let projected = config.to_v1();
    let changed = braid_model::config_v2::config_changed_keys(&st.config, &projected);
    let (tx, rx) = oneshot::channel();
    let _ = effects
        .send(Effect::WriteConfigDocument {
            path: path.or_else(|| st.config_path.clone()),
            document,
            reply: tx,
        })
        .await;
    match rx.await {
        Ok(Ok(())) => {
            apply_reloaded_config(st, effects, projected).await;
            let _ = reply.send(Ok(changed));
        }
        Ok(Err(err)) => {
            let _ = reply.send(Err(err));
        }
        Err(_) => {
            let _ = reply.send(Err(
                "effects executor dropped the document write".to_string()
            ));
        }
    }
}
