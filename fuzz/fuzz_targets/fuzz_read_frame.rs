//! M25 T1 fuzz target — native-messaging frame reader (H-007): arbitrary
//! byte streams must parse to `None`/`Some(payload)`/typed error, never a
//! panic and never an allocation driven by the untrusted length.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut cursor = std::io::Cursor::new(data);
    let _parsed = braid_host::read_frame(&mut cursor);
});
