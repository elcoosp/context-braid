//! The v2 routing error type (M29 T3's coded-error plumbing): a mechanical
//! M1 A3 split from `mod.rs` so the router file honors the source-file
//! budget (`braid-model/tests/source_file_budget.rs`) now that the M96
//! slice-3 `settings_router.rs` split landed — the public paths are
//! unchanged (`crate::protocol_v2::V2Error` re-exports from `mod.rs`).

use crate::protocol_v2::codes;

/// Typed routing error: a coded `ProtocolError` so the mapper can build the
/// correlated error envelope (REQ-002/REQ-007).
#[derive(Debug)]
pub(crate) struct V2Error {
    pub code: u16,
    pub message: String,
}

impl V2Error {
    pub(crate) fn new(code: u16, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<anyhow::Error> for V2Error {
    fn from(err: anyhow::Error) -> Self {
        // M29 T3: typed `CodedError`s carry their registry code directly
        // (REQ-046: no unknown codes); existing M0 handlers encode their
        // registry code as an `Ennnn:` message prefix; anything else maps
        // to the generic `4000` handler failure (M0 behavior — the
        // connection never closes on an error).
        if let Some(coded) = err.downcast_ref::<braid_proto::error_codes::CodedError>() {
            return V2Error::new(coded.code.code(), coded.message.clone());
        }
        code_from_anyhow(&err).map_or_else(
            || V2Error::new(codes::HANDLER_FAILED, format!("{err:#}")),
            |(code, message)| V2Error { code, message },
        )
    }
}

/// Extracts an `Ennnn` registry code from an anyhow error message.
fn code_from_anyhow(err: &anyhow::Error) -> Option<(u16, String)> {
    let msg = err.to_string();
    let rest = msg.strip_prefix('E')?;
    let digits = rest.get(0..4)?;
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let code = digits.parse::<u16>().ok()?;
    let message = rest
        .get(4..)
        .map_or_else(String::new, |tail| tail.trim_start().to_string());
    let message = if message.is_empty() {
        format!("handler reported code E{code}")
    } else {
        message
    };
    Some((code, message))
}
