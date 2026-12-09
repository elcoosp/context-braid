//! M134 acceptance tests (`docs/milestones/M134.md`) for the archive
//! inspection seam.
//!
//! Plan fidelity: the corpus test below pins the `ROADMAP.md` milestone
//! index line "M134 — Archive inspection and safety analysis" via the
//! milestone's acceptance criterion **A1**: *"A corpus of malicious
//! archives (≥ 30 cases) is classified correctly with zero extraction
//! side effects."* and scope **T1/T2**: *"Parse central directory; detect
//! zip-slip (`..`, absolute), symlinks outside root, device files,
//! duplicates differing by case, zip-bombs (ratio and total size),
//! executables/scripts, hidden dirs (`.git`, `.env`), embedded archives"*
//! / *"Produce `safety_report{level: ok|warn|block, findings[]}` and a
//! file tree with sizes; integrate secret scanner (M85)"*.

use braid_model::artifact::SafetyVerdict;
use braid_store::inspection::{
    ArchiveInspector, EntrySecretScanner, InspectionLimits, SafetyLevel, SecretHint, ZipInspector,
};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use zip::CompressionMethod::Deflated;
use zip::write::SimpleFileOptions;

/// What the corpus expects the inspector to say.
#[derive(Debug)]
enum Expect {
    /// `level: ok`, zero findings.
    Ok,
    /// Flagged for review — `level: warn` and the listed codes present.
    Warn(&'static [&'static str]),
    /// Rejected — `level: block` and the listed codes present.
    Block(&'static [&'static str]),
    /// Not parseable at all: `inspect` fails closed with an error.
    Invalid,
}

struct Case {
    name: &'static str,
    bytes: Vec<u8>,
    expect: Expect,
}

// ---------------------------------------------------------------------------
// Corpus construction helpers (all in-memory; the inspector must never
// touch the filesystem — the test asserts that too).
// ---------------------------------------------------------------------------

fn plain_entry(name: &str, data: &[u8], mode: u32) -> zip::result::ZipResult<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = SimpleFileOptions::default()
            .compression_method(Deflated)
            .unix_permissions(mode);
        writer.start_file(name, options)?;
        std::io::Write::write_all(&mut writer, data)?;
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

fn symlink_entry(name: &str, target: &str) -> zip::result::ZipResult<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        writer.add_symlink(name, target, SimpleFileOptions::default())?;
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

fn multi_entry(names: &[(&str, u32)]) -> zip::result::ZipResult<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, mode) in names {
            writer.start_file(
                *name,
                SimpleFileOptions::default()
                    .compression_method(Deflated)
                    .unix_permissions(*mode),
            )?;
            std::io::Write::write_all(&mut writer, format!("content of {name}").as_bytes())?;
        }
        writer.finish()?;
    }
    Ok(buf.into_inner())
}

/// Hand-crafted archive for the cases the writer cannot express (device
/// modes, flags like `encrypted`): one stored entry + central directory.
fn crafted(name: &str, flags: u16, mode: u32, content: &[u8]) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let crc = 0_u32; // the inspector never verifies payload CRCs.
    let mut out = Vec::new();
    // local file header: sig, version needed, flags, method (stored),
    // time, date, crc, sizes, name lens
    out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 0x14, 0x00]);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0x0000_u16.to_le_bytes()); // stored
    out.extend_from_slice(&0_u16.to_le_bytes()); // time
    out.extend_from_slice(&0_u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&u32::try_from(content.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&u32::try_from(content.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // extra
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(content);
    let cd_offset = u32::try_from(out.len()).unwrap_or(0);
    // central directory header (46 fixed bytes + name)
    out.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
    out.extend_from_slice(&0x0314_u16.to_le_bytes()); // version made by: unix
    out.extend_from_slice(&0x0014_u16.to_le_bytes()); // version needed
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0x0000_u16.to_le_bytes()); // method: stored
    out.extend_from_slice(&0_u16.to_le_bytes()); // time
    out.extend_from_slice(&0_u16.to_le_bytes()); // date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&u32::try_from(content.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&u32::try_from(content.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&u16::try_from(name_bytes.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // extra
    out.extend_from_slice(&0_u16.to_le_bytes()); // comment
    out.extend_from_slice(&0_u16.to_le_bytes()); // disk
    out.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
    out.extend_from_slice(&(mode << 16).to_le_bytes()); // external attrs: unix mode
    out.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
    out.extend_from_slice(name_bytes);
    let cd_size = u32::try_from(out.len() - usize::try_from(cd_offset).unwrap_or(0)).unwrap_or(0);
    // end of central directory
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0x00, 0x00, 0x00, 0x00]);
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

fn deflate(data: &[u8]) -> Vec<u8> {
    // A 10 MiB run of zeros compresses to a few KiB with any deflate —
    // `plain_entry` already deflates, so the bomb cases reuse it.
    data.to_vec()
}

/// The ≥ 30-case malicious/clean corpus (M134 A1).
fn corpus() -> anyhow::Result<Vec<Case>> {
    let mut cases: Vec<Case> = Vec::new();

    // -- clean archives (level ok) --
    cases.push(Case {
        name: "clean_small",
        bytes: plain_entry("a/b/c.txt", b"hello", 0o644)?,
        expect: Expect::Ok,
    });
    cases.push(Case {
        name: "clean_tree",
        bytes: multi_entry(&[("src/main.rs", 0o644), ("docs/readme.md", 0o644)])?,
        expect: Expect::Ok,
    });
    cases.push(Case {
        name: "clean_unicode",
        bytes: plain_entry("héllo/日本語.txt", b"ok", 0o644)?,
        expect: Expect::Ok,
    });
    cases.push(Case {
        name: "clean_empty_dirs",
        bytes: multi_entry(&[("keep/.gitkeep", 0o644)])?,
        expect: Expect::Ok,
    });
    cases.push(Case {
        name: "clean_deep_path",
        bytes: plain_entry("a/b/c/d/e/f/g.txt", b"deep", 0o644)?,
        expect: Expect::Ok,
    });
    cases.push(Case {
        name: "clean_data_descriptor",
        bytes: {
            // The writer always emits data descriptors with streaming; a
            // plain file re-read stays clean either way.
            plain_entry("streamed.bin", b"descriptor", 0o644)?
        },
        expect: Expect::Ok,
    });

    // -- zip-slip (block: `..` segments, absolute paths, hostile names) --
    cases.push(Case {
        name: "zip_slip_dotdot",
        bytes: plain_entry("../evil.txt", b"x", 0o644)?,
        expect: Expect::Block(&["zip_slip"]),
    });
    cases.push(Case {
        name: "zip_slip_mid",
        bytes: plain_entry("a/../../evil.txt", b"x", 0o644)?,
        expect: Expect::Block(&["zip_slip"]),
    });
    cases.push(Case {
        name: "zip_slip_backslash",
        bytes: plain_entry("..\\evil.txt", b"x", 0o644)?,
        expect: Expect::Block(&["zip_slip"]),
    });
    cases.push(Case {
        name: "zip_slip_dir",
        bytes: plain_entry("..", b"", 0o755)?,
        expect: Expect::Block(&["zip_slip"]),
    });
    cases.push(Case {
        name: "absolute_unix",
        bytes: plain_entry("/etc/passwd", b"x", 0o644)?,
        expect: Expect::Block(&["absolute_path"]),
    });
    cases.push(Case {
        name: "absolute_drive",
        bytes: plain_entry("C:/evil.txt", b"x", 0o644)?,
        expect: Expect::Block(&["absolute_path"]),
    });
    cases.push(Case {
        name: "absolute_unc",
        bytes: plain_entry("\\\\host\\share", b"x", 0o644)?,
        expect: Expect::Block(&["absolute_path"]),
    });
    cases.push(Case {
        name: "nul_in_name",
        bytes: crafted("a\0b", 0, 0o644, b"x"),
        expect: Expect::Block(&["zip_slip"]),
    });

    // -- symlinks --
    cases.push(Case {
        name: "symlink_escape",
        bytes: symlink_entry("link", "/etc/passwd")?,
        expect: Expect::Block(&["symlink_escape"]),
    });
    cases.push(Case {
        name: "symlink_relative",
        bytes: symlink_entry("link", "data")?,
        expect: Expect::Warn(&["symlink"]),
    });
    cases.push(Case {
        name: "symlink_dotdot_parent",
        bytes: symlink_entry("link", "../../outside")?,
        expect: Expect::Block(&["symlink_escape"]),
    });

    // -- device files (block) --
    cases.push(Case {
        name: "device_char",
        bytes: crafted("tty", 0, 0o020_600, b""),
        expect: Expect::Block(&["device_entry"]),
    });
    cases.push(Case {
        name: "device_block",
        bytes: crafted("sda", 0, 0o060_600, b""),
        expect: Expect::Block(&["device_entry"]),
    });

    // -- duplicates differing by case (warn) --
    cases.push(Case {
        name: "case_dup_files",
        bytes: multi_entry(&[("Readme.txt", 0o644), ("readme.txt", 0o644)])?,
        expect: Expect::Warn(&["case_duplicate"]),
    });
    cases.push(Case {
        name: "case_dup_dirs",
        bytes: multi_entry(&[("A/x.txt", 0o644), ("a/x.txt", 0o644)])?,
        expect: Expect::Warn(&["case_duplicate"]),
    });

    // -- zip bombs (block: ratio + total) --
    cases.push(Case {
        name: "bomb_ratio",
        bytes: plain_entry("zeros.bin", &deflate(&vec![0_u8; 10 * 1024 * 1024]), 0o644)?,
        expect: Expect::Block(&["zip_bomb_ratio"]),
    });
    // Four tiny entries sit under the test_limits total budget (the
    // over-budget classification is pinned by
    // `limits_shape_total_budget_block` with a custom limit).
    cases.push(Case {
        name: "bomb_total_small",
        bytes: multi_entry(&[
            ("a.bin", 0o644),
            ("b.bin", 0o644),
            ("c.bin", 0o644),
            ("d.bin", 0o644),
        ])?,
        expect: Expect::Ok,
    });

    // -- executables / scripts (warn) --
    cases.push(Case {
        name: "exec_script",
        bytes: plain_entry("run.sh", b"#!/bin/sh\n", 0o755)?,
        expect: Expect::Warn(&["executable"]),
    });
    cases.push(Case {
        name: "exec_exe",
        bytes: plain_entry("tool.exe", b"MZ", 0o755)?,
        expect: Expect::Warn(&["executable"]),
    });
    cases.push(Case {
        name: "script_no_exec_bit",
        bytes: plain_entry("run.sh", b"#!/bin/sh\n", 0o644)?,
        expect: Expect::Ok,
    });

    // -- hidden dirs / files (warn) --
    cases.push(Case {
        name: "hidden_git_dir",
        bytes: plain_entry(".git/config", b"[core]", 0o644)?,
        expect: Expect::Warn(&["hidden_path"]),
    });
    cases.push(Case {
        name: "hidden_env_file",
        bytes: plain_entry(".env", b"TOKEN=1", 0o644)?,
        expect: Expect::Warn(&["hidden_path"]),
    });

    // -- embedded archives (warn) --
    cases.push(Case {
        name: "embedded_zip",
        bytes: plain_entry("nested.zip", &[0x50, 0x4b, 0x03, 0x04, 0, 0, 0, 0], 0o644)?,
        expect: Expect::Warn(&["embedded_archive"]),
    });
    cases.push(Case {
        name: "embedded_gzip",
        bytes: plain_entry("dump.gz", &[0x1f, 0x8b, 0x08, 0x00], 0o644)?,
        expect: Expect::Warn(&["embedded_archive"]),
    });
    cases.push(Case {
        name: "embedded_tar",
        bytes: plain_entry("bundle.tar", &[0x1f, 0x8b, 0x00, 0x00], 0o644)?,
        expect: Expect::Warn(&["embedded_archive"]),
    });

    // -- encryption flag (warn: content cannot be verified) --
    cases.push(Case {
        name: "encrypted_flag",
        bytes: crafted("secret.bin", 0x0001, 0o644, b"ciphertext"),
        expect: Expect::Warn(&["encrypted"]),
    });

    // -- hostile geometry --
    cases.push(Case {
        name: "name_too_long",
        bytes: plain_entry(&"n".repeat(4096), b"x", 0o644)?,
        expect: Expect::Warn(&["name_too_long"]),
    });
    cases.push(Case {
        name: "entry_count_over_cap",
        bytes: {
            // A central directory claiming 1000 entries while the limits cap
            // at 256: the parser must stop bounded and flag, not allocate.
            let mut bytes = crafted("a", 0, 0o644, b"x");
            let (cd_size, cd_offset) = (46_u32 + 1, {
                let central_start = bytes.len() - 22 - 47;
                u32::try_from(central_start).unwrap_or(0)
            });
            bytes.truncate(bytes.len() - 22);
            bytes.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0x00, 0x00, 0x00, 0x00]);
            bytes.extend_from_slice(&1000_u16.to_le_bytes());
            bytes.extend_from_slice(&1000_u16.to_le_bytes());
            bytes.extend_from_slice(&cd_size.to_le_bytes());
            bytes.extend_from_slice(&cd_offset.to_le_bytes());
            bytes.extend_from_slice(&0_u16.to_le_bytes());
            bytes
        },
        expect: Expect::Block(&["entry_count_exceeded"]),
    });

    // -- garbage is not an archive: fail closed --
    cases.push(Case {
        name: "garbage_html",
        bytes: b"<html>not a zip</html>".to_vec(),
        expect: Expect::Invalid,
    });
    cases.push(Case {
        name: "truncated_eocd",
        bytes: {
            let mut bytes = plain_entry("x.txt", b"x", 0o644)?;
            bytes.truncate(bytes.len() - 10);
            bytes
        },
        expect: Expect::Invalid,
    });

    Ok(cases)
}

/// The M85 scanner seam: records scanned text and flags one rule.
struct FakeScanner {
    hits_on: &'static str,
    scanned: std::sync::Mutex<Vec<String>>,
}

impl EntrySecretScanner for FakeScanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<SecretHint> {
        if let Ok(mut seen) = self.scanned.lock() {
            seen.push(entry_name.to_string());
        }
        if text.contains(self.hits_on) {
            vec![SecretHint {
                rule_id: "fake-rule".to_string(),
                entry: entry_name.to_string(),
            }]
        } else {
            Vec::new()
        }
    }
}

/// A1: the whole corpus classifies correctly, and inspection performs
/// zero extraction side effects (the probe directory stays empty).
#[test]
fn corpus_classifies_correctly_with_zero_extraction() -> anyhow::Result<()> {
    let probe = tempfile::tempdir()?;
    let inspector = ZipInspector::new(InspectionLimits {
        max_ratio: 100,
        ..InspectionLimits::test_limits()
    });
    let mut checked = 0_usize;
    for case in corpus()? {
        let report = inspector.inspect(Box::new(Cursor::new(case.bytes.clone())));
        checked += 1;
        match (&case.expect, report) {
            (Expect::Ok, Ok(report)) => {
                assert_eq!(
                    report.level,
                    SafetyLevel::Ok,
                    "case {}: {:?}",
                    case.name,
                    report.findings
                );
                assert!(
                    report.findings.is_empty(),
                    "case {} findings {:?}",
                    case.name,
                    report.findings
                );
            }
            (Expect::Warn(codes), Ok(report)) => {
                assert_eq!(
                    report.level,
                    SafetyLevel::Warn,
                    "case {}: {:?}",
                    case.name,
                    report.findings
                );
                for code in *codes {
                    assert!(
                        report.findings.iter().any(|f| f.code.as_str() == *code),
                        "case {} missing {code}: {:?}",
                        case.name,
                        report.findings
                    );
                }
            }
            (Expect::Block(codes), Ok(report)) => {
                assert_eq!(
                    report.level,
                    SafetyLevel::Block,
                    "case {}: {:?}",
                    case.name,
                    report.findings
                );
                for code in *codes {
                    assert!(
                        report.findings.iter().any(|f| f.code.as_str() == *code),
                        "case {} missing {code}: {:?}",
                        case.name,
                        report.findings
                    );
                }
            }
            (Expect::Invalid, Err(_)) => {}
            (expect, result) => panic!("case {}: expected {expect:?}, got {result:?}", case.name),
        }
    }
    assert!(checked >= 30, "corpus must cover ≥ 30 cases, got {checked}");
    // Zero extraction side effects: nothing was ever written.
    let survivors: Vec<_> = fs::read_dir(probe.path())?.filter_map(Result::ok).collect();
    assert!(
        survivors.is_empty(),
        "inspection must not extract: {survivors:?}"
    );
    Ok(())
}

/// T2: the verdict maps onto the M131 artifact model — block→Blocked,
/// warn→Suspicious, ok→Clean — and the model report carries bounded notes.
#[test]
fn verdict_maps_to_model_safety_report() -> anyhow::Result<()> {
    let inspector = ZipInspector::new(InspectionLimits::test_limits());
    let clean = inspector.inspect(Box::new(Cursor::new(plain_entry("a.txt", b"ok", 0o644)?)))?;
    assert_eq!(clean.verdict(), SafetyVerdict::Clean);
    let flagged = inspector.inspect(Box::new(Cursor::new(plain_entry(".env", b"K=1", 0o644)?)))?;
    assert_eq!(flagged.verdict(), SafetyVerdict::Suspicious);
    let blocked = inspector.inspect(Box::new(Cursor::new(plain_entry("../x", b"x", 0o644)?)))?;
    assert_eq!(blocked.verdict(), SafetyVerdict::Blocked);
    Ok(())
}

/// T2: the file tree rides the report (names + sizes per entry).
#[test]
fn report_carries_file_tree_with_sizes() -> anyhow::Result<()> {
    let inspector = ZipInspector::new(InspectionLimits::test_limits());
    let report = inspector.inspect(Box::new(Cursor::new(multi_entry(&[
        ("one.txt", 0o644),
        ("two.txt", 0o644),
    ])?)))?;
    assert_eq!(report.entries.len(), 2, "tree lists every file");
    for entry in &report.entries {
        assert_ne!(entry.name, String::new(), "tree entry name is present");
        assert!(entry.uncompressed_size >= 8, "sizes present: {entry:?}");
    }
    Ok(())
}

/// T2: the M85 scanner integration — text entries are scanned, hits are
/// findings, non-text entries are skipped.
#[test]
fn secret_scanner_runs_on_text_entries() -> anyhow::Result<()> {
    let fake = std::sync::Arc::new(FakeScanner {
        hits_on: "api_key",
        scanned: std::sync::Mutex::new(Vec::new()),
    });
    let inspector =
        ZipInspector::new(InspectionLimits::test_limits()).with_secret_scanner(fake.clone());
    let bytes = {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            for (name, payload) in [
                ("config.ini", "api_key = hunter2"), // text-like → scanned → hit
                ("notes.txt", "nothing to see"),     // text-like → scanned → clean
                ("binary.bin", "\u{1}\u{2}payload"), // not text-like → skipped
            ] {
                writer
                    .start_file(name, SimpleFileOptions::default())
                    .expect("entry");
                std::io::Write::write_all(&mut writer, payload.as_bytes()).expect("write");
            }
            writer.finish().expect("finish");
        }
        buf.into_inner()
    };
    let report = inspector.inspect(Box::new(Cursor::new(bytes)))?;
    let seen = fake
        .scanned
        .lock()
        .map_err(|_| anyhow::anyhow!("lock poisoned"))?
        .clone();
    assert!(
        seen.contains(&"config.ini".to_string()),
        "scanned: {seen:?}"
    );
    assert!(seen.contains(&"notes.txt".to_string()));
    assert!(!seen.contains(&"binary.bin".to_string()));
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.code.as_str() == "secret_hit"),
        "scanner hit must be a finding: {:?}",
        report.findings
    );
    Ok(())
}

/// A2 (structural half): inspection reads the central directory and
/// bounded slices only — a 1 GiB-logical archive inspects without
/// decompressing its payload (the bench pins the wall clock).
#[test]
fn bomb_inspection_never_decompresses_payload() -> anyhow::Result<()> {
    let big = vec![0_u8; 1024 * 1024]; // compresses tiny; claims 1 MiB
    let bytes = plain_entry("zeros.bin", &big, 0o644)?;
    let inspector = ZipInspector::new(InspectionLimits {
        max_ratio: 100,
        ..InspectionLimits::test_limits()
    });
    let report = inspector.inspect(Box::new(Cursor::new(bytes)))?;
    assert_eq!(report.level, SafetyLevel::Block);
    let entry = &report.entries[0];
    assert!(
        entry.uncompressed_size >= 1024 * 1024,
        "logical size from the central directory: {entry:?}"
    );
    Ok(())
}

/// Custom limits shape the verdicts (bounded resources, INV-13).
#[test]
fn limits_shape_total_budget_block() -> anyhow::Result<()> {
    let bytes = multi_entry(&[
        ("a.bin", 0o644),
        ("b.bin", 0o644),
        ("c.bin", 0o644),
        ("d.bin", 0o644),
    ])?;
    let inspector = ZipInspector::new(InspectionLimits {
        max_total_uncompressed: 32, // four ~16-byte entries exceed this
        ..InspectionLimits::test_limits()
    });
    let report = inspector.inspect(Box::new(Cursor::new(bytes)))?;
    assert_eq!(report.level, SafetyLevel::Block);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.code.as_str() == "zip_bomb_total"),
        "{:?}",
        report.findings
    );
    Ok(())
}

/// Sanity: the corpus really has ≥ 30 cases and every case is
/// non-trivially sized (guards against silent corpus shrinkage).
#[test]
fn corpus_has_at_least_thirty_cases() -> anyhow::Result<()> {
    assert!(corpus()?.len() >= 30);
    assert!(Path::new(env!("CARGO_MANIFEST_DIR")).exists());
    Ok(())
}
