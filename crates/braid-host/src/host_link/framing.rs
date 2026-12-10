//! M51 A2 framing (`docs/milestones/M51.md`): the lenient frame reader —
//! an oversized native-messaging frame is discarded in bounded chunks and
//! reported, so the host answers the browser locally instead of killing the
//! port (the H-007 ceilings without the fatal overshoot).

use crate::{MAX_INBOUND_FRAME_BYTES, MAX_OUTBOUND_FRAME_BYTES};
use serde_json::json;
use std::io::{self, Read};

/// How a `read_frame_lenient` call resolved (M51 A2: oversized frames are
/// reported, not fatal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameRead {
    /// One complete frame payload.
    Frame(String),
    /// The frame exceeded [`MAX_INBOUND_FRAME_BYTES`]; its payload was
    /// discarded so the stream framing stays usable.
    TooLarge {
        /// The untrusted declared length.
        bytes: usize,
    },
    /// Clean EOF (the browser closed the pipe).
    Eof,
}

/// `read_frame` without the fatal overshoot (M51 A2): an oversized frame is
/// discarded in bounded chunks — the stream framing stays usable and the
/// caller answers the browser locally instead of killing the port.
///
/// # Errors
///
/// Returns an I/O error on pipe failures (not on oversized frames — those
/// are [`FrameRead::TooLarge`]).
pub fn read_frame_lenient(r: &mut impl Read) -> Result<FrameRead, io::Error> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(FrameRead::Eof),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_INBOUND_FRAME_BYTES {
        discard_bytes(r, len)?;
        return Ok(FrameRead::TooLarge { bytes: len });
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let payload =
        String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(FrameRead::Frame(payload))
}

/// Discards `len` bytes in bounded chunks without ever allocating from the
/// untrusted length.
fn discard_bytes(r: &mut impl Read, len: usize) -> Result<(), io::Error> {
    let mut chunk = [0u8; 8192];
    let mut remaining = len;
    while remaining > 0 {
        let take = chunk.len().min(remaining);
        let read = r.read(&mut chunk[..take])?;
        if read == 0 {
            // The peer vanished mid-frame; nothing more to discard.
            return Ok(());
        }
        remaining -= read;
    }
    Ok(())
}

/// The local rejection for an oversized outbound request (M51 A2).
#[must_use]
pub fn oversized_outbound_reply(id: &str) -> String {
    json!({
        "type": "error",
        "id": id,
        "code": 1003,
        "message": format!(
            "E1003: request exceeds the browser's {} byte outbound limit and was rejected locally",
            MAX_OUTBOUND_FRAME_BYTES
        ),
    })
    .to_string()
}

/// The local rejection for an oversized inbound frame (M51 A2): names the
/// limit so the sender knows what to shrink.
#[must_use]
pub fn oversized_inbound_reply(bytes: usize) -> String {
    json!({
        "type": "error",
        "code": 1003,
        "message": format!(
            "E1003: inbound frame of {bytes} bytes exceeds the {MAX_INBOUND_FRAME_BYTES} byte limit"
        ),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_inbound_reply_names_the_limit() {
        let reply = oversized_inbound_reply(MAX_INBOUND_FRAME_BYTES + 7);
        assert!(reply.contains("E1003"));
        assert!(reply.contains("byte limit"));
    }
}
