//! The M147 repo-snapshot export tests (`docs/milestones/M147.md`).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//!
//! > **A1.** Export excludes ignored/secret/binary-bloat files and is
//! > byte-reproducible.
//! > **A2.** Incremental export for a 10-file change is < 1 % of full
//! > size.
//!
//! T1 (modes, deterministic ZIP), T2 (manifest + README, incremental
//! relative to a previous snapshot) and T3 (the `file_upload` capability
//! the caller consults from the forge matrix) are pinned alongside.

use braid_store::inspection::EntrySecretScanner;
use braid_store::pack::ExclusionReason;
use braid_store::snapshot_export::{
    SnapshotExporter, SnapshotLimits, SnapshotManifest, SnapshotMode, SnapshotRequest,
    ZipSnapshotExporter,
};
use std::io::Write as _;
use std::sync::{Arc, Mutex};

/// Writes `content` to `root/rel`, creating parent directories (the
/// test bodies `.expect` the fixture writes).
fn put(root: &std::path::Path, rel: &str, content: &str) -> std::io::Result<()> {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(content.as_bytes())
}

/// A scanner that flags the planted marker.
struct MarkerScanner {
    hits: Mutex<usize>,
}

impl EntrySecretScanner for MarkerScanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<braid_store::inspection::SecretHint> {
        if text.contains("PLANTED_SECRET_VALUE") {
            let mut hits = self
                .hits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *hits += 1;
            return vec![braid_store::inspection::SecretHint {
                rule_id: "generic_assignment".to_string(),
                entry: entry_name.to_string(),
            }];
        }
        Vec::new()
    }
}

fn exporter() -> ZipSnapshotExporter {
    ZipSnapshotExporter::new(SnapshotLimits::test_limits()).with_secret_scanner(Arc::new(
        MarkerScanner {
            hits: Mutex::new(0),
        },
    ))
}

/// A small fixture repo: sources, an ignored build dir, a binary, an
/// LFS pointer and a secret-bearing file.
fn fixture_repo() -> std::io::Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    put(root.path(), ".gitignore", "build/\nnode_modules/\n")?;
    put(
        root.path(),
        "src/main.rs",
        "fn alpha() -> u32 {\n    1\n}\n",
    )?;
    put(root.path(), "src/lib.rs", "pub mod main;\n")?;
    put(root.path(), "docs/readme.md", "# demo\n")?;
    for index in 0..8 {
        put(
            root.path(),
            &format!("src/gen_{index}.rs"),
            &format!("fn gen_{index}() {{}}\n"),
        )?;
    }
    put(root.path(), "build/out.bin", "generated junk\n")?;
    put(
        root.path(),
        "assets/logo.bin",
        "\u{0}\u{1}\u{2}binary blob\n",
    )?;
    put(
        root.path(),
        "assets/model.bin",
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc\n",
    )?;
    put(
        root.path(),
        "config/creds.env",
        "TOKEN=PLANTED_SECRET_VALUE\n",
    )?;
    Ok(root)
}

/// **A1** — the export excludes ignored, secret and binary-bloat files
/// and two exports are byte-identical (reproducible), with the manifest
/// carrying the provenance hash.
#[test]
fn export_excludes_and_is_byte_reproducible() {
    let root = fixture_repo().expect("fixture");
    let request = SnapshotRequest::new(root.path(), "demo");
    let first = exporter().export(&request).expect("first export");
    let second = exporter().export(&request).expect("second export");
    assert_eq!(
        first.zip_bytes, second.zip_bytes,
        "A1: the deterministic export is byte-reproducible"
    );
    assert_eq!(first.manifest.sha256, second.manifest.sha256);
    assert_eq!(first.manifest.sha256.len(), 64);

    let names = first.entry_names().expect("entry names");
    assert!(
        names.contains(&"manifest.json".to_string()),
        "T2: manifest.json rides the zip"
    );
    assert!(
        names.contains(&"README.md".to_string()),
        "T2: the agent README rides the zip"
    );
    assert!(names.contains(&"files/src/main.rs".to_string()));
    assert!(
        !names.iter().any(|name| name.starts_with("files/build/")),
        "A1: ignored files are absent"
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("files/assets/logo.bin")),
        "A1: binary bloat absent"
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("files/assets/model.bin")),
        "A1: LFS pointer absent"
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("files/config/creds.env")),
        "A1: the secret-bearing file is absent"
    );
    let scrubbed = first
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "config/creds.env")
        .expect("the secret file is explained");
    assert!(matches!(
        scrubbed.reason,
        ExclusionReason::SecretScrubbed { .. }
    ));
    let binary = first
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "assets/logo.bin")
        .expect("the binary is explained");
    assert!(matches!(binary.reason, ExclusionReason::Binary));
    let lfs = first
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "assets/model.bin")
        .expect("the LFS pointer is explained");
    assert!(matches!(lfs.reason, ExclusionReason::LfsPointer));
    let ignored = first
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "build/")
        .expect("the ignored subtree is explained");
    assert!(matches!(ignored.reason, ExclusionReason::Ignored { .. }));
}

/// **T1** — the three modes: full tree, selected paths and the M83
/// "changed since commit" resolution the caller computes.
#[test]
fn modes_full_selected_paths() {
    let root = fixture_repo().expect("fixture");
    let full = exporter()
        .export(&SnapshotRequest::new(root.path(), "demo"))
        .expect("full export");
    assert_eq!(full.manifest.mode, "full");
    assert!(
        full.entry_names()
            .expect("entry names")
            .contains(&"files/src/gen_0.rs".to_string())
    );

    let mut selected = SnapshotRequest::new(root.path(), "demo");
    selected.mode = SnapshotMode::Selected {
        paths: vec!["src/main.rs".to_string(), "docs/readme.md".to_string()],
        base_commit: None,
    };
    let export = exporter().export(&selected).expect("selected export");
    assert_eq!(export.manifest.mode, "selected");
    let names = export.entry_names().expect("entry names");
    assert!(names.contains(&"files/src/main.rs".to_string()));
    assert!(names.contains(&"files/docs/readme.md".to_string()));
    assert!(
        !names.contains(&"files/src/lib.rs".to_string()),
        "unselected paths absent"
    );
    assert!(
        export
            .manifest
            .files
            .iter()
            .all(|file| file.sha256.len() == 64),
        "every manifest row carries its content hash"
    );
}

/// **T2** — an incremental export relative to a previous snapshot only
/// carries the changed files, and the manifest names the base.
#[test]
fn incremental_export_carries_only_changes() {
    let root = fixture_repo().expect("fixture");
    let full = exporter()
        .export(&SnapshotRequest::new(root.path(), "demo"))
        .expect("full export");
    // A ten-file change.
    for index in 0..10 {
        let path = root.path().join(format!("src/gen_{index}.rs"));
        let mut file = std::fs::File::create(path).expect("change");
        writeln!(file, "fn gen_{index}() {{ /* changed */ }}").expect("write");
    }
    let mut incremental = SnapshotRequest::new(root.path(), "demo");
    incremental.incremental_from = Some(full.manifest.clone());
    let export = exporter().export(&incremental).expect("incremental export");
    assert_eq!(
        export.manifest.mode, "incremental",
        "the manifest names the incremental mode"
    );
    assert_eq!(
        export.manifest.incremental_base.as_deref(),
        Some(full.manifest.sha256.as_str()),
        "the manifest names the base snapshot"
    );
    assert!(
        export
            .manifest
            .files
            .iter()
            .all(|file| file.sha256.len() == 64),
        "changed rows carry fresh hashes"
    );
    // The payload entries are exactly the changed files (plus the fixed
    // README and manifest rows).
    let payload = export
        .entry_names()
        .expect("entry names")
        .into_iter()
        .filter(|name| name.starts_with("files/"))
        .count();
    assert_eq!(payload, 10, "only the changed files ride the archive");
    let changed: Vec<&String> = export
        .manifest
        .files
        .iter()
        .map(|file| &file.path)
        .collect();
    assert_eq!(
        changed.len(),
        10,
        "only the changed files export: {changed:?}"
    );
}

/// **A2** — an incremental export for a 10-file change is < 1 % of the
/// full export size (the plan's number, measured on a big fixture: the
/// bulk is deterministic, non-compressible payload so the ratio is
/// meaningful).
#[test]
fn incremental_ten_file_change_under_one_percent() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), ".gitignore", "build/\n").expect("fixture");
    // 100 × 32 KiB deterministic pseudo-random (NUL-free) blobs: the
    // bulk of the full export.
    let mut state = 0x9E37_79B9_u32;
    std::fs::create_dir_all(root.path().join("data")).expect("data dir");
    for index in 0..100 {
        let mut blob = Vec::with_capacity(32 * 1024);
        for _ in 0..32 * 1024 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            blob.push(u8::try_from(1 + ((state >> 24) % 255)).expect("in 1..=255"));
        }
        std::fs::write(root.path().join(format!("data/big_{index:03}.bin")), &blob).expect("blob");
    }
    for index in 0..10 {
        put(
            root.path(),
            &format!("src/gen_{index}.rs"),
            &format!("fn gen_{index}() {{}}\n"),
        )
        .expect("fixture");
    }
    let full = exporter()
        .export(&SnapshotRequest::new(root.path(), "big"))
        .expect("full export");
    for index in 0..10 {
        let path = root.path().join(format!("src/gen_{index}.rs"));
        let mut file = std::fs::File::create(path).expect("change");
        writeln!(file, "fn gen_{index}() {{ /* changed */ }}").expect("write");
    }
    let mut incremental = SnapshotRequest::new(root.path(), "big");
    incremental.incremental_from = Some(full.manifest.clone());
    let export = exporter().export(&incremental).expect("incremental export");
    // A2: the incremental delta stays under 1 % of the full export
    // (integer form — `100 × incremental < full` — to keep the pedantic
    // `cast_precision_loss` lint out of the assertion).
    assert!(
        export.zip_bytes.len() * 100 < full.zip_bytes.len(),
        "A2: incremental ({} bytes) must stay under 1% of full ({} bytes)",
        export.zip_bytes.len(),
        full.zip_bytes.len()
    );
}

/// **T3** — the manifest records the upload capability the caller
/// consulted from the forge matrix, and the README states it.
#[test]
fn upload_capability_recorded() {
    let root = fixture_repo().expect("fixture");
    let mut ready = SnapshotRequest::new(root.path(), "demo");
    ready.upload_ready = true;
    let export = exporter().export(&ready).expect("export");
    assert!(export.manifest.upload_ready);
    let readme = export.read_entry("README.md").expect("README entry");
    let readme = String::from_utf8_lossy(&readme).into_owned();
    assert!(
        readme.contains("upload: ready"),
        "README states the capability"
    );

    let plain = exporter()
        .export(&SnapshotRequest::new(root.path(), "demo"))
        .expect("export");
    assert!(!plain.manifest.upload_ready);
    let readme =
        String::from_utf8_lossy(&plain.read_entry("README.md").expect("README")).into_owned();
    assert!(readme.contains("upload: not declared"));
}

/// **T1** — size limits: an oversized file is excluded with a reason,
/// and the manifest stays bounded.
#[test]
fn oversized_file_excluded() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "src/tiny.rs", "fn tiny() {}\n").expect("fixture");
    put(root.path(), "data/huge.bin", "x".repeat(64).as_str()).expect("fixture");
    let limits = SnapshotLimits {
        max_file_bytes: 32,
        ..SnapshotLimits::test_limits()
    };
    let request = SnapshotRequest::new(root.path(), "limits");
    let exporter = ZipSnapshotExporter::new(limits);
    let export = exporter.export(&request).expect("export");
    let names = export.entry_names().expect("entry names");
    assert!(names.contains(&"files/src/tiny.rs".to_string()));
    assert!(!names.contains(&"files/data/huge.bin".to_string()));
    let excluded = export
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "data/huge.bin")
        .expect("the oversized file is explained");
    assert!(matches!(excluded.reason, ExclusionReason::TooLarge { .. }));
}

/// **T2** — the manifest round-trips through JSON (the CLI reads the
/// previous snapshot's manifest out of its zip).
#[test]
fn manifest_json_round_trip() {
    let root = fixture_repo().expect("fixture");
    let export = exporter()
        .export(&SnapshotRequest::new(root.path(), "demo"))
        .expect("export");
    let json = export.manifest.to_json().expect("serialize");
    let parsed = SnapshotManifest::from_json(&json).expect("parse");
    assert_eq!(parsed, export.manifest);
    // The CLI path: read manifest.json back out of the previous zip.
    let read = SnapshotManifest::from_zip_bytes(&export.zip_bytes).expect("zip manifest");
    assert_eq!(read.sha256, export.manifest.sha256);
}

/// Paths are sanitized: nothing outside the repo root ever rides the
/// archive (INV-11).
#[test]
fn selected_paths_are_sanitized() {
    let root = fixture_repo().expect("fixture");
    let mut request = SnapshotRequest::new(root.path(), "demo");
    request.mode = SnapshotMode::Selected {
        paths: vec![
            "../outside.rs".to_string(),
            "/absolute.rs".to_string(),
            "src/main.rs".to_string(),
        ],
        base_commit: None,
    };
    let export = exporter().export(&request).expect("export");
    let names = export.entry_names().expect("entry names");
    assert!(
        names.contains(&"files/src/main.rs".to_string()),
        "the clean selection exports"
    );
    assert!(
        export
            .manifest
            .excluded
            .iter()
            .any(|exclusion| exclusion.path == "../outside.rs"),
        "traversal selection reported"
    );
    assert!(
        !names.iter().any(|name| name.contains("..")
            || name.starts_with('/')
            || name.starts_with("files/..")),
        "no unsafe entry name rides the archive"
    );
}
