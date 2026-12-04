//! The effects executor (M10 T2, `docs/milestones/M10.md`): the I/O adapter
//! task that performs focus activation, push broadcasts and configuration
//! persistence off the registry actor loop. Reply-carrying effects answer
//! their caller only after the I/O completed, so client-visible latency
//! includes the real work (deterministic for tests).

use crate::actors::supervisor::shutdown_signal;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_platform::PlatformHandles;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};
use tracing::debug;

/// One I/O side effect the registry actor emits; the effects executor task
/// performs it (M10 T2: "I/O adapters are separate tasks"). Effects that
/// produce a result carry the caller's reply channel, so the reply is only
/// sent after the I/O actually happened.
pub enum Effect {
    /// Activate the browser app and push the routed `browser_command`
    /// (focus semantics of the M0 `focus_tab`).
    FocusBrowser {
        browser: String,
        window_id: i64,
        tab_id: i64,
    },
    /// Focus the favorite editor window by title.
    FocusEditor { favorite: String, title: String },
    /// Broadcast a legacy JSON payload to push subscribers.
    PushJson(String),
    /// Atomically persist the daemon configuration, then answer the caller
    /// with the changed keys (empty for plain persists).
    PersistConfig {
        config: BraidConfig,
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
    /// Open a repository in the terminal, then answer the caller.
    OpenTerminal {
        path: PathBuf,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// The effects executor (M10 T2): the I/O adapter that performs focus
/// activation, pushes and persistence. Reply-carrying effects answer their
/// caller only after the I/O completed, so client-visible latency includes
/// the real work (deterministic for tests).
pub(crate) async fn effects_executor(
    mailbox: Arc<Mutex<mpsc::Receiver<Effect>>>,
    platform: PlatformHandles,
    push_tx: broadcast::Sender<String>,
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
                window_id,
                tab_id,
            } => {
                platform.activator.activate_browser_app(&browser);
                let cmd = serde_json::json!({
                    "type": "browser_command",
                    "browser": browser,
                    "commands": [{
                        "action": "focus_tab",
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
                let result = match &path {
                    Some(path) => config.save_to(path),
                    None => config.save(),
                };
                let _ = reply.send(result.map(|()| keys).map_err(|err| format!("{err:#}")));
            }
            Effect::OpenEditor {
                favorite,
                path,
                reply,
            } => {
                let result = platform.activator.open_in_favorite_editor(&favorite, &path);
                let _ = reply.send(result.map_err(|err| format!("{err:#}")));
            }
            Effect::OpenTerminal { path, reply } => {
                platform.activator.open_in_terminal(&path.to_string_lossy());
                let _ = reply.send(Ok(()));
            }
        }
    }
}
