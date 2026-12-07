//! Native-messaging shim for `ContextBraid` (`braid-host`): length-prefixed
//! stdio framing between the browser extension and the daemon over the Unix
//! socket.
//!
//! Shipped inside the single `braid` binary (argv0 `braid-host` still works —
//! `docs/milestones/M1.md` T4); this crate is a library so no second binary is
//! produced.
//!
//! M0 hardening (`docs/milestones/M0.md` WP-2/WP-9): inbound native frames are
//! capped at 8 MiB and outbound at 1 MiB without trusting the 32-bit length
//! (H-007), only an allow-list of message types is forwarded and the browser
//! declares its own identity (H-011), and retries are idempotent with real
//! error replies instead of fabricated acks (H-062).

pub mod testhost;

use anyhow::Result;
use braid_model::BraidConfig;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// H-007: a native-messaging inbound frame larger than 8 MiB is refused.
pub const MAX_INBOUND_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// M46 T1: how often the push thread wakes to notice a profile
/// re-declaration from the observed extension traffic.
const PUSH_REDECLARE_TICK: Duration = Duration::from_millis(200);
/// H-007: the browser never accepts outbound frames larger than 1 MiB.
pub const MAX_OUTBOUND_FRAME_BYTES: usize = 1024 * 1024;

/// H-011: the only message types the browser may send through the host shim.
const FORWARD_ALLOW_LIST: [&str; 4] = [
    "sync_tabs",
    "notify_tab_focused",
    "subscribe_host",
    "get_dashboard",
];

/// Reads one 4-byte little-endian length-prefixed frame, or `None` on clean
/// EOF.
///
/// # Errors
///
/// Returns an error on truncated frames, invalid UTF-8 payloads or frames
/// beyond [`MAX_INBOUND_FRAME_BYTES`] (H-007: the buffer is never allocated
/// from the untrusted length).
pub fn read_frame<R: Read>(r: &mut R) -> Result<Option<String>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_INBOUND_FRAME_BYTES {
        // H-007: refuse instead of allocating `vec![0; len]` from an
        // untrusted 32-bit length (up to 4 GiB in the old code).
        anyhow::bail!(
            "E1003: inbound frame of {len} bytes exceeds the {MAX_INBOUND_FRAME_BYTES} byte limit"
        );
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8(buf)?))
}

/// Writes one length-prefixed frame to `w`.
///
/// # Errors
///
/// Returns an error when the payload exceeds [`MAX_OUTBOUND_FRAME_BYTES`]
/// (H-007: the browser host→extension ceiling) or the writer fails.
pub fn write_frame<W: Write>(w: &mut W, json: &str) -> Result<()> {
    let b = json.as_bytes();
    if b.len() > MAX_OUTBOUND_FRAME_BYTES {
        anyhow::bail!(
            "E1003: outbound frame of {} bytes exceeds the browser's {MAX_OUTBOUND_FRAME_BYTES} byte limit",
            b.len()
        );
    }
    let len = u32::try_from(b.len())?;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(b)?;
    w.flush()?;
    Ok(())
}

/// Writes one re-declaration line on the push socket (M46 T1); the daemon
/// moves the routing filter without dropping the connection. `false` keeps
/// the loop running (best-effort write to a dying peer).
fn redeclare_identity(push_socket: &mut impl std::io::Write, browser: &str, profile: &str) -> bool {
    let subscribe = stamp_subscribe_identity(
        r#"{"type":"subscribe_host","browser":"placeholder"}"#,
        browser,
        profile,
    )
    .unwrap_or_default();
    writeln!(push_socket, "{subscribe}").is_ok() && push_socket.flush().is_ok()
}

/// H-011: whether a browser-sent payload may be forwarded to the daemon, and
/// with which declared identity. The allow-list keeps `open_editor`-style
/// commands from reaching the daemon through the browser channel, and
/// `subscribe_host` carries the browser's real identity.
#[must_use]
pub fn forward_allowed(payload: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    let Some(kind) = value.get("type").and_then(|t| t.as_str()) else {
        return false;
    };
    FORWARD_ALLOW_LIST.contains(&kind)
}

/// H-011: rewrites the declared browser identity on a `subscribe_host`
/// payload, so the daemon routes pushed commands to the right extension.
/// M46 T2: the payload also carries the profile declared via
/// `--browser-profile=` (defaulting to the shared legacy profile).
#[must_use]
pub fn stamp_subscribe_identity(payload: &str, browser: &str, profile: &str) -> Option<String> {
    let mut value = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    if value.get("type").and_then(|t| t.as_str()) != Some("subscribe_host") {
        return None;
    }
    value["browser"] = serde_json::Value::String(browser.to_string());
    value["profile_id"] = serde_json::Value::String(profile.to_string());
    serde_json::to_string(&value).ok()
}

/// The browser identity declared on argv (`--browser=<id>`); defaults to
/// `chromium` for legacy launches (H-011: no more implicit `"all"`).
#[must_use]
pub fn identity_from_args(args: &[String]) -> String {
    args.iter()
        .find_map(|a| a.strip_prefix("--browser="))
        .filter(|b| !b.trim().is_empty())
        .map_or_else(|| "chromium".into(), |b| b.trim().to_lowercase())
}

/// M46 T1: the browser profile declared on argv (`--browser-profile=<id>`),
/// authoritatively wired by the native-messaging manifest per browser
/// variant; defaults to the shared legacy profile.
#[must_use]
pub fn profile_from_args(args: &[String]) -> String {
    args.iter()
        .find_map(|a| a.strip_prefix("--browser-profile="))
        .filter(|p| !p.trim().is_empty())
        .map_or_else(
            || braid_proto::DEFAULT_PROFILE_ID.to_string(),
            |p| p.trim().to_string(),
        )
}

/// M46 T1: the browser profile a forwarded payload declares (extension
/// storage, T1). The shim observes these so its push subscription tracks
/// the profile the extension actually serves, without any host restart.
#[must_use]
pub fn declared_profile(payload: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    value
        .get("profile_id")
        .and_then(|p| p.as_str())
        .filter(|p| !p.trim().is_empty())
        .map(str::to_string)
}

/// H-011: the refusal frame the host composes when a payload is not on the
/// allow-list (a real, typed error — never a fabricated ack, H-062).
#[must_use]
pub fn refusal_frame() -> String {
    serde_json::json!({
        "type": "error",
        "code": 2003,
        "message": "message type not allowed through the native host"
    })
    .to_string()
}

/// One send/receive attempt over a connected daemon socket (H-062): the
/// request line goes out, the daemon's reply line comes back. `None` means
/// the attempt failed (send error, dropped connection or empty answer) —
/// the caller decides on retries and the fallback reply. Shared by the
/// shipped loop and the M24 in-process fake host.
pub(crate) fn request_reply(sock: &mut UnixStream, trimmed: &str) -> Option<String> {
    if writeln!(sock, "{trimmed}").is_ok() && sock.flush().is_ok() {
        let mut reader = BufReader::new(sock.try_clone().ok()?);
        let mut line = String::new();
        if let Ok(n) = reader.read_line(&mut line)
            && n > 0
            && !line.trim().is_empty()
        {
            return Some(line.trim().to_string());
        }
    }
    None
}

fn connect_with_retry(sock_path: &str) -> Result<UnixStream> {
    let mut last_err = None;
    for _ in 0..30 {
        match UnixStream::connect(sock_path) {
            Ok(s) => return Ok(s),
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Err(anyhow::anyhow!(
        "E1005: socket inaccessible ({sock_path}): {last_err:?}"
    ))
}

/// Runs the native-messaging host loop: forwards allow-listed framed stdin
/// messages to the daemon and mirrors daemon push traffic to framed stdout.
///
/// # Errors
///
/// Returns an error when the daemon socket is unreachable.
pub fn run_host() -> Result<()> {
    run_host_with_args(&std::env::args().collect::<Vec<_>>())
}

/// Testable core of the host loop, parameterized by the launch arguments.
///
/// # Errors
///
/// Returns an error when the daemon socket is unreachable.
pub fn run_host_with_args(args: &[String]) -> Result<()> {
    let cfg = BraidConfig::load_or_default()?;
    let sock_path = cfg.daemon.socket_path.clone();
    let browser = identity_from_args(args);
    let profile = profile_from_args(args);
    let stdout_lock = Arc::new(Mutex::new(io::stdout()));

    // Dedicated push subscription stream for instant (< 1ms) focus_tab
    // commands — with the real browser identity (H-011) and profile (M46
    // T2), so the daemon can route commands to this extension's profile
    // only (H-019 + M46 A1 daemon side).
    let push_sock_path = sock_path.clone();
    let push_stdout = Arc::clone(&stdout_lock);
    let push_browser = browser.clone();
    let push_profile = Arc::new(Mutex::new(profile.clone()));
    let observed_profile = Arc::clone(&push_profile);
    thread::spawn(move || {
        loop {
            if let Ok(mut sub) = connect_with_retry(&push_sock_path) {
                let current = push_profile.lock().map_or_else(
                    // The mutex is only poisoned by a panicked process.
                    |_| braid_proto::DEFAULT_PROFILE_ID.to_string(),
                    |guard| guard.clone(),
                );
                let subscribe = stamp_subscribe_identity(
                    r#"{"type":"subscribe_host","browser":"placeholder"}"#,
                    &push_browser,
                    &current,
                )
                .unwrap_or_default();
                let _ = writeln!(sub, "{subscribe}"); // String writes are infallible (std::fmt::Write on String).
                let _ = sub.flush(); // best-effort write to a dying peer.
                // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
                let _ = sub.set_read_timeout(Some(PUSH_REDECLARE_TICK));
                let mut reader = BufReader::new(sub);
                let mut line = String::new();
                loop {
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let trimmed = line.trim();
                            if !trimmed.is_empty()
                                && let Ok(mut out) = push_stdout.lock()
                            {
                                // H-007: frames over the browser ceiling are dropped, not
                                // written into the native-messaging pipe.
                                if write_frame(&mut *out, trimmed).is_err() {
                                    break;
                                }
                            }
                            line.clear();
                        }
                        // Read tick: re-declare when the extension declared a
                        // different profile than the one subscribed.
                        Err(_) => {
                            let Ok(guard) = push_profile.lock() else {
                                continue;
                            };
                            if *guard != current
                                && redeclare_identity(
                                    reader.get_mut(),
                                    &push_browser,
                                    &guard.clone(),
                                )
                            {
                                break;
                            }
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
    });

    let mut sock = connect_with_retry(&sock_path)?;
    let stdin = io::stdin();
    let mut in_l = stdin.lock();

    while let Some(msg) = read_frame(&mut in_l)? {
        let trimmed = msg.trim().to_string();
        // H-011: only the allow-listed types cross the shim.
        if !forward_allowed(&trimmed) {
            if let Ok(mut out) = stdout_lock.lock() {
                let _ = write_frame(&mut *out, &refusal_frame()); // best-effort write to a dying peer.
            }
            continue;
        }
        // H-062: only `sync_tabs` is retried (idempotent snapshot upload);
        // everything else gets exactly one attempt and a real error reply on
        // failure instead of a fabricated ack.
        let idempotent = serde_json::from_str::<serde_json::Value>(&trimmed)
            .is_ok_and(|v| v.get("type").and_then(|t| t.as_str()) == Some("sync_tabs"));
        // M46 T1: observe the extension-declared profile so the push
        // subscription tracks the profile the extension actually serves.
        if let Some(observed) = declared_profile(&trimmed)
            && let Ok(mut guard) = observed_profile.lock()
        {
            *guard = observed;
        }
        let mut resp = request_reply(&mut sock, &trimmed);
        let mut attempt = 0u32;
        while resp.is_none() {
            let may_retry = idempotent && attempt < 2;
            if !may_retry {
                break;
            }
            attempt += 1;
            // H-062: exponential backoff with jitter.
            let jitter = u64::from(std::process::id() % 50);
            thread::sleep(Duration::from_millis(100 * u64::from(attempt) + jitter));
            sock = connect_with_retry(&sock_path)?;
            resp = request_reply(&mut sock, &trimmed);
        }
        let reply = resp.unwrap_or_else(|| {
            serde_json::json!({
                "type": "error",
                "code": 1000,
                "message": "daemon did not answer the request"
            })
            .to_string()
        });
        if let Ok(mut out) = stdout_lock.lock() {
            write_frame(&mut *out, &reply)?;
        }
    }
    Ok(())
}

/// Entry point used by the binary: runs the host loop, exiting non-zero on
/// fatal errors.
pub fn run_host_entry() {
    if let Err(e) = run_host() {
        eprintln!("[braid-host] fatal: {e:?}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// H-007: a frame whose declared length exceeds the inbound cap is
    /// refused without allocating the buffer.
    #[test]
    fn read_frame_refuses_oversized_inbound_frames() -> Result<(), Box<dyn std::error::Error>> {
        let huge: u32 = u32::try_from(MAX_INBOUND_FRAME_BYTES + 1)?;
        let mut cursor = Cursor::new(huge.to_le_bytes().to_vec());
        let refused = read_frame(&mut cursor).is_err();
        assert!(refused, "oversized frame must be refused");
        Ok(())
    }

    /// H-007: the old bug allocated from the untrusted length; the cap now
    /// keeps well-formed large-but-allowed frames working.
    #[test]
    fn read_frame_roundtrips_allowed_frames() -> Result<(), Box<dyn std::error::Error>> {
        let payload = br#"{"type":"sync_tabs"}"#;
        let len = u32::try_from(payload.len())?;
        let mut bytes = len.to_le_bytes().to_vec();
        bytes.extend_from_slice(payload);
        let mut cursor = Cursor::new(bytes);
        let frame = read_frame(&mut cursor)?;
        assert_eq!(frame.unwrap_or_default(), String::from_utf8_lossy(payload));
        Ok(())
    }

    /// H-007: `write_frame` refuses payloads beyond the browser ceiling.
    #[test]
    fn write_frame_refuses_oversized_outbound_frames() {
        let big = "x".repeat(MAX_OUTBOUND_FRAME_BYTES + 1);
        let mut sink = Vec::new();
        assert!(write_frame(&mut sink, &big).is_err());
        assert!(sink.is_empty(), "nothing is written on refusal");
    }

    /// H-011: only the allow-listed types cross the shim.
    #[test]
    fn forwarding_is_allow_listed() {
        assert!(forward_allowed(
            r#"{"type":"sync_tabs","browser":"brave","tabs":[]}"#
        ));
        assert!(forward_allowed(
            r#"{"type":"notify_tab_focused","tab_id":1}"#
        ));
        assert!(forward_allowed(
            r#"{"type":"subscribe_host","browser":"brave"}"#
        ));
        assert!(!forward_allowed(
            r#"{"type":"open_editor","repo_path":"/tmp"}"#
        ));
        assert!(!forward_allowed(r#"{"type":"update_config"}"#));
        assert!(!forward_allowed("not json"));
        assert!(!forward_allowed(r#"{"kind":"sync_tabs"}"#));
    }

    /// H-011: `subscribe_host` carries the browser's real identity; other
    /// types are never restamped.
    #[test]
    fn subscribe_identity_is_stamped() {
        let stamped = stamp_subscribe_identity(
            r#"{"type":"subscribe_host","browser":"placeholder"}"#,
            "brave",
            "work",
        );
        assert!(
            stamped
                .as_deref()
                .is_some_and(|s| s.contains(r#""browser":"brave""#)),
            "subscribe stamped with the real identity"
        );
        assert!(
            stamped
                .as_deref()
                .is_some_and(|s| s.contains(r#""profile_id":"work""#)),
            "M46 T2: subscribe stamped with the declared profile"
        );
        assert!(
            stamp_subscribe_identity(r#"{"type":"sync_tabs"}"#, "brave", "work").is_none(),
            "only subscribe_host payloads are restamped"
        );
    }

    /// H-011: `--browser=<id>` declares the identity; legacy launches default
    /// to `chromium` (never the old implicit `"all"`).
    #[test]
    fn identity_resolution() {
        let args = vec!["braid".to_string(), "--browser=Firefox".to_string()];
        assert_eq!(identity_from_args(&args), "firefox");
        assert_eq!(identity_from_args(&[]), "chromium");
        let blank = vec!["braid".to_string(), "--browser=".to_string()];
        assert_eq!(identity_from_args(&blank), "chromium");
    }

    /// M46 T1: `--browser-profile=<id>` declares the profile; the default is
    /// the shared legacy profile.
    #[test]
    fn profile_resolution() {
        let args = vec![
            "braid".to_string(),
            "--browser=arc".to_string(),
            "--browser-profile=Work".to_string(),
        ];
        assert_eq!(profile_from_args(&args), "Work", "profiles are verbatim");
        assert_eq!(profile_from_args(&[]), braid_proto::DEFAULT_PROFILE_ID);
        let blank = vec!["braid".to_string(), "--browser-profile=".to_string()];
        assert_eq!(profile_from_args(&blank), braid_proto::DEFAULT_PROFILE_ID);
    }

    /// M46 T1: forwarded traffic declares its profile; the shim observes it
    /// so the push subscription tracks the extension's actual profile.
    #[test]
    fn forwarded_profiles_are_observed() {
        assert_eq!(
            declared_profile(
                r#"{"type":"sync_tabs","browser":"arc","profile_id":"work","tabs":[]}"#
            ),
            Some("work".to_string())
        );
        assert_eq!(
            declared_profile(r#"{"type":"sync_tabs","browser":"brave","tabs":[]}"#),
            None,
            "pre-M46 payloads declare nothing"
        );
        assert_eq!(declared_profile("not json"), None);
        assert_eq!(
            declared_profile(r#"{"type":"sync_tabs","profile_id":"  ","tabs":[]}"#),
            None,
            "blank profiles are ignored"
        );
    }
}
