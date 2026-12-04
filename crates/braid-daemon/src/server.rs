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

use connection::handle_client;

fn prepare_socket_path(sock_path: &Path) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            // H-003: the run directory is private to the user (0700).
            let _ = fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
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

/// Runs the daemon accept loop until a shutdown signal (SIGINT/SIGTERM, M10
/// T3) arrives or the process is killed.
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon() -> Result<()> {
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

    tracing_subscriber::fmt::init();
    let config = BraidConfig::load_or_default()?;
    let sock_path = PathBuf::from(&config.daemon.socket_path);
    prepare_socket_path(&sock_path)?;
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let (push_tx, _) = broadcast::channel(64);
    let mut daemon = Daemon::start(config, push_tx, braid_platform::default_handles()).await?;
    daemon.with_socket_path(sock_path.clone());
    let registry = daemon.registry.clone();
    let shutdown = daemon.shutdown_subscriber();

    // M10 T3: SIGINT/SIGTERM trigger the graceful drain (persist, stop
    // accepting, remove socket) instead of a hard kill.
    #[cfg(unix)]
    tokio::spawn(graceful_signal_loop(std::sync::Arc::new(daemon)));

    let listener = UnixListener::bind(&sock_path)?;
    #[cfg(unix)]
    {
        // H-003: the socket itself is 0600 — owner read/write only.
        let _ = fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        leave_migration_symlink(&sock_path);
    }
    info!("braid daemon ready on {}", sock_path.display());
    serve_with_shutdown(listener, registry, shutdown, SessionConfig::default()).await
}

/// M10 T3: watches SIGINT/SIGTERM and runs the graceful shutdown.
#[cfg(unix)]
async fn graceful_signal_loop(daemon: std::sync::Arc<Daemon>) {
    let mut sigterm = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        Ok(signal) => signal,
        Err(err) => {
            warn!("SIGTERM handler unavailable: {err}");
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("SIGINT received; shutting down gracefully");
        }
        _ = sigterm.recv() => {
            info!("SIGTERM received; shutting down gracefully");
        }
    }
    if let Err(err) = daemon.shutdown().await {
        error!("graceful shutdown failed: {err:#}");
    }
}
