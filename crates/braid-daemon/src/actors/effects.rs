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
    /// Atomically write one validated config document (M96 slice 3's
    /// `config.import`/`config.reset` write seam): the document is already
    /// loader-parsed and `ConfigV2::validate`-clean when the actor queues
    /// it, so the executor writes it verbatim (`write_atomic`) and answers
    /// the caller — the import keeps the document's own shape and comments
    /// instead of the whole-document projection (v2-only sections like
    /// `[mcp]` survive the round trip), and the path resolution mirrors
    /// `PersistConfig` (the session-pinned file, else the platform
    /// default).
    WriteConfigDocument {
        path: Option<PathBuf>,
        document: String,
        reply: oneshot::Sender<Result<(), String>>,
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
    /// Open a repository through the configured terminal's launch argv
    /// (M57 T4, `docs/milestones/M57.md`): the argv was built actor-side
    /// from the registry entry, the executor spawns it directly — never a
    /// shell. Replaces the hard-coded `open -a Terminal` path.
    OpenTerminalCommand {
        argv: Vec<String>,
        path: PathBuf,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Focus a terminal-backed session through the configured terminal's
    /// driver (M57 T1/T2): the executor runs the query → parse → act flow
    /// off the actor loop (INV-01) and answers with the honest-state
    /// [`braid_platform::terminal::FocusReport`]. The reply is `None` for
    /// the fire-and-forget jump decisions (`apply_focus_decision`).
    TerminalFocus {
        /// The configured terminal's registry id.
        terminal: String,
        /// The session's controlling tty, when known.
        tty: Option<String>,
        /// The session's process id, when the tty must be resolved from the
        /// process sweep first (M53 evidence).
        pid: Option<u32>,
        /// The remote host whose local `ssh <host>` tab hosts the session
        /// (M209 T2): the sweep classifies and matches before the driver
        /// runs.
        remote_host: Option<String>,
        reply: Option<oneshot::Sender<Result<braid_platform::terminal::FocusReport, String>>>,
    },
    /// M91 T4 ("Quit completely", `docs/milestones/M91.md`): flip the
    /// daemon shutdown watch. The production graceful-shutdown loop (the
    /// same loop SIGINT/SIGTERM drive) observes the flip and drains:
    /// persist → stop accepting → remove socket — a launchd-supervised
    /// daemon therefore exits cleanly instead of being killed.
    QuitDaemon,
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
    shutdown_tx: watch::Sender<bool>,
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
            Effect::QuitDaemon => {
                // M91 T4: the actor-side quit request arrives as an effect;
                // flipping the watch wakes the graceful-shutdown loop, which
                // persists, stops the accept loop and removes the socket.
                shutdown_tx.send_replace(true);
            }
            Effect::FocusBrowser {
                browser,
                profile_id,
                window_id,
                tab_id,
            } => {
                // M61 T2 (`docs/milestones/M61.md`): activation is verified
                // — poll the frontmost app inside the policy budget and
                // report honestly. The blocking verification runs here, off
                // the registry actor loop (INV-01); the wait between
                // observations is a real bounded sleep.
                let outcome = braid_platform::focus::run_verified_activation(
                    platform.windows.as_ref(),
                    platform.activator.as_ref(),
                    platform.clock.as_ref(),
                    &browser,
                    &braid_platform::focus::FocusPolicy::default(),
                    &mut |ms| std::thread::sleep(std::time::Duration::from_millis(ms)),
                );
                if !outcome.verified
                    && outcome.note == braid_platform::focus::VerificationNote::TimedOut
                {
                    // M61 A2: a failed focus is visible and actionable — a
                    // coded diagnostic rides the push channel, never a
                    // silent no-op.
                    warn!(
                        code = braid_platform::focus::FOCUS_ERROR_CODE,
                        browser = %browser,
                        attempts = outcome.attempts,
                        frontmost = ?outcome.observed_frontmost,
                        "browser focus not verified"
                    );
                    let report = serde_json::json!({
                        "type": "focus_report",
                        "browser": browser,
                        "profile_id": profile_id,
                        "verified": outcome.verified,
                        "code": outcome.code,
                        "note": outcome.note,
                        "attempts": outcome.attempts,
                        "frontmost": outcome.observed_frontmost,
                    });
                    if let Ok(json) = serde_json::to_string(&report) {
                        let _ = push_tx.send(json);
                    }
                }
                // M46 T2: the pushed command names its (browser, profile_id)
                // target; the §7/H-019 routing double-checks both fields.
                // M61 T3 ordering: the tab command rides only after the
                // bounded activation settle, so the extension raise happens
                // in an app that had its chance to come forward.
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
            Effect::WriteConfigDocument {
                path,
                document,
                reply,
            } => {
                // M96 slice 3: the import/reset seam's file write — the
                // validated document verbatim, atomically, off the actor
                // (INV-01). The path resolution mirrors `PersistConfig`.
                let result = match &path {
                    Some(path) => braid_model::config_v2::write_atomic(path, &document),
                    None => BraidConfig::config_path().and_then(|user_path| {
                        braid_model::config_v2::write_atomic(&user_path, &document)
                    }),
                };
                let _ = reply.send(result.map_err(|err| format!("{err:#}")));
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
            Effect::OpenTerminalCommand {
                argv,
                path: _,
                reply,
            } => {
                let result = platform.activator.focus_terminal_session(&argv);
                let _ = reply
                    .send(result.map_err(|err| format!("E5001: terminal launch failed: {err:#}")));
            }
            Effect::TerminalFocus {
                terminal,
                tty,
                pid,
                remote_host,
                reply,
            } => {
                // M57 T1/T2 (`docs/milestones/M57.md`): resolve the
                // configured terminal, address the session (tty directly,
                // pid through the M53 sweep, remote host through the
                // sweep's SSH classification — M209 T2) and run the driver
                // flow. The coded errors mirror the catalogue: `E3003` for
                // an unknown configured terminal, `E3004` for an
                // unaddressable target, `E5001` when even the fallback
                // failed.
                let outcome = terminal_focus_arm(&platform, &terminal, tty, pid, remote_host);
                if let Some(reply) = reply {
                    let _ = reply.send(outcome);
                } else {
                    debug!("fire-and-forget terminal focus: {outcome:?}");
                }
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

/// The M57 terminal-focus arm (`docs/milestones/M57.md` T1/T2): resolves
/// the configured terminal through the registry, addresses the session
/// (tty directly, pid through the M53 sweep, and — M209 T2 — a remote host
/// through the sweep's `ssh <host>` classification) and runs the driver
/// flow on the executor's schedule. Coded errors mirror the catalogue:
/// `E3003` for an unknown configured terminal, `E3004` for an
/// unaddressable target, `E5001` when the session raise and its fallback
/// both failed.
fn terminal_focus_arm(
    platform: &PlatformHandles,
    terminal: &str,
    tty: Option<String>,
    pid: Option<u32>,
    remote_host: Option<String>,
) -> Result<braid_platform::terminal::FocusReport, String> {
    use braid_model::remote_host::{RemoteHostId, match_ssh_sessions, ssh_session_from_argv};
    use braid_platform::terminal::{self, TerminalTarget};
    let entry =
        terminal::resolve_terminal(terminal).map_err(|reason| format!("E3003: {reason}"))?;
    let target = match (tty, pid, remote_host) {
        (Some(tty), _, _) => {
            // INV-11: untrusted process metadata is validated before it
            // reaches any driver; the rejection is a coded params error.
            terminal::sanitize_tty(&tty).map_err(|reason| format!("E3004: {reason}"))?;
            TerminalTarget::Tty(tty)
        }
        (None, Some(pid), _) => {
            let sample = platform
                .processes
                .snapshot()
                .into_iter()
                .find(|sample| sample.pid == pid)
                .ok_or_else(|| format!("E3004: process {pid} is not running"))?;
            let tty = sample
                .tty
                .clone()
                .ok_or_else(|| format!("E3004: process {pid} has no controlling terminal"))?;
            TerminalTarget::Tty(tty)
        }
        // M209 T2: the SSH-forwarded session has no local tty or pid — the
        // sweep classifies `ssh <host>` invocations and the matched session's
        // tty is the address (A1: "the correct local terminal"). An unknown
        // host or a headless session refuses honestly (INV-15).
        (None, None, Some(host)) => {
            let host_id = RemoteHostId::new(&host);
            let sessions: Vec<_> = platform
                .processes
                .snapshot()
                .iter()
                .filter_map(|sample| {
                    ssh_session_from_argv(sample.pid, sample.tty.as_deref(), &sample.args)
                })
                .collect();
            let matched = match_ssh_sessions(&host_id, &sessions).ok_or_else(|| {
                format!("E3004: no local ssh session for host '{host}' (M209 T2)")
            })?;
            let tty = matched.tty.ok_or_else(|| {
                format!("E3004: the ssh session for '{host}' has no controlling terminal")
            })?;
            // The sweep's tty is untrusted metadata — validated like any
            // caller-supplied one (INV-11).
            terminal::sanitize_tty(&tty).map_err(|reason| format!("E3004: {reason}"))?;
            TerminalTarget::Tty(tty)
        }
        (None, None, None) => {
            return Err("E3004: terminal.focus needs a tty, a pid or a remote_host".to_string());
        }
    };
    terminal::focus_session_entry(&*platform.activator, entry, &target)
        .map_err(|err| format!("E5001: {err}"))
}
