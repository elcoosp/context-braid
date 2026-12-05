//! Error-registry benchmark (M29, `docs/milestones/M29.md`; the `[[bench]]`
//! target the crate manifest declares): pins the cost of building coded,
//! actionable errors on the hot rejection path — every daemon rejection
//! composes a [`braid_proto::error_codes::ProtocolError`] from the registry.
//! Runs with `cargo test -p braid-proto --bench error_codes_bench` or
//! `cargo bench -p braid-proto` (harness-free, prints one line). Budget
//! enforcement arrives with M27, which adds the criterion codec benches.

use braid_proto::error_codes::{ErrorCode, protocol_error, protocol_error_from_code};
use std::time::Instant;

/// The transport + validation codes every client hit most often (§9 registry,
/// the classes E1xxx/E2xxx/E3xxx).
const HOT_CODES: [ErrorCode; 6] = [
    ErrorCode::FrameLimitExceeded,
    ErrorCode::MalformedJson,
    ErrorCode::NativeMessagingFrameLimitExceeded,
    ErrorCode::UnknownEnvelopeKind,
    ErrorCode::DaemonSocketUnavailable,
    ErrorCode::FieldMismatch,
];

fn main() {
    const ITERATIONS: usize = 50_000;
    let started = Instant::now();
    let mut sink = 0usize;
    for iteration in 0..ITERATIONS {
        let code = HOT_CODES[iteration % HOT_CODES.len()];
        let built = protocol_error(code, "bench rejection");
        sink += usize::try_from(built.code).unwrap_or(0);
        let numeric = u16::try_from(1000 + iteration % 30).unwrap_or(1000);
        let looked_up = protocol_error_from_code(numeric, "bench lookup");
        sink += usize::try_from(looked_up.code).unwrap_or(0);
    }
    let elapsed = started.elapsed();
    std::hint::black_box(sink);
    let per_call_us =
        elapsed.as_secs_f64() * 1_000_000.0 / f64::from(u32::try_from(ITERATIONS * 2).unwrap_or(1));
    println!(
        "error_codes_bench: {ITERATIONS} x2 registry compositions in {elapsed:.1?} ({per_call_us:.3} us/composition)"
    );
}
