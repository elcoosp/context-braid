//! The `pack.build` wire method (M95 T2, `docs/milestones/M95.md`: the
//! detail view's "copy context pack" action): the M145 pack builder over
//! the protocol — the app renders and copies the pack without shelling
//! out to the `braid pack` verb (ADR 0020: the app is a pure protocol
//! client). INV-01: the bounded walk runs inside `spawn_blocking`; the
//! params validate before any filesystem touch (REQ-022).

use anyhow::{Context as _, Result};

/// `pack.build` (M95 T2, `docs/milestones/M95.md`: the detail view's
/// "copy context pack" action): the M145 builder over the protocol — the
/// bounded walk runs off the actor (INV-01), the request validates before
/// any filesystem touch (REQ-022).
///
/// # Errors
///
/// [`anyhow::Error`] when the repository cannot be discovered or the
/// builder cannot render (per-file problems ride the manifest).
pub async fn handle_pack_build(
    p: &braid_proto::v2::PackBuildParams,
) -> Result<braid_proto::v2::PackBuildResult> {
    let repo_root = std::path::PathBuf::from(p.repo_path.trim());
    // REQ-022: the request validates before any walk — a vanished
    // repository is an honest error, never an empty pack (INV-15).
    anyhow::ensure!(
        repo_root.is_dir(),
        "the repository root does not exist: {}",
        repo_root.display()
    );
    let budget = p.max_tokens;
    let built = tokio::task::spawn_blocking(move || {
        // The display name rides the root's file name, captured before the
        // root moves into the request.
        let repo_name = match repo_root.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => "repo".to_string(),
        };
        let mut request = braid_store::pack::PackRequest::new(repo_root, repo_name);
        if let Some(max_tokens) = budget {
            request.budget.total_tokens = max_tokens;
        }
        let builder =
            braid_store::pack::DefaultPackBuilder::new(braid_store::pack::PackLimits::default());
        braid_store::pack::ContextPackBuilder::build(&builder, &request)
    })
    .await
    .context("pack.build task failed")??;
    let manifest = &built.manifest;
    Ok(braid_proto::v2::PackBuildResult {
        content: String::from_utf8_lossy(&built.bytes).into_owned(),
        sha256: built.sha256().to_owned(),
        file_count: u32::try_from(manifest.included.len()).unwrap_or(u32::MAX),
        excluded_count: u32::try_from(
            manifest
                .excluded
                .len()
                .saturating_add(usize::try_from(manifest.budget_skipped).unwrap_or(0)),
        )
        .unwrap_or(u32::MAX),
    })
}
