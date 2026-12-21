//! The `pack.build` wire method (M95 T2, `docs/milestones/M95.md`: the
//! detail view's "copy context pack" action): the M145 builder over the
//! protocol — the handler answers the rendered pack plus the manifest
//! accounting without any app-side filesystem knowledge beyond the repo
//! path. Fixture repos follow the workspace convention (real `git` CLI).

use braid_daemon::pack_wire::handle_pack_build;
use braid_proto::v2::PackBuildParams;

/// Creates a committed repository under `dir` (the M140 fixture pattern).
fn init_repo(dir: &std::path::Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("seed.txt"), "seed line for the pack\n")?;
    let git = |args: &[&str]| -> anyhow::Result<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    git(&["init", "-b", "main"])?;
    git(&["config", "user.email", "ci@contextbraid.dev"])?;
    git(&["config", "user.name", "CI"])?;
    git(&["add", "."])?;
    git(&["commit", "-m", "feat: seed"])?;
    Ok(())
}

/// M145 T3 over the M95 seam: the pack renders Markdown, carries the T4
/// provenance hash and the manifest accounting, and the explicit budget
/// knob reaches the builder.
#[tokio::test]
async fn pack_build_renders_the_pack_with_manifest_accounting() -> anyhow::Result<()> {
    let repo = tempfile::tempdir()?;
    init_repo(repo.path())?;
    let result = handle_pack_build(&PackBuildParams {
        repo_path: repo.path().display().to_string(),
        max_tokens: None,
    })
    .await
    .map_err(|err| anyhow::anyhow!("{err:?}"))?;
    assert!(
        result.content.contains("seed.txt"),
        "the repo map/file selection surfaces the repo's file"
    );
    assert_eq!(result.sha256.len(), 64, "the T4 SHA-256 provenance hash");
    assert_eq!(result.file_count, 1, "the single-file fixture packs whole");
    assert_eq!(result.excluded_count, 0, "nothing was excluded");

    // The explicit budget rides the request (the M145 A1 budget knob):
    // the tiny ceiling shrinks or skips the file section — the accounting
    // never under-reports what the pack carries.
    let tiny = handle_pack_build(&PackBuildParams {
        repo_path: repo.path().display().to_string(),
        max_tokens: Some(64),
    })
    .await
    .map_err(|err| anyhow::anyhow!("{err:?}"))?;
    assert_eq!(tiny.sha256.len(), 64, "the hash rides every render");
    assert!(
        tiny.file_count <= 1 && (tiny.file_count == 1 || tiny.excluded_count > 0),
        "a tiny budget either packs the file under the ceiling or skips it honestly"
    );
    Ok(())
}

/// An unknown repository path is an honest error, never an empty pack.
#[tokio::test]
async fn pack_build_unknown_repo_is_an_error() {
    let result = handle_pack_build(&PackBuildParams {
        repo_path: "/nonexistent/braid-m95-probe".to_string(),
        max_tokens: None,
    })
    .await;
    assert!(result.is_err(), "a missing repo cannot render a pack");
}
