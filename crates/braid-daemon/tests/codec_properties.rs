//! M25 property suite — bounded JSON-line codec and v2 request decoding
//! (`docs/milestones/M25.md`).
//!
//! Pins the plan lines (M25 **T1**, fuzz targets): "… JSON line codec, protocol
//! deserialization …" and **T2** totality. INV-10/REQ-041: every inbound line is
//! size-bounded and every envelope violation yields a coded rejection — never a
//! panic — so a hostile client cannot crash the daemon.
//!
//! The codec entry point is generic over any `AsyncRead` (M25 seam: previously
//! it was welded to the socket half type and could not be exercised without a
//! real connection); tests use an in-memory `tokio::io::duplex` pipe.

use braid_daemon::codec::{LineTooLong, MAX_LINE_BYTES, read_line_bounded};
use braid_daemon::protocol_v2::decode_request;
use proptest::prelude::*;
use tokio::io::{AsyncWriteExt, BufReader, duplex};

/// Any byte sequence up to 4 KiB (arbitrary chars, newlines included).
fn arbitrary_line_bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(proptest::num::u8::ANY, 0..4096)
}

/// Feeds `bytes` through a duplex pipe and drains every decodable line.
/// Returns `(lines, toolong_count)`.
async fn drain_lines(bytes: Vec<u8>) -> (Vec<String>, usize) {
    let (mut tx, rx) = duplex(64);
    let mut reader = BufReader::new(rx);
    let feeder = tokio::spawn(async move {
        let _ = tx.write_all(&bytes).await; // the pipe may hang up early; bytes are best-effort
        let _ = tx.shutdown().await; // best-effort hang-up; the read side sees EOF
    });
    let mut lines = Vec::new();
    let mut toolong = 0usize;
    loop {
        match read_line_bounded(&mut reader).await {
            Ok(Some(line)) => lines.push(line),
            Ok(None) => break,
            Err(LineTooLong { .. }) => toolong += 1,
        }
    }
    let _ = feeder.await; // rejoin the feeder; errors are irrelevant after drain
    (lines, toolong)
}

proptest! {
    // M25 T2: the codec is total over arbitrary bytes — it either yields the
    // exact lines between newlines (lossy-UTF-8, trimmed) or reports the
    // oversized line, and never panics.
    #[test]
    fn codec_splits_on_newlines_and_never_panics(bytes in arbitrary_line_bytes()) {
        let expected: Vec<String> = String::from_utf8_lossy(&bytes)
            .split('\n')
            .map(|segment| segment.trim().to_string())
            .filter(|segment| !segment.is_empty())
            .collect();
        // A runtime that cannot start fails the property outright, not with
        // silently-empty expectations.
        let (lines, toolong) = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt.block_on(drain_lines(bytes)),
            Err(err) => {
                prop_assert!(false, "tokio runtime unavailable: {err}");
                return Ok(());
            }
        };
        prop_assert_eq!(toolong, 0, "4 KiB lines are far below the 1 MiB cap");
        prop_assert_eq!(lines, expected, "codec must split exactly on newlines (blank = keep-alive)");
    }

    // Frame boundaries: two lines fed together come out one by one, in
    // order. The oracle splits on every newline (either argument may itself
    // contain newline bytes); the property pins that the codec finds each
    // boundary exactly.
    #[test]
    fn codec_preserves_line_boundaries(a in arbitrary_line_bytes(), b in arbitrary_line_bytes()) {
        let mut joined = a.clone();
        joined.push(b'\n');
        joined.extend_from_slice(&b);
        let expected: Vec<String> = String::from_utf8_lossy(&joined)
            .split('\n')
            .map(|segment| segment.trim().to_string())
            .filter(|segment| !segment.is_empty())
            .collect();
        let (lines, toolong) = match tokio::runtime::Runtime::new() {
            Ok(rt) => rt.block_on(drain_lines(joined)),
            Err(err) => {
                prop_assert!(false, "tokio runtime unavailable: {err}");
                return Ok(());
            }
        };
        prop_assert_eq!(toolong, 0, "4 KiB lines are far below the 1 MiB cap");
        prop_assert_eq!(lines, expected);
    }

    // M25 T1/T2 (protocol deserialization): `decode_request` is total over
    // arbitrary lines — either `Ok(…)` or a coded error envelope, never a
    // panic, and every rejection is a JSON `type: "error"` envelope that
    // carries a registry code.
    #[test]
    fn decode_request_is_total_and_rejections_are_coded(line in arbitrary_line_bytes()) {
        let text = String::from_utf8_lossy(&line).into_owned();
        match decode_request(&text) {
            Ok(decoded) => {
                if let Some((version, _id, _method, _params)) = decoded {
                    prop_assert_eq!(version, 2u16, "routable requests speak v2");
                }
            }
            Err(rejection) => {
                let text = serde_json::to_string(rejection.as_ref()).map_err(|_| TestCaseError::Fail(
                    "rejection envelope must serialize".into()
                ))?;
                let parsed: serde_json::Value = serde_json::from_str(&text).map_err(|_| TestCaseError::Fail(
                    "rejection envelope must be JSON".into()
                ))?;
                let rejection_note = format!("rejections are kind:error envelopes (REQ-003): {text}");
                let coded_note = format!("coded rejections carry a registry code: {text}");
                prop_assert_eq!(parsed.get("kind").and_then(|k| k.as_str()), Some("error"), "{}", rejection_note);
                prop_assert!(
                    parsed.pointer("/error/code").is_some_and(|c| c.as_u64().is_some()),
                    "{}", coded_note
                );
            }
        }
    }
}

/// A line beyond [`MAX_LINE_BYTES`] is refused with [`LineTooLong`] (REQ-041),
/// and the error reports how many bytes were drained — the targeted
/// over-cap shape the property suite deliberately keeps out of the 4 KiB
/// random draws.
#[tokio::test]
async fn oversized_line_is_refused_and_drained() {
    let over = MAX_LINE_BYTES + 512;
    let mut bytes = vec![b'a'; over];
    bytes.push(b'\n');
    bytes.extend_from_slice(b"{\"v\":2}");
    let (mut tx, rx) = duplex(64);
    let mut reader = BufReader::new(rx);
    let feeder = tokio::spawn(async move {
        let _ = tx.write_all(&bytes).await; // best-effort write; the reader consumes concurrently
        let _ = tx.shutdown().await; // best-effort hang-up; the read side sees EOF
    });
    match read_line_bounded(&mut reader).await {
        Err(LineTooLong { discarded }) => {
            // M25 finding, pinned as a regression: the drain count covers
            // every over-cap byte — the cap-sized prefix already buffered is
            // not "drained", the rest (512 bytes here) is.
            assert_eq!(
                discarded,
                over - MAX_LINE_BYTES,
                "every over-cap byte is reported"
            );
        }
        other => {
            assert!(
                matches!(other, Err(LineTooLong { .. })),
                "an over-cap line must be refused, got {other:?}"
            );
        }
    }
    let next = read_line_bounded(&mut reader).await;
    assert!(next.is_ok(), "connection stays usable after a refusal");
    let _ = feeder.await; // rejoin the feeder; errors are irrelevant after the refusal
}
