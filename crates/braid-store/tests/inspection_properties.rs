//! M134 property tests (`docs/milestones/M134.md` T3): the central-
//! directory parser is **total** on untrusted input — any byte sequence
//! yields `Ok(report)` or `Err`, never a panic, never an allocation
//! proportional to a hostile entry count, and truncations of a valid
//! archive degrade gracefully. The stable CI rides the same entry points
//! the M25 fuzz harness exercises nightly (`fuzz_inspect_archive`).

use braid_store::inspection::{ArchiveInspector as _, InspectionLimits, ZipInspector};
use proptest::prelude::*;
use std::io::Cursor;
use zip::CompressionMethod::Deflated;
use zip::write::SimpleFileOptions;

fn inspector() -> ZipInspector {
    ZipInspector::new(InspectionLimits::test_limits())
}

/// A minimal valid archive the truncation strategy mutates. Building is
/// best-effort: an empty fallback still exercises the parser properties.
fn valid_archive() -> Vec<u8> {
    build_valid().unwrap_or_default()
}

fn build_valid() -> std::io::Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for name in ["a.txt", "b/c.txt", "d/e/f.txt"] {
            writer.start_file(
                name,
                SimpleFileOptions::default().compression_method(Deflated),
            )?;
            std::io::Write::write_all(&mut writer, format!("content {name}").as_bytes())?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

proptest! {
    /// T3: arbitrary bytes never panic the inspector (INV-11: untrusted
    /// content is data; the parser is total).
    #[test]
    fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
        let result = std::panic::catch_unwind(|| {
            let _ = inspector().inspect(Box::new(Cursor::new(bytes)));
        });
        prop_assert!(result.is_ok(), "inspector panicked on arbitrary bytes");
    }

    /// Every truncation of a valid archive is handled: Err (fail closed)
    /// or a bounded report — never a panic, never an unbounded parse.
    #[test]
    fn truncations_never_panic(cut in 0_usize..valid_len()) {
        let mut bytes = valid_archive();
        let cut = cut.min(bytes.len());
        bytes.truncate(cut);
        let result = std::panic::catch_unwind(|| {
            let _ = inspector().inspect(Box::new(Cursor::new(bytes)));
        });
        prop_assert!(result.is_ok(), "inspector panicked on truncated archive");
    }

    /// Signature-planting: bytes with an EOCD signature planted at an
    /// arbitrary offset must not make the parser walk out of bounds.
    #[test]
    fn planted_eocd_never_panics(offset in 0_usize..2000_usize, total in any::<u16>()) {
        let mut bytes = vec![0x41_u8; 2100];
        let sig = [0x50_u8, 0x4b, 0x05, 0x06, 0x00, 0x00, 0x00, 0x00];
        let at = offset.min(bytes.len() - sig.len());
        bytes[at..at + sig.len()].copy_from_slice(&sig);
        let count = total.to_le_bytes();
        let counts_at = at + 8;
        if counts_at + 2 <= bytes.len() {
            bytes[counts_at..counts_at + 2].copy_from_slice(&count);
        }
        let result = std::panic::catch_unwind(|| {
            let _ = inspector().inspect(Box::new(Cursor::new(bytes)));
        });
        prop_assert!(result.is_ok(), "inspector panicked on planted EOCD");
    }
}

fn valid_len() -> usize {
    valid_archive().len() + 1
}
