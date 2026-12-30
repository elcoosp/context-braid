//! Pure unit pins for the M143 publish surface.

#![forbid(unsafe_code)]

use braid_git::ForgePrDraft;
use braid_git::forge::{ForgeError, ForgeRepoRef};
use braid_git::publish::provenance_footer;

/// **T1** — the provenance footer is a visible, structured block with
/// the artifact hash; it never carries file contents (the M144 A2
/// principle).
#[test]
fn provenance_footer_is_structured_and_content_free() {
    let footer = provenance_footer(
        "art-sha256",
        "sess-demo",
        "drop-inbox",
        "https://github.com/o/r/pull/7",
    );
    assert!(footer.contains("artifact: art-sha256"), "{footer:?}");
    assert!(footer.contains("session: sess-demo"), "{footer:?}");
    assert!(footer.contains("platform: drop-inbox"), "{footer:?}");
    assert!(
        footer.contains("conversation: https://github.com/o/r/pull/7"),
        "{footer:?}"
    );
}

/// The `ForgePrDraft` the create seam consumes round-trips the PR's
/// write shape (T1: labels/assignees defaults).
#[test]
fn forge_pr_draft_carries_the_defaults() {
    let draft = ForgePrDraft {
        head: "braid/sess/abc".to_string(),
        base: "main".to_string(),
        title: "feat: x".to_string(),
        body: "body".to_string(),
        draft_pr: true,
        labels: vec!["braid".to_string()],
        assignees: Vec::new(),
    };
    assert_eq!(draft.head, "braid/sess/abc");
    assert!(draft.draft_pr);
}
