//! M134 archive-inspection benchmark (`docs/milestones/M134.md` A2): the
//! inspection of a 1 GB-logical archive must stay cheap and memory-flat —
//! the parser reads the central directory and bounded slices, never the
//! payload (INV-16: budgets are code; the structural < 50 MB RAM bound
//! holds because only metadata plus capped scans are ever buffered).

use braid_store::inspection::{
    ArchiveInspector as _, EntrySecretScanner, InspectionLimits, SecretHint, ZipInspector,
};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::io::Cursor;
use std::sync::OnceLock;
use zip::CompressionMethod::Deflated;
use zip::write::SimpleFileOptions;

/// An archive whose single entry *claims* 1 GiB uncompressed (central
/// directory metadata; the inspector must never touch the payload).
fn one_gib_claim() -> Vec<u8> {
    craft_claimed("zeros.bin", 1024 * 1024 * 1024, b"tiny")
}

/// A realistic wide archive: 2000 small deflated entries.
fn wide_archive() -> Vec<u8> {
    static WIDE: OnceLock<Vec<u8>> = OnceLock::new();
    WIDE.get_or_init(|| build_wide().unwrap_or_default())
        .clone()
}

fn build_wide() -> std::io::Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for index in 0..2000_u32 {
            let name = format!("dir{}/file{}.txt", index % 37, index);
            writer.start_file(
                name,
                SimpleFileOptions::default().compression_method(Deflated),
            )?;
            std::io::Write::write_all(
                &mut writer,
                format!("content {index} lorem ipsum").as_bytes(),
            )?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

/// A text archive the scanner path decompresses (bounded per-entry).
fn text_archive() -> Vec<u8> {
    static TEXT: OnceLock<Vec<u8>> = OnceLock::new();
    TEXT.get_or_init(|| build_text().unwrap_or_default())
        .clone()
}

fn build_text() -> std::io::Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for index in 0..200_u32 {
            writer.start_file(
                format!("src/module{index}.rs"),
                SimpleFileOptions::default(),
            )?;
            let body = format!("pub fn f{index}() -> u32 {{ {index} }}\n").repeat(8);
            std::io::Write::write_all(&mut writer, body.as_bytes())?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

/// Hand-crafted central directory claiming `claimed` uncompressed bytes.
fn craft_claimed(name: &str, claimed: u32, content: &[u8]) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00]);
    out.extend_from_slice(&0x0000_0800_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes()); // crc
    out.extend_from_slice(&claimed.to_le_bytes()); // compressed (claimed)
    out.extend_from_slice(&claimed.to_le_bytes()); // uncompressed (claimed)
    out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(content);
    let cd_offset = u32::try_from(out.len()).unwrap_or(0);
    out.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
    out.extend_from_slice(&0x0314_u16.to_le_bytes()); // version made by: unix
    out.extend_from_slice(&0x0014_u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0_u16.to_le_bytes()); // flags
    out.extend_from_slice(&0x0000_0800_u16.to_le_bytes()); // stored
    out.extend_from_slice(&0_u16.to_le_bytes()); // time
    out.extend_from_slice(&0_u16.to_le_bytes()); // date
    out.extend_from_slice(&0_u32.to_le_bytes()); // crc
    out.extend_from_slice(&claimed.to_le_bytes());
    out.extend_from_slice(&claimed.to_le_bytes());
    out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // extra
    out.extend_from_slice(&0_u16.to_le_bytes()); // comment
    out.extend_from_slice(&0_u16.to_le_bytes()); // disk
    out.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
    out.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
    out.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
    out.extend_from_slice(name_bytes);
    let cd_size = u32::try_from(out.len() - usize::try_from(cd_offset).unwrap_or(0)).unwrap_or(0);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0x00, 0x00, 0x00, 0x00]);
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

struct NoScanner;

impl EntrySecretScanner for NoScanner {
    fn scan_entry(&self, _entry_name: &str, _text: &str) -> Vec<SecretHint> {
        Vec::new()
    }
}

fn bench_inspect(c: &mut Criterion) {
    let inspector = ZipInspector::new(InspectionLimits::default());
    let scanning = ZipInspector::new(InspectionLimits::default())
        .with_secret_scanner(std::sync::Arc::new(NoScanner));

    c.bench_function("inspection/one_gib_claim_metadata", |b| {
        b.iter_batched(
            one_gib_claim,
            |bytes| black_box(inspector.inspect(Box::new(Cursor::new(bytes))).is_ok()),
            BatchSize::SmallInput,
        );
    });
    c.bench_function("inspection/wide_2000_entries", |b| {
        b.iter_batched(
            wide_archive,
            |bytes| black_box(inspector.inspect(Box::new(Cursor::new(bytes))).is_ok()),
            BatchSize::LargeInput,
        );
    });
    c.bench_function("inspection/text_scan_200_entries", |b| {
        b.iter_batched(
            text_archive,
            |bytes| black_box(scanning.inspect(Box::new(Cursor::new(bytes))).is_ok()),
            BatchSize::LargeInput,
        );
    });
}

criterion_group!(inspection_benches, bench_inspect);
criterion_main!(inspection_benches);
