//! Shared harness for the M51 host-link integration tests: a fake
//! protocol-v2 daemon over a real Unix socket (M24 in-process fakes — no
//! spawned processes, no sleeps beyond bounded daemon read timeouts).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Fails the test process without a `panic` path (the workspace lints deny
/// `expect`/`panic` in shared test helpers too): print and exit non-zero.
fn fail(message: &str) -> ! {
    eprintln!("host-daemon harness failed: {message}");
    std::process::exit(1);
}

/// A fake protocol-v2 daemon: answers `session.open` with capabilities and
/// serves the catalogue methods the host forwards, recording every method it
/// received. Dropping it closes every live connection and stops the accept
/// loop, so the reconnect paths run against a genuinely dead daemon.
pub struct FakeDaemon {
    pub path: PathBuf,
    received: Arc<Mutex<Vec<String>>>,
    shutdown: Arc<AtomicBool>,
    conns: Arc<Mutex<Vec<UnixStream>>>,
}

impl FakeDaemon {
    pub fn spawn(tag: &str) -> Self {
        Self::spawn_with_verdict(tag, "ok")
    }

    pub fn spawn_with_verdict(tag: &str, verdict: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("braid-m51-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .unwrap_or_else(|err| fail(&format!("temp dir is creatable: {err}")));
        let path = dir.join("braid.sock");
        let listener = UnixListener::bind(&path)
            .unwrap_or_else(|err| fail(&format!("test socket binds: {err}")));
        let received = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let conns: Arc<Mutex<Vec<UnixStream>>> = Arc::new(Mutex::new(Vec::new()));
        let verdict_owned = verdict.to_string();
        thread::spawn({
            let received = Arc::clone(&received);
            let shutdown = Arc::clone(&shutdown);
            let conns = Arc::clone(&conns);
            move || {
                for stream in listener.incoming() {
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { break };
                    if let Ok(mut guard) = conns.lock()
                        && let Ok(clone) = stream.try_clone()
                    {
                        guard.push(clone);
                    }
                    if !serve_connection(stream, &received, &verdict_owned, &shutdown)
                        && shutdown.load(Ordering::Relaxed)
                    {
                        break;
                    }
                }
            }
        });
        Self {
            path,
            received,
            shutdown,
            conns,
        }
    }

    pub fn path_str(&self) -> &str {
        // The socket path is built from the ASCII tag; the fallback keeps
        // the helper total (INV-15) without a panic path.
        self.path.to_str().unwrap_or("braid-m51-socket")
    }

    pub fn methods(&self) -> Vec<String> {
        self.received
            .lock()
            .map_or(Vec::new(), |guard| guard.clone())
    }

    /// Shuts the daemon down without removing the socket path, so a restart
    /// on the same path exercises the reconnect path (M51 A1).
    pub fn kill(self) -> PathBuf {
        let path = self.path.clone();
        drop(self);
        path
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        // Closing the accepted streams makes the in-flight handler return and
        // the host observe a dead peer (EPIPE / EOF), not a hang.
        if let Ok(mut guard) = self.conns.lock() {
            guard.clear();
        }
        // Wake the blocking accept so the thread observes the shutdown flag.
        let _ = UnixStream::connect(&self.path);
    }
}

/// Serves one fake-daemon connection. Returns `false` when the daemon is
/// shutting down.
fn serve_connection(
    stream: UnixStream,
    received: &Arc<Mutex<Vec<String>>>,
    verdict: &str,
    shutdown: &AtomicBool,
) -> bool {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let Ok(mut writer) = stream.try_clone() else {
        return true;
    };
    let mut reader = BufReader::new(stream);
    // The first line must be the v2 hello (`session.open`).
    let Some(hello_line) = read_line_ready(&mut reader) else {
        return true;
    };
    record(received, "session.open");
    let hello_id = serde_json::from_str::<serde_json::Value>(hello_line.trim())
        .ok()
        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
        .unwrap_or_else(|| "host-hello".to_string());
    let caps = serde_json::json!({
        "v": 2,
        "id": hello_id,
        "kind": "response",
        "result": {
            "protocol": "v2",
            "heartbeat_ms": 30_000u64,
            "max_frame": 1_048_576u32,
            "events": [],
            "features": [],
            "daemon_version": "test-daemon",
            "server_time_ms": 0u64,
            "compatibility": {
                "status": verdict,
                "degraded_features": [],
                "reason": "fake daemon verdict"
            }
        }
    });
    if writeln!(writer, "{caps}").is_err() || writer.flush().is_err() {
        return true;
    }
    loop {
        let Some(line) = read_line_ready(&mut reader) else {
            return true;
        };
        if shutdown.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        let id = value
            .get("id")
            .and_then(|i| i.as_str())
            .unwrap_or("")
            .to_string();
        let Some(method) = value.get("method").and_then(|m| m.as_str()) else {
            continue;
        };
        record(received, method);
        let reply = match method {
            "tab.sync" => serde_json::json!({
                "v": 2, "id": id, "kind": "response",
                "result": {"accepted": 1u32, "deduplicated": 0u32}
            }),
            "dashboard.get" => serde_json::json!({
                "v": 2, "id": id, "kind": "response",
                "result": {"projects": []}
            }),
            _ => serde_json::json!({
                "v": 2, "id": id, "kind": "error",
                "error": {"code": 3002u16, "message": format!("fake daemon: unknown method {method}")}
            }),
        };
        if writeln!(writer, "{reply}").is_err() || writer.flush().is_err() {
            return true;
        }
    }
}

/// One read-line attempt: `None` ends the connection (EOF or hard error);
/// a read timeout keeps the handler alive for slow tests.
fn read_line_ready(reader: &mut BufReader<UnixStream>) -> Option<String> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => None,
        Ok(_) => Some(line),
        Err(err)
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut =>
        {
            Some(String::new())
        }
        Err(_) => None,
    }
}

fn record(received: &Arc<Mutex<Vec<String>>>, method: &str) {
    if let Ok(mut guard) = received.lock() {
        guard.push(method.to_string());
    }
}

/// A `sync_tabs` snapshot with a message id and idempotency key (M51 T2).
#[must_use]
pub fn sync_tabs_payload(id: &str, marker: &str) -> String {
    serde_json::json!({
        "type": "sync_tabs",
        "browser": "chromium",
        "profile_id": braid_proto::DEFAULT_PROFILE_ID,
        "id": id,
        "idempotency_key": format!("chromium/{marker}"),
        "tabs": [{"browser": "chromium", "window_id": 1, "tab_id": 11,
                  "url": format!("https://chat.example.com/c/{marker}"),
                  "title": marker, "context_snippet": "", "status": "idle",
                  "is_focused": false, "updated_at_ms": 1u64}]
    })
    .to_string()
}

/// Parses the reply line of a [`braid_host::host_link::FrameOutcome::Reply`].
#[must_use]
pub fn reply_value(outcome: &braid_host::host_link::FrameOutcome) -> serde_json::Value {
    let braid_host::host_link::FrameOutcome::Reply(line) = outcome else {
        fail(&format!("expected a reply outcome, got {outcome:?}"));
    };
    serde_json::from_str(line).unwrap_or(serde_json::Value::Null)
}

/// A fresh sink for the browser side of the pipe.
#[must_use]
pub fn sink() -> Vec<u8> {
    Vec::new()
}

/// The socket path as `&str` for the `HostLink` API.
#[must_use]
pub fn path_str(path: &Path) -> &str {
    // The socket path is built from the ASCII tag; the fallback keeps the
    // helper total (INV-15) without a panic path.
    path.to_str().unwrap_or("braid-m51-socket")
}
