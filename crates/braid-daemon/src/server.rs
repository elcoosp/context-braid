//! Unix-socket server: line-delimited JSON protocol, host push subscriptions
//! and the singleton daemon lock.

use crate::dispatch::dispatch_ipc_message;
use crate::state::DaemonState;
use anyhow::Result;
use braid_model::BraidConfig;
use braid_proto::IpcMessage;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{RwLock, broadcast};
use tracing::{error, info};

async fn handle_client(stream: UnixStream, state: Arc<RwLock<DaemonState>>) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: IpcMessage = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(e) => {
                error!("JSON IPC invalide: {}", e);
                continue;
            }
        };
        if let IpcMessage::SubscribeHost { .. } = msg {
            let (mut rx, auto_dl) = {
                let st = state.read().await;
                (st.push_tx.subscribe(), st.config.auto_download_zip)
            };
            let cfg_msg =
                serde_json::json!({ "type": "sync_config", "auto_download_zip": auto_dl });
            if let Ok(cfg_line) = serde_json::to_string(&cfg_msg) {
                let _ = writer.write_all(cfg_line.as_bytes()).await;
                let _ = writer.write_all(b"\n").await;
                let _ = writer.flush().await;
            }
            while let Ok(payload) = rx.recv().await {
                if writer.write_all(payload.as_bytes()).await.is_err()
                    || writer.write_all(b"\n").await.is_err()
                    || writer.flush().await.is_err()
                {
                    break;
                }
            }
            return Ok(());
        }
        let response = dispatch_ipc_message(msg, &state).await?;
        let out = serde_json::to_string(&response)?;
        writer.write_all(out.as_bytes()).await?;
        writer.write_all(b"\n").await?;
        writer.flush().await?;
    }
    Ok(())
}

/// Runs the daemon accept loop until the process is killed.
///
/// # Errors
///
/// Returns an error when the singleton lock, config load, socket bind or
/// accept loop fails.
pub async fn run_daemon() -> Result<()> {
    let lock_path = std::env::var("CONTEXT_BRAID_LOCK_FILE")
        .unwrap_or_else(|_| "/tmp/braid.daemon.lock".to_string());
    let Some(_daemon_lock) = braid_platform::try_singleton_lock(Path::new(&lock_path))? else {
        tracing::info!("Un autre daemon braid est déjà actif — arrêt propre de ce doublon.");
        return Ok(());
    };

    tracing_subscriber::fmt::init();
    let config = BraidConfig::load_or_default()?;
    let sock_path = Path::new(&config.daemon.socket_path);
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if sock_path.exists() {
        let _ = fs::remove_file(sock_path);
    }
    let listener = UnixListener::bind(sock_path)?;
    let (push_tx, _) = broadcast::channel(64);
    info!("braid daemon prêt sur {}", sock_path.display());
    let state = Arc::new(RwLock::new(DaemonState::new(
        config,
        push_tx,
        braid_platform::default_handles(),
    )));
    loop {
        let (stream, _) = listener.accept().await?;
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(e) = handle_client(stream, st).await {
                error!("Erreur IPC: {}", e);
            }
        });
    }
}
