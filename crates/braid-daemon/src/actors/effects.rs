//! The effects executor (M10 T2, `docs/milestones/M10.md`): the I/O adapter
//! task that performs focus activation, push broadcasts and configuration
//! persistence off the registry actor loop. Reply-carrying effects answer
//! their caller only after the I/O completed, so client-visible latency
//! includes the real work (deterministic for tests).

use crate::actors::supervisor::shutdown_signal;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_platform::PlatformHandles;
use braid_store::{BraidStore, WriteOp};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use tracing::{debug, warn};

/// One I/O side effect the registry actor emits; the effects executor task
/// performs it (M10 T2: "I/O adapters are separate tasks"). Effects that
/// produce a result carry the caller's reply channel, so the reply is only
/// sent after the I/O actually happened.
pub enum Effect {
    /// Activate the browser app and push the routed `browser_command`
    /// (focus semantics of the M0 `focus_tab`). `profile_id` scopes the
    /// pushed command to one browser profile (M46 T2).
    FocusBrowser {
        browser: String,
        profile_id: String,
        window_id: i64,
        tab_id: i64,
    },
    /// Focus the favorite editor window by title.
    FocusEditor { favorite: String, title: String },
    /// Broadcast a legacy JSON payload to push subscribers.
    PushJson(String),
    /// Atomically persist the daemon configuration, then answer the caller
    /// with the changed keys (empty for plain persists). The config is
    /// boxed: M66's multi-root catalogue fields pushed the payload past the
    /// `large_enum_variants` threshold.
    PersistConfig {
        config: Box<BraidConfig>,
        path: Option<PathBuf>,
        keys: Vec<String>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    /// Open a repository in the favorite editor, then answer the caller.
    OpenEditor {
        favorite: String,
        path: PathBuf,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Open a repository through a user-defined editor's launch argv
    /// (M59 T3): the `{path}` substitution already happened at the emit
    /// site, so the executor spawns the argv directly — never a shell.
    OpenEditorCommand {
        argv: Vec<String>,
        path: PathBuf,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Open a repository in the terminal, then answer the caller.
    OpenTerminal {
        path: PathBuf,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// M13 T2: apply one batch of durable mirror ops to the store
    /// (fire-and-forget; failures are logged, never crash the executor).
    StoreBatch { ops: Vec<WriteOp> },
    /// M13 T2 test/operator barrier: completes after every previously queued
    /// [`Effect::StoreBatch`] has been applied.
    StoreFlush {
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// The effects executor (M10 T2): the I/O adapter that performs focus
/// activation, pushes and persistence. Reply-carrying effects answer their
/// caller only after the I/O completed, so client-visible latency includes
/// the real work (deterministic for tests). Since M13 T2 the executor also
/// owns the optional durable store and applies every [`Effect::StoreBatch`]
/// through `write_batch` (single writer semantics off the actor loop).
pub(crate) async fn effects_executor(
    mailbox: Arc<Mutex<mpsc::Receiver<Effect>>>,
    platform: PlatformHandles,
    push_tx: broadcast::Sender<String>,
    store: Option<Arc<dyn BraidStore>>,
    shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let mut shutdown = shutdown;
    loop {
        let effect = tokio::select! {
            () = shutdown_signal(&mut shutdown) => {
                debug!("effects executor draining on shutdown");
                return Ok(());
            }
            effect = async { mailbox.lock().await.recv().await } => match effect {
                Some(effect) => effect,
                None => return Ok(()),
            },
        };
        match effect {
            Effect::FocusBrowser {
                browser,
                profile_id,
                window_id,
                tab_id,
            } => {
                platform.activator.activate_browser_app(&browser);
                // M46 T2: the pushed command names its (browser, profile_id)
                // target; the §7/H-019 routing double-checks both fields.
                let cmd = serde_json::json!({
                    "type": "browser_command",
                    "browser": browser,
                    "profile_id": profile_id,
                    "commands": [{
                        "action": "focus_tab",
                        "profile_id": profile_id,
                        "window_id": window_id,
                        "tab_id": tab_id,
                    }]
                });
                if let Ok(json) = serde_json::to_string(&cmd) {
                    let _ = push_tx.send(json);
                }
            }
            Effect::FocusEditor { favorite, title } => {
                platform
                    .activator
                    .focus_specific_editor_window(&favorite, &title);
            }
            Effect::PushJson(json) => {
                let _ = push_tx.send(json);
            }
            Effect::PersistConfig {
                config,
                path,
                keys,
                reply,
            } => {
                let config = *config;
                // M14 T2/T3: the daemon owns the canonical file and writes
                // the v2 format — comment-preserving per-key edits when the
                // changed keys are known, a whole v2 document otherwise.
                let result = match &path {
                    Some(path) => {
                        braid_model::config_v2::persist_v1_projection(path, &config, &keys)
                    }
                    None => BraidConfig::config_path().and_then(|user_path| {
                        braid_model::config_v2::persist_v1_projection(&user_path, &config, &keys)
                    }),
                };
                let _ = reply.send(result.map(|()| keys).map_err(|err| format!("{err:#}")));
            }
            Effect::OpenEditor {
                favorite,
                path,
                reply,
            } => {
                let result = platform.activator.open_in_favorite_editor(&favorite, &path);
                // M29 T3: the launch failure surfaces as §9 `E5000` so the
                // error envelope carries the registry title/remedy.
                let _ = reply
                    .send(result.map_err(|err| format!("E5000: editor launch failed: {err:#}")));
            }
            Effect::OpenEditorCommand { argv, path, reply } => {
                let result = platform.activator.open_editor_command(&argv, &path);
                let _ = reply
                    .send(result.map_err(|err| format!("E5000: editor launch failed: {err:#}")));
            }
            Effect::OpenTerminal { path, reply } => {
                platform.activator.open_in_terminal(&path.to_string_lossy());
                let _ = reply.send(Ok(()));
            }
            Effect::StoreBatch { ops } => {
                if let Some(store) = &store
                    && let Err(err) = store.write_batch(&ops)
                {
                    warn!("durable store batch failed: {err:#}");
                }
            }
            Effect::StoreFlush { reply } => {
                // Ordering barrier: the executor processes effects in order,
                // so answering here means every prior batch was applied.
                let _ = reply.send(Ok(()));
            }
        }
    }
}
