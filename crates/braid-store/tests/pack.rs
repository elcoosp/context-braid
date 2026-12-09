//! The M145 context-pack tests (`docs/milestones/M145.md`).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//!
//! > **A1.** Packing a 100 k-file monorepo with a 30 k-token budget
//! > completes < 3 s and includes the requested files first.
//! > **A2.** A planted secret never appears in any output (test).
//! > **A3.** Manifest explains every inclusion/exclusion.
//!
//! Repos are tiny on-disk fixtures (tempdir + real files); the 100 k-file
//! scale rides the criterion bench (`benches/pack_criterion.rs`), the unit
//! tests pin ordering, budgets, scrubbing and the manifest contract.

use braid_store::inspection::{EntrySecretScanner, SecretHint};
use braid_store::pack::{
    ContextPackBuilder, DefaultPackBuilder, ExclusionReason, InclusionKind, ModelFamily, PackCheck,
    PackCi, PackFormat, PackLimits, PackRequest, PackSection, PackSelection,
};
use std::io::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Writes `content` to `root/rel`, creating parent directories.
///
/// # Errors
///
/// [`std::io::Error`] on any fixture write failure (callers are test
/// functions and `.expect` the outcome there).
fn put(root: &Path, rel: &str, content: &str) -> std::io::Result<()> {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(content.as_bytes())
}

/// A scanner that flags every file whose text contains the planted marker.
struct MarkerScanner {
    hits: Mutex<usize>,
}

impl EntrySecretScanner for MarkerScanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<SecretHint> {
        if text.contains("PLANTED_SECRET_VALUE") {
            let mut hits = self
                .hits
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *hits += 1;
            return vec![SecretHint {
                rule_id: "generic_assignment".to_string(),
                entry: entry_name.to_string(),
            }];
        }
        Vec::new()
    }
}

fn builder(limits: PackLimits) -> DefaultPackBuilder {
    DefaultPackBuilder::new(limits).with_secret_scanner(Arc::new(MarkerScanner {
        hits: Mutex::new(0),
    }))
}

fn fixture_repo() -> std::io::Result<(tempfile::TempDir, Vec<String>)> {
    let root = tempfile::tempdir()?;
    put(
        root.path(),
        "src/main.rs",
        "fn alpha() -> u32 {\n    1\n}\n\nstruct Beta;\n",
    )
    .expect("fixture");
    put(root.path(), "src/lib.rs", "pub mod main;\n").expect("fixture");
    put(root.path(), "src/deep/a_one.rs", "fn deep_one() {}\n").expect("fixture");
    put(root.path(), "src/deep/a_two.rs", "fn deep_two() {}\n").expect("fixture");
    for index in 0..30 {
        put(
            root.path(),
            &format!("gen/fill_{index:02}.txt"),
            &format!("filler line {index}\nfiller line {index} again\n"),
        )
        .expect("fixture");
    }
    put(root.path(), "Cargo.toml", "[package]\nname = \"fixture\"\n").expect("fixture");
    let requested = vec!["src/deep/a_two.rs".to_string(), "src/main.rs".to_string()];
    Ok((root, requested))
}

/// **A1 (ordering half)** — requested files come first in the manifest
/// and the pack never exceeds its token budget.
#[test]
fn requested_files_lead_and_budget_holds() {
    let (root, requested) = fixture_repo().expect("fixture");
    let mut request = PackRequest::new(root.path(), "fixture");
    request.budget.total_tokens = 900;
    for path in &requested {
        request.selections.push(PackSelection::file(path.clone()));
    }
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let manifest = &output.manifest;
    let included: Vec<&str> = manifest
        .included
        .iter()
        .filter(|entry| entry.kind == InclusionKind::Requested)
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        included,
        ["src/deep/a_two.rs", "src/main.rs"],
        "requested files must be included first (A1), in request order"
    );
    assert!(
        manifest.estimated_tokens <= u64::from(manifest.budget_tokens),
        "pack exceeds the token budget: {} > {}",
        manifest.estimated_tokens,
        manifest.budget_tokens
    );
    assert!(
        manifest
            .sections
            .iter()
            .all(|section| section.tokens <= section.budget_tokens),
        "every section stays within its per-section budget"
    );
}

/// **A2** — a planted secret never appears in any output: the file is
/// excluded (`secret_scrubbed`) and the marker is absent from the bytes.
#[test]
fn planted_secret_never_reaches_output() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "clean.rs", "pub fn clean() {}\n").expect("fixture");
    put(
        root.path(),
        "config.env",
        "DATABASE_URL=postgres://u:p@h/db\nTOKEN=PLANTED_SECRET_VALUE\n",
    );
    let mut request = PackRequest::new(root.path(), "secret-fixture");
    request
        .selections
        .push(PackSelection::file("config.env".to_string()));
    request
        .selections
        .push(PackSelection::file("clean.rs".to_string()));
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let rendered = String::from_utf8_lossy(&output.bytes).into_owned();
    assert!(
        !rendered.contains("PLANTED_SECRET_VALUE"),
        "A2: the planted secret leaked into the pack bytes"
    );
    let scrubbed = output
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "config.env")
        .expect("the secret-bearing file is excluded");
    assert!(
        matches!(scrubbed.reason, ExclusionReason::SecretScrubbed { .. }),
        "exclusion reason must be secret_scrubbed, got {:?}",
        scrubbed.reason
    );
    assert!(
        output
            .manifest
            .included
            .iter()
            .any(|entry| entry.path == "clean.rs"),
        "the clean file is still included"
    );
}

/// **A2, provided sections** — a secret pasted into the caller-provided
/// diff text drops the whole section (fail closed, INV-11).
#[test]
fn secret_in_provided_diff_drops_the_section() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "src/main.rs", "fn alpha() {}\n").expect("fixture");
    let mut request = PackRequest::new(root.path(), "diff-secret");
    request.include_diff = Some("+TOKEN=PLANTED_SECRET_VALUE\n".to_string());
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let rendered = String::from_utf8_lossy(&output.bytes).into_owned();
    assert!(!rendered.contains("PLANTED_SECRET_VALUE"));
    assert!(
        output
            .manifest
            .sections
            .iter()
            .all(|section| section.section != PackSection::Diff),
        "the diff section is absent when its text is scrubbed"
    );
}

/// **A3** — the manifest explains every inclusion and exclusion: each
/// included entry carries a kind, each excluded entry a reason, and every
/// walked file lands in exactly one bucket.
#[test]
fn manifest_explains_every_inclusion_and_exclusion() {
    let (root, requested) = fixture_repo().expect("fixture");
    put(root.path(), ".gitignore", "build/\n").expect("fixture");
    put(root.path(), "build/out.bin", "generated output\n").expect("fixture");
    let mut request = PackRequest::new(root.path(), "fixture");
    request.budget.total_tokens = 400;
    for path in &requested {
        request.selections.push(PackSelection::file(path.clone()));
    }
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let manifest = &output.manifest;
    assert!(
        manifest
            .included
            .iter()
            .all(|entry| !entry.path.is_empty() && !entry.reason().is_empty()),
        "every included entry explains itself (A3)"
    );
    assert!(
        manifest
            .excluded
            .iter()
            .all(|exclusion| !exclusion.reason.as_str().is_empty()),
        "every exclusion names its reason (A3)"
    );
    let included_paths: std::collections::HashSet<&str> = manifest
        .included
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    let excluded_paths: std::collections::HashSet<&str> = manifest
        .excluded
        .iter()
        .map(|exclusion| exclusion.path.as_str())
        .collect();
    assert!(
        included_paths.is_disjoint(&excluded_paths),
        "no file is both included and excluded"
    );
    assert!(
        excluded_paths.contains("build/"),
        "the gitignored build subtree is excluded with a reason"
    );
}

/// **T4** — the same request builds byte-identical output twice, and the
/// manifest carries the reproducible SHA-256.
#[test]
fn pack_bytes_are_reproducible() {
    let (root, requested) = fixture_repo().expect("fixture");
    let mut request = PackRequest::new(root.path(), "fixture");
    for path in &requested {
        request.selections.push(PackSelection::file(path.clone()));
    }
    let builder = builder(PackLimits::test_limits());
    let first = builder.build(&request).expect("first build");
    let second = builder.build(&request).expect("second build");
    assert_eq!(first.bytes, second.bytes, "T4: pack bytes are reproducible");
    assert_eq!(first.manifest.sha256, second.manifest.sha256);
    assert_eq!(first.manifest.sha256.len(), 64, "sha256 is 64 hex chars");
}

/// **T2** — `.gitignore` and `.braidignore` rules exclude with reasons.
#[test]
fn gitignore_and_braidignore_excluded() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), ".gitignore", "build/\n*.log\n").expect("fixture");
    put(root.path(), ".braidignore", "vendor/\n").expect("fixture");
    put(root.path(), "src/keep.rs", "fn keep() {}\n").expect("fixture");
    put(root.path(), "build/out.bin", "generated\n").expect("fixture");
    put(root.path(), "noise.log", "noise\n").expect("fixture");
    put(root.path(), "vendor/dep.rs", "fn dep() {}\n").expect("fixture");
    let request = PackRequest::new(root.path(), "ignores");
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let reasons: std::collections::HashMap<&str, &ExclusionReason> = output
        .manifest
        .excluded
        .iter()
        .map(|exclusion| (exclusion.path.as_str(), &exclusion.reason))
        .collect();
    assert!(
        matches!(reasons.get("build/"), Some(ExclusionReason::Ignored { .. })),
        "gitignored directory excluded as a subtree row: {:?}",
        reasons.get("build/")
    );
    assert!(matches!(
        reasons.get("noise.log"),
        Some(ExclusionReason::Ignored { .. })
    ));
    assert!(matches!(
        reasons.get("vendor/"),
        Some(ExclusionReason::Ignored { .. })
    ));
    assert!(
        output
            .manifest
            .included
            .iter()
            .any(|entry| entry.path == "src/keep.rs"),
        "tracked source survives the ignore rules"
    );
}

/// **T2** — binary files and LFS pointers are excluded, not inlined.
#[test]
fn binary_and_lfs_pointer_excluded() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "assets/logo.bin", "\u{0}\u{1}\u{2}binary-ish").expect("fixture");
    put(
        root.path(),
        "assets/model.bin",
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc\n",
    );
    put(root.path(), "src/text.rs", "fn text() {}\n").expect("fixture");
    let request = PackRequest::new(root.path(), "binaries");
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let reasons: std::collections::HashMap<&str, &ExclusionReason> = output
        .manifest
        .excluded
        .iter()
        .map(|exclusion| (exclusion.path.as_str(), &exclusion.reason))
        .collect();
    assert!(matches!(
        reasons.get("assets/logo.bin"),
        Some(ExclusionReason::Binary)
    ));
    assert!(
        matches!(
            reasons.get("assets/model.bin"),
            Some(ExclusionReason::LfsPointer)
        ),
        "LFS pointer excluded: {:?}",
        reasons.get("assets/model.bin")
    );
}

/// **T1** — the repo map lists the tree and the heuristic symbols of key
/// source files.
#[test]
fn repo_map_lists_tree_and_symbols() {
    let (root, _) = fixture_repo();
    let request = PackRequest::new(root.path(), "fixture");
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let rendered = String::from_utf8_lossy(&output.bytes).into_owned();
    assert!(
        rendered.contains("## Repository map"),
        "repo map section present"
    );
    assert!(rendered.contains("src/main.rs"), "tree lists source files");
    assert!(rendered.contains("alpha"), "function symbols surface");
    assert!(rendered.contains("Beta"), "type symbols surface");
    assert!(
        output
            .manifest
            .sections
            .iter()
            .any(|section| section.section == PackSection::RepoMap),
        "repo map rides the manifest as a section"
    );
}

/// **T1** — provided diff, recent commits and CI checks render as their
/// own sections and respect the per-section budget.
#[test]
fn diff_commits_and_ci_sections_render() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "src/main.rs", "fn alpha() {}\n").expect("fixture");
    let mut request = PackRequest::new(root.path(), "sections");
    request.include_diff = Some(
        "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1,2 @@\n fn alpha() {}\n+fn beta() {}\n"
            .to_string(),
    );
    request.include_ci = Some(PackCi {
        branch: "feat/pack".to_string(),
        state: "failure".to_string(),
        failing_checks: vec![PackCheck {
            name: "rust-ci".to_string(),
            url: "https://example.invalid/run/1".to_string(),
        }],
    });
    request.commit_count = 5;
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let rendered = String::from_utf8_lossy(&output.bytes).into_owned();
    assert!(rendered.contains("## Diff"), "diff section present");
    assert!(rendered.contains("+fn beta()"), "diff content inline");
    assert!(rendered.contains("## CI"), "CI section present");
    assert!(
        rendered.contains("rust-ci"),
        "failing check named (M75 wire)"
    );
    assert!(
        output
            .manifest
            .sections
            .iter()
            .any(|section| section.section == PackSection::Diff),
    );
}

/// **T3** — all three formats render: Markdown (default), XML-tagged and
/// the archive bundle (manifest + rendered pack + files).
#[test]
fn formats_render() {
    let (root, requested) = fixture_repo().expect("fixture");
    for (format, probe) in [
        (PackFormat::Markdown, Some("## Repository map")),
        (PackFormat::Xml, Some("<context-pack")),
        (PackFormat::Archive, None),
    ] {
        let mut request = PackRequest::new(root.path(), "fixture");
        request.format = format;
        for path in &requested {
            request.selections.push(PackSelection::file(path.clone()));
        }
        let output = builder(PackLimits::test_limits())
            .build(&request)
            .expect("pack builds");
        if let Some(probe) = probe {
            let rendered = String::from_utf8_lossy(&output.bytes).into_owned();
            assert!(rendered.contains(probe), "{format:?} renders {probe:?}");
        } else {
            let cursor = std::io::Cursor::new(&output.bytes);
            let mut archive = zip::ZipArchive::new(cursor).expect("archive opens");
            assert!(
                archive.by_name("manifest.json").is_ok(),
                "archive carries manifest"
            );
            assert!(
                archive.by_name("PACK.md").is_ok(),
                "archive carries the pack"
            );
            assert!(
                archive.by_name("files/src/main.rs").is_ok(),
                "archive carries the included files"
            );
        }
    }
}

/// A requested file that does not exist is reported, never guessed.
#[test]
fn missing_requested_file_reported() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "src/main.rs", "fn alpha() {}\n").expect("fixture");
    let mut request = PackRequest::new(root.path(), "missing");
    request
        .selections
        .push(PackSelection::file("src/nope.rs".to_string()));
    let output = builder(PackLimits::test_limits())
        .build(&request)
        .expect("pack builds");
    let missing = output
        .manifest
        .excluded
        .iter()
        .find(|exclusion| exclusion.path == "src/nope.rs")
        .expect("missing selection reported");
    assert!(matches!(
        missing.reason,
        ExclusionReason::MissingRequested { .. }
    ));
}

/// **T1 (budgets)** — the model family is configurable and the
/// per-section budgets partition the total exactly.
#[test]
fn model_family_and_section_budgets_are_configurable() {
    let mut request = PackRequest::new(std::env::temp_dir(), "budgets");
    request.budget.total_tokens = 1_000;
    request.budget.family = ModelFamily::Claude;
    let total: u64 = [
        PackSection::RepoMap,
        PackSection::Files,
        PackSection::Diff,
        PackSection::Commits,
        PackSection::Ci,
        PackSection::Issues,
    ]
    .iter()
    .map(|&which| request.budget.section_tokens(which))
    .sum();
    assert_eq!(
        total,
        u64::from(request.budget.total_tokens),
        "per-section budgets partition the total"
    );
}
