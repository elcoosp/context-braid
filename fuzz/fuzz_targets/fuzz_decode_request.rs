//! M25 T1 fuzz target — protocol deserialization: arbitrary lines through
//! the v2 request decoder and both envelope types must yield coded results,
//! never a panic (INV-10).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _decoded = braid_daemon::protocol_v2::decode_request(text);
    let _v1: Result<braid_proto::IpcMessage, _> = serde_json::from_str(text);
    let _v2: Result<braid_proto::v2::Envelope, _> = serde_json::from_str(text);
});
