//! M48 demo (`docs/milestones/M48.md` T1): drives the Safari container
//! bridge end to end — the daemon publishes its protocol-v2 socket into
//! the App Group container (`app_group::write_endpoint`), then the demo
//! plays the sandboxed extension: read the rendezvous, connect to the
//! advertised socket, send the `session.open` hello and one wrapped
//! native-messaging request (`get_dashboard` → `dashboard.get`), and
//! unwrap the replies exactly the way the committed Swift handler
//! (`safari-app/ContextBraid Extension/Bridge/EnvelopeBridge.swift`)
//! does.
//!
//! The daemon is the real protocol-v2 server (the M23 harness); the group
//! container is a temp dir so the demo never touches a real macOS
//! container — the wire contract is the point, not the path.
//!
//! ```sh
//! cargo run -p braid-daemon --example safari_bridge_demo
//! ```

use braid_daemon::app_group::{GroupEndpoint, read_endpoint, write_endpoint};
use braid_daemon::{Daemon, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let temp = std::env::temp_dir().join(format!("braid-m48-demo-{}", std::process::id()));
    std::fs::create_dir_all(&temp)?;
    let group_root: PathBuf = temp.join("Group Containers").join("group.com.contextbraid");
    let sock = temp.join("braid.sock");

    // 1. The daemon boots and serves protocol v2 on its private socket.
    let (tx, _) = broadcast::channel(16);
    let daemon = Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles()).await?;
    let registry = daemon.registry.clone();
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, registry, SessionConfig::default()).await;
    });

    // 2. The daemon publishes the rendezvous into the App Group container.
    let endpoint = GroupEndpoint {
        socket_path: sock.to_string_lossy().into_owned(),
        protocol: "v2".into(),
        daemon_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    write_endpoint(&group_root, &endpoint)?;
    println!(
        "published {}",
        braid_daemon::app_group::endpoint_path(&group_root).display()
    );

    // 3. The sandboxed extension resolves the socket from the container.
    let advertised = read_endpoint(&group_root)?.expect("endpoint resolves");
    println!("extension reads socket: {}", advertised.socket_path);

    // 4. The bridge hello — braid-host's identity, unchanged framing.
    let mut reader = BufReader::new(UnixStream::connect(&advertised.socket_path).await?);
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
    send(&mut reader, &hello).await?;
    let reply = read_reply(&mut reader).await?;
    println!("hello → {}", summarize(&reply));

    // 5. One wrapped native-messaging request: the v1 type the extension
    //    sends maps onto the v2 catalogue (`tab.sync` — REQ-023's
    //    idempotent snapshot upload), the reply unwraps into the ack the
    //    worker's `AckLink` resolves.
    let request = json!({
        "v": 2,
        "id": "cb-1-demo",
        "kind": "request",
        "method": "tab.sync",
        "params": {
            "browser": "safari",
            "idempotency_key": "safari/default",
            "tabs": [],
        },
    });
    send(&mut reader, &request).await?;
    let reply = read_reply(&mut reader).await?;
    println!("tab.sync → {}", summarize(&reply));

    // 6. Shutdown removes the rendezvous: a dead socket is never advertised.
    daemon.shutdown().await?;
    braid_daemon::app_group::remove_endpoint(&group_root)?;
    println!("endpoint removed; the bridge answers honestly until the next boot");
    Ok(())
}

async fn send(reader: &mut BufReader<UnixStream>, envelope: &Value) -> anyhow::Result<()> {
    reader
        .get_mut()
        .write_all(envelope.to_string().as_bytes())
        .await?;
    reader.get_mut().write_all(b"\n").await?;
    reader.get_mut().flush().await?;
    Ok(())
}

async fn read_reply(reader: &mut BufReader<UnixStream>) -> anyhow::Result<Value> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(serde_json::from_str(line.trim())?)
}

fn summarize(reply: &Value) -> String {
    let kind = reply.get("kind").and_then(Value::as_str).unwrap_or("?");
    match kind {
        "response" => reply
            .get("result")
            .map_or_else(|| "{}".to_string(), Value::to_string),
        other => format!("{other}: {reply}"),
    }
}
