//! M25 T1 fuzz target — the M134 archive inspector (INV-11/INV-13): an
//! arbitrary byte stream yields `Ok(report)` or `Err` — never a panic,
//! never an extraction side effect, never an allocation proportional to
//! a hostile entry count. The stable CI pins the same properties through
//! `crates/braid-store/tests/inspection_properties.rs`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use braid_store::inspection::ArchiveInspector as _;

fuzz_target!(|data: &[u8]| {
    let inspector = braid_store::inspection::ZipInspector::new(
        braid_store::inspection::InspectionLimits::default(),
    );
    let report = inspector.inspect(Box::new(std::io::Cursor::new(data.to_vec())));
    if let Ok(report) = report {
        // Bounded invariants that must hold for any accepted parse.
        assert!(
            report.entries.len() <= 65_536,
            "entry tree escaped the default cap"
        );
        assert!(report.findings.len() <= 4096, "findings escaped the cap");
        for entry in &report.entries {
            assert!(entry.name.chars().count() <= 1024, "name escaped the cap");
        }
    }
});
