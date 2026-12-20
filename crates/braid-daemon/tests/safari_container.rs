//! M48 T1 — the Safari app-container bridge seam
//! (`docs/milestones/M48.md`): the daemon publishes its protocol-v2 socket
//! into the app's App Group container so the sandboxed Safari Web
//! Extension process (which cannot see the private run dir, INV-10) can
//! resolve it.
//!
//! Plan line pinned here (quote for plan-fidelity):
//! - **M48 T1** — "Add an Xcode target for the Safari web extension (via
//!   `safari-web-extension-converter` output kept in-repo), share the WXT
//!   build output, and implement native messaging to the app/daemon
//!   through App Group + XPC/UDS bridge."
//!
//! The committed container is `safari-app/` (the converter-shaped Xcode
//! project); its Swift `SafariWebExtensionHandler` reads exactly the
//! endpoint file these tests pin, then speaks the unchanged braid-host
//! framing over the daemon's UDS socket (newline-delimited v2 envelopes,
//! ADR 0003). Each test cites the M48 task it exercises so reviewers can
//! verify plan-fidelity against `docs/milestones/M48.md`.

use braid_daemon::app_group::{
    GroupEndpoint, endpoint_path, read_endpoint, remove_endpoint, write_endpoint,
};
use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

fn temp_group_root(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m48-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn sample_endpoint(sock: &Path) -> GroupEndpoint {
    GroupEndpoint {
        socket_path: sock.to_string_lossy().into_owned(),
        protocol: "v2".to_string(),
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// M48 T1: the endpoint file is the whole rendezvous contract — the
/// sandboxed extension reads it to resolve the daemon socket.
#[test]
fn m48_t1_endpoint_round_trip_carries_the_socket_path() -> anyhow::Result<()> {
    let group_root = temp_group_root("roundtrip")?;
    let sock = group_root.join("braid.sock");
    write_endpoint(&group_root, &sample_endpoint(&sock))?;

    let read = read_endpoint(&group_root)?.expect("the endpoint file exists after write_endpoint");
    assert_eq!(read, sample_endpoint(&sock));
    assert_eq!(read.protocol, "v2", "the bridge speaks protocol v2 only");
    assert!(endpoint_path(&group_root).starts_with(&group_root));
    Ok(())
}

/// INV-10 posture: the rendezvous file holds a local socket path, so it
/// stays 0600 inside the app-group container; a stale endpoint is replaced
/// atomically (a half-written file must never be observable).
#[test]
fn m48_t1_endpoint_overwrite_is_atomic_and_private() -> anyhow::Result<()> {
    let group_root = temp_group_root("atomic")?;
    let first = group_root.join("stale.sock");
    write_endpoint(&group_root, &sample_endpoint(&first))?;

    let second = group_root.join("fresh.sock");
    write_endpoint(&group_root, &sample_endpoint(&second))?;
    let read = read_endpoint(&group_root)?.expect("the endpoint survives the overwrite");
    assert_eq!(
        read.socket_path, second,
        "the fresh endpoint replaces the stale one"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(endpoint_path(&group_root))?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the endpoint file stays owner-only");
    }
    Ok(())
}

/// M48 T1: daemon shutdown removes the rendezvous so a dead socket path is
/// never advertised (the honest-state rule, INV-15 — the extension must be
/// able to distinguish "no daemon" from "daemon at this socket").
#[test]
fn m48_t1_remove_endpoint_clears_the_rendezvous() -> anyhow::Result<()> {
    let group_root = temp_group_root("remove")?;
    write_endpoint(
        &group_root,
        &sample_endpoint(&group_root.join("braid.sock")),
    )?;
    remove_endpoint(&group_root)?;
    assert!(
        read_endpoint(&group_root)?.is_none(),
        "the endpoint is gone after remove_endpoint"
    );
    // Removing a missing endpoint stays a no-op (idempotent shutdown, INV-14).
    remove_endpoint(&group_root)?;
    Ok(())
}

/// The end-to-end acceptance anchor for the bridge: the endpoint file the
/// Swift handler reads resolves to a socket that answers the exact
/// `session.open` hello the handler sends, with the capabilities shape
/// `EnvelopeBridge` parses (the same vector `crates/braid-host` tests pin).
#[tokio::test]
async fn m48_t1_endpoint_resolves_to_a_live_protocol_v2_daemon() -> anyhow::Result<()> {
    let group_root = temp_group_root("e2e")?;
    let sock = group_root.join("braid.sock");
    write_endpoint(&group_root, &sample_endpoint(&sock))?;

    let advertised = read_endpoint(&group_root)?.expect("the endpoint resolves");
    assert_eq!(Path::new(&advertised.socket_path), sock);

    // The real daemon server, on the advertised socket (the M23 harness).
    let (tx, _) = broadcast::channel(16);
    let daemon = Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles()).await?;
    let registry = daemon.registry.clone();
    let listener = UnixListener::bind(&advertised.socket_path)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });

    // The exact hello `safari-app/ContextBraid Extension/Bridge/EnvelopeBridge.swift`
    // builds: braid-host's identity (component "host"), accepting v2 + the
    // v1 shim, protocol range v1..v2 (docs/safari.md: "the braid-host
    // framing is unchanged").
    let hello = json!({
        "v": 2,
        "id": "host-hello",
        "kind": "request",
        "method": "session.open",
        "params": {
            "role": "extension",
            "client_version": env!("CARGO_PKG_VERSION"),
            "accept": ["v2", "v1-shim"],
            "component": "host",
            "protocol_min": "v1",
            "protocol_max": "v2",
        },
    });
    let stream = UnixStream::connect(&advertised.socket_path).await?;
    let mut reader = BufReader::new(stream);
    reader
        .get_mut()
        .write_all(hello.to_string().as_bytes())
        .await?;
    reader.get_mut().write_all(b"\n").await?;
    reader.get_mut().flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let reply: Value = serde_json::from_str(line.trim())?;

    assert_eq!(
        reply.get("kind").and_then(Value::as_str),
        Some("response"),
        "the daemon answers the container's hello"
    );
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    assert!(
        result
            .get("daemon_version")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty()),
        "SessionCapabilities.daemon_version rides the hello reply: {result}"
    );
    assert!(result.get("heartbeat_ms").and_then(Value::as_u64).is_some());
    assert!(result.get("max_frame").and_then(Value::as_u64).is_some());
    Ok(())
}
