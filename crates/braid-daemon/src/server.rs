//! Unix-socket server: bounded line-delimited JSON protocol, host push
//! subscriptions with browser-scoped routing and the singleton daemon lock.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-1/WP-2): everything lives in the
//! private 0700 run directory (H-003/H-005) and lines are capped at 1 MiB
//! (H-007). M7 (`docs/milestones/M7.md`): both wire modes on one listener.
//! M10 (`docs/milestones/M10.md`): the accept loop drains cleanly on the
//! shutdown signal and every handler talks to the registry actor.

use crate::actors::daemon::{Daemon, RegistryHandle};
use crate::protocol_v2::SessionConfig;
use anyhow::Result;
use braid_model::BraidConfig;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, watch};
use tracing::{debug, error, info, warn};

pub mod connection;
mod connection_pumps;

use connection::handle_client;

fn prepare_socket_path(sock_path: &Path) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            // H-003: the run directory is private to the user (0700).
            let _ = fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)); // best-effort filesystem hygiene; failure is non-fatal.
        }
    }
    Ok(())
}

#[cfg(unix)]
fn leave_migration_symlink(sock_path: &Path) {
    // H-003: old clients connect to `/tmp/braid.sock`; leave a best-effort
    // symlink there for one release. Never overwrite an existing file.
    let legacy = Path::new("/tmp/braid.sock");
    if !legacy.exists()
        && let Err(err) = std::os::unix::fs::symlink(sock_path, legacy)
    {
        debug!("could not leave /tmp/braid.sock migration symlink: {err}");
    }
}

/// Serves IPC clients on an already-bound listener (test seam for
/// `run_daemon`; the H-020 accept resilience lives here).
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve(listener: UnixListener, registry: RegistryHandle) -> Result<()> {
    serve_with_session_config(listener, registry, SessionConfig::default()).await
}

/// Like [`serve`] but with an explicit [`SessionConfig`] (test seam: shrink
/// the heartbeat interval for REQ-015 conformance tests).
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve_with_session_config(
    listener: UnixListener,
    registry: RegistryHandle,
    session_config: SessionConfig,
) -> Result<()> {
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    serve_with_shutdown(listener, registry, shutdown_rx, session_config).await
}

/// Serves IPC clients until the shutdown signal fires (M10 T3): the accept
/// loop drains — it stops accepting and returns, leaving already-accepted
/// connection tasks to finish their in-flight replies.
///
/// # Errors
///
/// Returns an error when the listener itself fails permanently.
pub async fn serve_with_shutdown(
    listener: UnixListener,
    registry: RegistryHandle,
    mut shutdown: watch::Receiver<bool>,
    session_config: SessionConfig,
) -> Result<()> {
    // H-020: accept errors (EMFILE, ECONNABORTED, …) log and back off instead
    // of terminating the daemon.
    let mut backoff_ms: u64 = 50;
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                info!("accept loop draining on shutdown");
                return Ok(());
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    backoff_ms = 50;
                    let registry = registry.clone();
                    let session_config = session_config.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_client(stream, registry, session_config).await {
                            error!("client loop failed: {e:#}");
                        }
                    });
                }
                Err(err) => {
                    error!("accept failed: {err}; retrying in {backoff_ms}ms");
                    tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                    backoff_ms = (backoff_ms * 2).min(2_000);
                }
            },
        }
    }
}

/// The user configuration file path (the watcher and the loader agree on
/// `CONTEXT_BRAID_CONFIG_FILE` overrides).
pub(crate) fn user_config_path() -> PathBuf {
    BraidConfig::config_path().unwrap_or_else(|_| PathBuf::from("config.toml"))
}

/// Loads the layered configuration (M14 T1): system < user < env, v1 files
/// migrate in place, errors degrade to defaults with the exact line (A1).
///
/// M15: the `[logs]` section travels alongside the v1 projection so the
/// subscriber can be built from it; load notices are returned for emission
/// *after* the logger exists (otherwise they would be lost). M209: the
/// `[remote]` section travels alongside too so the trust registry is built
/// from the same layered view (the v1 projection has no remote field).
async fn load_effective_config() -> Result<(
    BraidConfig,
    braid_model::config::LogsConfig,
    Vec<String>,
    braid_model::config_v2::RemoteV2,
    braid_model::config_v2::MatchingV2,
    braid_model::config_v2::ReviewV2,
    braid_model::config_v2::CliCaptureV2,
    braid_model::config_v2::StorageV2,
)> {
    let user_path = user_config_path();
    let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
    let report = tokio::task::spawn_blocking(move || {
        braid_model::config_v2::load_layered_for_paths(None, &user_path, &runtime)
    })
    .await
    .map_err(|err| anyhow::anyhow!("config load task panicked: {err}"))??;
    let mut notices = Vec::new();
    if report.migrated {
        notices.push("config migrated to schema v2 (backup written, M14 A3/T2)".to_string());
    }
    for error in report.errors() {
        notices.push(format!(
            "config file error — starting on defaults for that layer (M14 A1): {} (line {:?})",
            error.message, error.line
        ));
    }
    let runtime = braid_model::config_v2::RuntimeOverrides::from_env();
    let effective = report.effective_config(&runtime);
    let logs = effective.logs.clone();
    let remote = effective.remote.clone();
    // M190 T3: the `[matching]` section travels alongside (the v1
    // projection has no matching field) so the embedding opt-in applies
    // at startup from the same layered view.
    let matching = effective.matching.clone();
    // M142 T3: the `[review]` auto-trigger opt-in travels alongside (the
    // v1 projection has no review field) so the worker gates at startup
    // from the same layered view.
    let review = effective.review.clone();
    // M153: the `[cli_capture]` section travels alongside so the capture
    // worker gates at startup from the same layered view. `CliCaptureV2`
    // is `Copy` — a plain move of the field, no clone needed.
    let cli_capture = effective.cli_capture;
    // M156 T2: the `[storage]` section travels alongside so the janitor
    // spawns with the layered policy from the same view.
    let storage = effective.storage;
    // M88 T2: the "work offline" setting publishes at startup — the forge
    // worker gates every refresh attempt on it (`config_watch` keeps it
    // current on reloads).
    braid_git::set_forge_offline(effective.forge.offline);
    Ok((
        effective.to_v1(),
        logs,
        notices,
        remote,
        matching,
        review,
        cli_capture,
        storage,
    ))
}

/// Opens the production store at the private run directory (`braid.db`,
/// M13 T2). Blocking SQLite work at startup, before any actor serves — the
/// only place in the daemon where a blocking open is legal.
async fn open_default_store() -> Result<std::sync::Arc<dyn braid_store::BraidStore>> {
    let path = braid_store::default_db_path();
    let (store, notice) =
        tokio::task::spawn_blocking(move || braid_store::SqliteStore::open(&path))
            .await
            .map_err(|err| anyhow::anyhow!("store open task panicked: {err}"))??;
    if let braid_store::RecoveryNotice::CorruptQuarantined { backup } = notice {
        warn!(
            "corrupt database quarantined at {}; a fresh store was created",
            backup.display()
        );
    }
    Ok(std::sync::Arc::new(store))
}

/// Runs the daemon accept loop until a shutdown signal (SIGINT/SIGTERM, M10
/// T3) arrives or the process is killed.
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon() -> Result<()> {
    run_daemon_with_options(false).await
}

/// [`run_daemon`] with the M15 `--debug-unsafe` redaction bypass (T2: raw
/// titles/URLs only when explicitly requested on the command line).
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon_with_options(debug_unsafe: bool) -> Result<()> {
    // M15 T1/A1: the layered config loads first — the `[logs]` section
    // drives the structured subscriber (rotation, JSON, per-module levels,
    // redaction), so no line can be emitted before the logger exists.
    let (config, logs, notices, remote, matching, review, cli_capture, storage) =
        load_effective_config().await?;
    let log_settings = crate::logging::LogSettings::from_config(&logs, debug_unsafe);
    let _log_guard = crate::logging::init(&log_settings)?;
    for notice in notices {
        warn!("{notice}");
    }
    info!(
        "structured logging active (M15): dir {} · format {:?} · redact {} (debug_unsafe {})",
        log_settings.dir.display(),
        log_settings.format,
        log_settings.redact,
        log_settings.debug_unsafe
    );

    // M18 T1/T2: crash reporting + crash-loop safe mode. The center
    // bootstraps from the report directory, so a launchd-restarted daemon
    // inherits its crash loop; the panic hook writes redacted reports under
    // `<log dir>/crashes`.
    let crash_center = crate::crash::install_for_daemon(&log_settings.dir);
    info!(
        "crash reporting active (M18): dir {}",
        log_settings.dir.join("crashes").display()
    );

    // H-005: the singleton lock moves out of world-readable /tmp.
    let lock_path: PathBuf = std::env::var("CONTEXT_BRAID_LOCK_FILE").map_or_else(
        |_| braid_model::default_run_dir().join("braid.daemon.lock"),
        PathBuf::from,
    );
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let Some(_daemon_lock) = braid_platform::try_singleton_lock(Path::new(&lock_path))? else {
        info!("another braid daemon is already active — stopping this duplicate");
        return Ok(());
    };

    // M142 T3: the review auto-trigger opt-in came from the layered
    // `[review]` section (INV-09: off by default).
    let review_auto_trigger = review.auto_trigger;
    let sock_path = PathBuf::from(&config.daemon.socket_path);
    prepare_socket_path(&sock_path)?;
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path); // best-effort filesystem hygiene; failure is non-fatal.
    }
    // M13 T2: the daemon owns the durable store — the private-run-dir SQLite
    // database `braid db` administers. A corrupt file quarantines itself
    // (M12 A1); a failed open degrades to the store-less daemon instead of
    // refusing to start.
    let (push_tx, _) = broadcast::channel(64);
    let mut daemon = match open_default_store().await {
        Ok(store) => {
            info!("durable store attached (M13)");
            Daemon::start_with_store(config, push_tx, braid_platform::default_handles(), store)
                .await?
        }
        Err(err) => {
            warn!("durable store unavailable ({err:#}); starting without persistence");
            Daemon::start(config, push_tx, braid_platform::default_handles()).await?
        }
    };
    // M22 T3: the post-update self-check — reaching this point with the
    // store open and durable state rehydrated records `applied` and
    // clears the pending marker; the updater's watchdog covers the
    // never-healthy half (rollback within 10 s, A2).
    {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_i64, |d| i64::try_from(d.as_millis()).unwrap_or(0));
        if let Err(err) = crate::update::record_boot_selfcheck(
            &braid_model::default_run_dir(),
            env!("CARGO_PKG_VERSION"),
            now_ms,
        ) {
            warn!("update self-check state write failed: {err}");
        }
    }
    daemon.with_socket_path(sock_path.clone());
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();

    // M142 T3 (`docs/milestones/M142.md`): the review auto-trigger
    // worker — "on artifact received (if opted in)". Off by default
    // (INV-09); the production runner detects the worktree's checks and
    // runs them under the scrubbed-env tier (A2). The worker polls the
    // durable event log, so applies from separate processes (the CLI)
    // trigger too.
    if review_auto_trigger {
        match crate::review_triggers::default_trigger_service().await {
            Ok(service) => {
                let runner: crate::review_triggers::ReviewRunner =
                    std::sync::Arc::new(crate::review_triggers::production_review_runner);
                crate::review_triggers::spawn_review_trigger_worker(
                    service,
                    crate::review_triggers::ReviewTriggerPolicy {
                        on_apply: true,
                        on_artifact_received: true,
                    },
                    runner,
                    crate::review_triggers::DEFAULT_POLL_INTERVAL,
                    shutdown.clone(),
                );
                info!("[review].auto_trigger is on — the M142 worker reviews applied artifacts");
            }
            Err(err) => {
                warn!("review auto-trigger unavailable ({err:#}); running without it");
            }
        }
    } else {
        info!(
            "[review].auto_trigger is false — the review trigger worker stays off (M142 T3 default)"
        );
    }

    // M156 T2 (`docs/milestones/M156.md`): the background janitor —
    // "Background janitor honoring policies". On by default; the auto
    // pass only touches settled artifacts past the horizon, orphan-blob
    // repair and the regenerable logs/caches caps (A1's consent gate
    // lives in the planner + executor, never auto-passed). The module
    // policy watch is published first so the wire handlers answer the
    // same policy this worker enforces (A2: reloads publish through
    // `config_watch`).
    let _policy_changed = crate::storage_janitor::publish_policy(
        &crate::storage_janitor::JanitorPolicy::from_config(&storage, logs.max_total_mb),
    );
    if storage.janitor_enabled {
        match crate::review_triggers::default_trigger_service().await {
            Ok(service) => {
                crate::storage_janitor::spawn_storage_janitor(
                    service,
                    crate::storage_wire::ScanPaths::default_paths(log_settings.dir.clone()),
                    shutdown.clone(),
                );
                info!(
                    "[storage] janitor is on — pass every {}s, keep {}d (M156 T2)",
                    storage.interval_secs, storage.artifacts_keep_days
                );
            }
            Err(err) => {
                warn!("storage janitor unavailable ({err:#}); running without it");
            }
        }
    } else {
        info!(
            "[storage].janitor_enabled is false — the janitor stays off (M156 default-off opt-out)"
        );
    }

    // M153 (`docs/milestones/M153.md`): the CLI turn-boundary capture
    // worker — each ASP session leaving `Working` becomes a reviewable
    // patch artifact (T1: "snapshot changes at turn boundaries as
    // artifacts (diff against session base)"), with the T2 commit links
    // and the T3 patch cap. On by default (the capture is a read-only
    // git snapshot of work the agent already did); `[cli_capture].enabled`
    // turns it off. The worker shares the same store/CAS roots as the
    // review triggers, so captured artifacts flow through the existing
    // review/apply/undo surfaces unchanged.
    if cli_capture.enabled {
        match crate::review_triggers::default_trigger_service().await {
            Ok(service) => {
                crate::cli_capture::spawn_cli_capture_worker(
                    service,
                    crate::cli_capture::CliCapturePolicy {
                        enabled: true,
                        max_patch_bytes: cli_capture.max_patch_bytes,
                    },
                    daemon.cli_turns.clone(),
                    shutdown.clone(),
                );
                info!("[cli_capture] is on — CLI turn boundaries become reviewable artifacts");
            }
            Err(err) => {
                warn!("cli capture unavailable ({err:#}); running without it");
            }
        }
    } else {
        info!("[cli_capture] is false — CLI turn capture stays off");
    }

    // M209 T1/T3: install the remote-host trust policy built from the layered
    // `[remote]` section, then bind the forwarded-socket ingress when the
    // operator opted in. The policy swap is a fire-and-forget actor message so
    // the first frame is admitted against the live registry (the reply is only
    // awaited on hot reload by `config_watch`).
    let remote_policy: std::sync::Arc<dyn braid_model::remote_host::RemoteHostPolicy> =
        std::sync::Arc::new(braid_model::remote_host::RemoteHostRegistry::from_config(
            &remote,
        ));
    let (apply_reply, _apply_rx) = tokio::sync::oneshot::channel();
    // fire-and-forget startup apply: the reply channel is dropped at startup (M29 rationale)
    let _ = registry
        .tx
        .send(crate::actors::registry::RegistryMsg::ApplyRemoteHosts {
            policy: std::sync::Arc::clone(&remote_policy),
            reply: apply_reply,
        }); // M209: install trust policy before the ingress binds; reply unused at startup.
    // M190 T3 (`docs/milestones/M190.md`): install the `[matching]
    // .embedding_signal` opt-in before the first dashboard assembly; off
    // by default, so the fire-and-forget apply is the only cost until the
    // user opts in.
    let (embedding_reply, _embedding_rx) = tokio::sync::oneshot::channel();
    // fire-and-forget startup apply: the reply channel is dropped at startup (M29 rationale)
    let _ = registry.tx.send(
        crate::actors::registry::RegistryMsg::ApplyMatchEmbeddingPolicy {
            enabled: matching.embedding_signal,
            reply: embedding_reply,
        },
    ); // M190: install the matching opt-in; reply unused at startup.
    if remote.enabled {
        let remote_socket = sock_path.with_file_name("braid-remote.sock");
        let ingress_tx = registry.tx.clone();
        let ingress_shutdown = shutdown.clone();
        tokio::spawn(async move {
            if let Err(err) = crate::remote_ingress::spawn_remote_ingress(
                remote_socket,
                ingress_tx,
                ingress_shutdown,
            )
            .await
            {
                warn!("remote reporter ingress stopped: {err:#}");
            }
        });
    } else {
        info!("[remote].enabled is false — remote reporter ingress stays off (M209 T3 default)");
    }

    // M18 T2: when the crash loop trips safe mode, surface it to the user
    // (notification with the doctor hint) — the router refuses sensing and
    // actions with E4004 while diagnostics stay reachable.
    let safe_mode_center = crash_center;
    let notify_handles = braid_platform::default_handles();
    tokio::spawn(async move {
        let mut safe_mode = safe_mode_center.subscribe();
        loop {
            if *safe_mode.borrow_and_update() {
                notify_handles
                    .notifier
                    .notify(&braid_platform::NotificationPayload {
                        repo_name: "ContextBraid".to_string(),
                        browser: String::new(),
                        window_id: 0,
                        tab_id: 0,
                        url: String::new(),
                        kind: braid_platform::AlertKind::NeedsAttention,
                        raw_title: crate::localized_text("notify.safe_mode"),
                        ..braid_platform::NotificationPayload::default()
                    });
                break;
            }
            if safe_mode.changed().await.is_err() {
                break;
            }
        }
    });

    // M14 T3: hot reload — the watcher applies user-file changes through the
    // registry and broadcasts `config.changed` within the A2 budget.
    tokio::spawn(crate::config_watch::config_watch_loop(
        user_config_path(),
        registry.clone(),
        crate::config_watch::DEFAULT_POLL_INTERVAL,
        shutdown.clone(),
    ));

    // M66 T2: the repository root watcher — fingerprint the roots, debounce
    // bursts and persist the fresh catalogue (A2: clone/move reflected
    // within 2 s without a restart).
    tokio::spawn(crate::repo_watch::repo_watch_loop(
        registry.clone(),
        crate::repo_watch::REPO_WATCH_POLL,
        crate::repo_watch::REPO_WATCH_DEBOUNCE,
        shutdown.clone(),
    ));
    // M67 T1: the watched-engine invalidation worker — platform filesystem
    // events invalidate the GitEngine cache, coalesced per tick.
    tokio::spawn(crate::git_watch::git_watch_loop(
        registry.clone(),
        shutdown.clone(),
    ));

    // M10 T3: SIGINT/SIGTERM trigger the graceful drain (persist, stop
    // accepting, remove socket) instead of a hard kill. M91 T4: the IPC
    // ``quit_daemon`` message drives the same loop through the shutdown
    // watch (the effects executor flips it), so every quit source —
    // signal, supervisor or the app's "Quit completely" — drains once.
    #[cfg(unix)]
    {
        let watcher = daemon.shutdown_subscriber();
        tokio::spawn(graceful_shutdown_loop(std::sync::Arc::new(daemon), watcher));
    }

    let listener = UnixListener::bind(&sock_path)?;
    #[cfg(unix)]
    {
        // H-003: the socket itself is 0600 — owner read/write only.
        let _ = fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600)); // best-effort filesystem hygiene; failure is non-fatal.
        leave_migration_symlink(&sock_path);
    }
    // M48 T1 (`docs/milestones/M48.md`): publish the socket into the App
    // Group container so the sandboxed Safari extension can resolve it
    // ("native messaging … through App Group + XPC/UDS bridge"). The
    // container is optional — every other client keeps the run-dir socket,
    // and a failed publish degrades to today's world (INV-10). The
    // rendezvous is removed when the shutdown watch fires so a dead socket
    // path is never advertised (INV-15).
    if let Some(group_root) = crate::app_group::default_group_container_dir() {
        let endpoint = crate::app_group::GroupEndpoint {
            socket_path: sock_path.to_string_lossy().into_owned(),
            protocol: "v2".to_string(),
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        match crate::app_group::write_endpoint(&group_root, &endpoint) {
            Ok(()) => {
                info!(
                    "safari app-group endpoint published at {}",
                    crate::app_group::endpoint_path(&group_root).display()
                );
                let mut endpoint_shutdown = shutdown.clone();
                tokio::spawn(async move {
                    while endpoint_shutdown.changed().await.is_ok() {
                        if *endpoint_shutdown.borrow() {
                            if let Err(err) = crate::app_group::remove_endpoint(&group_root) {
                                warn!("app-group endpoint removal failed: {err}");
                            }
                            break;
                        }
                    }
                });
            }
            Err(err) => warn!("safari app-group endpoint publish failed: {err}"),
        }
    }
    info!("braid daemon ready on {}", sock_path.display());
    serve_with_shutdown(listener, registry, shutdown, SessionConfig::default()).await
}

/// M10 T3: watches SIGINT/SIGTERM and runs the graceful shutdown.
/// M91 T4 (`docs/milestones/M91.md`): the IPC ``quit_daemon`` seam drains
/// through the same loop — the effects executor flips the shutdown watch
/// after the ack, and this loop (signals OR watch) runs the drain exactly
/// once. Public so the acceptance test drives the production loop, not a
/// mirror of it.
#[cfg(unix)]
pub async fn graceful_shutdown_loop(
    daemon: std::sync::Arc<Daemon>,
    shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut sigterm = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        Ok(signal) => signal,
        Err(err) => {
            warn!("SIGTERM handler unavailable: {err}");
            return;
        }
    };
    let mut shutdown = shutdown;
    // Only a true flip (or a signal) drains; a dropped sender is not a quit.
    let mut quit_requested = false;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("SIGINT received; shutting down gracefully");
            quit_requested = true;
        }
        _ = sigterm.recv() => {
            info!("SIGTERM received; shutting down gracefully");
            quit_requested = true;
        }
        // M91 T4: the IPC quit — the watch fires before the drain, so the
        // ack is already on the wire when the drain starts.
        flipped = shutdown.changed() => {
            if flipped.is_ok() && *shutdown.borrow() {
                info!("quit_daemon received (M91 T4); shutting down gracefully");
                quit_requested = true;
            }
        }
    }
    if quit_requested && let Err(err) = daemon.shutdown().await {
        error!("graceful shutdown failed: {err:#}");
    }
}
