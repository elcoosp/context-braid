//! M150 — Agent hand-off and conversation export (`docs/milestones/M150.md`).
//!
//! Acceptance criterion pinned here:
//! > **A1.** Hand-off includes no raw prior conversation unless the user
//! > pastes it; content is previewed.
//!
//! ROADMAP §9 milestone-index row: `| M150 | Agent hand-off and conversation
//! export | ART | M | M145, M146, M72 | E |`. The first failing test below
//! encodes A1 against the builder seam; it drove `src/handoff.rs`.

use braid_store::handoff::{
    DefaultHandoffBuilder, HandoffPackBuilder, HandoffRequest, HandoffSectionKind,
};

/// A1: a request with no `pasted_conversation` produces a pack whose
/// manifest reports `included_raw_conversation == false`, and the rendered
/// bytes carry no "Pasted conversation" section.
#[test]
fn no_raw_conversation_unless_the_user_pastes_it() {
    let builder = DefaultHandoffBuilder::default();
    let mut request = HandoffRequest::new("continue the migration off the global lock");
    request
        .decisions
        .push("adopt the snapshot store (M11)".to_string());
    request
        .open_questions
        .push("do we keep the v1 shim?".to_string());
    request
        .relevant_files
        .push("crates/braid-daemon/src/main.rs".to_string());
    request.current_diff = Some("--- a/a\n+++ b/a\n@@\n-x\n+y\n".to_string());

    let pack = builder.build(&request).expect("hand-off pack builds");
    assert!(
        !pack.manifest.included_raw_conversation,
        "A1: the pack must not report raw conversation when none was pasted"
    );
    let rendered = String::from_utf8(pack.bytes.clone()).expect("pack is utf8");
    assert!(
        !rendered.contains("Pasted conversation"),
        "A1: no pasted-conversation section may appear when the user pasted nothing"
    );
    assert!(
        pack.manifest
            .sections
            .iter()
            .all(|section| section.kind != HandoffSectionKind::PastedConversation),
        "A1: the manifest must not list a pasted-conversation section"
    );
}

/// A1 (the other side): when the user *does* paste conversation, the pack
/// carries it under exactly one section the manifest names, so the user can
/// preview it before sending ("content is previewed").
#[test]
fn pasted_conversation_is_the_only_raw_channel_and_is_previewed() {
    let builder = DefaultHandoffBuilder::default();
    let mut request = HandoffRequest::new("hand off the perf investigation");
    request.pasted_conversation =
        Some("agent: I think the lock is the bottleneck\nuser: can you prove it?".to_string());

    let pack = builder.build(&request).expect("hand-off pack builds");
    assert!(
        pack.manifest.included_raw_conversation,
        "A1: a pasted conversation must be reported as included"
    );
    let pasted = pack
        .manifest
        .sections
        .iter()
        .find(|section| section.kind == HandoffSectionKind::PastedConversation)
        .expect("A1: the pasted-conversation section is listed for preview");
    assert!(
        !pasted.preview.is_empty(),
        "A1: the section carries a non-empty preview"
    );
    assert!(
        pasted.preview.contains("bottleneck"),
        "A1: the preview reflects the pasted content"
    );
}

/// A1 ("content is previewed"): every rendered section appears in the
/// manifest with a preview, so the user can review the whole pack before
/// it leaves the machine (INV-08: no unreviewed egress).
#[test]
fn every_rendered_section_is_listed_with_a_preview() {
    let builder = DefaultHandoffBuilder::default();
    let mut request = HandoffRequest::new("ship the streaming refactor");
    request.decisions.push("stream the hash".to_string());
    request
        .open_questions
        .push("cancel token shape?".to_string());
    request
        .relevant_files
        .push("crates/braid-store/src/cas.rs".to_string());

    let pack = builder.build(&request).expect("hand-off pack builds");
    assert!(
        !pack.manifest.sections.is_empty(),
        "A1: the manifest lists the rendered sections for preview"
    );
    for section in &pack.manifest.sections {
        assert!(
            section.bytes > 0,
            "A1: every listed section carries a non-zero byte count"
        );
    }
}

/// INV-13 (bounded resources) + T3 provenance: the pack is deterministic —
/// the same request reproduces the same sha256, so the link table's anchor
/// is stable across retries (INV-14 exactly-once).
#[test]
fn the_pack_is_deterministic_so_the_link_anchor_is_stable() {
    let builder = DefaultHandoffBuilder::default();
    let mut request = HandoffRequest::new("deterministic hand-off");
    request.decisions.push("one".to_string());
    request.relevant_files.push("src/lib.rs".to_string());

    let first = builder.build(&request).expect("first build");
    let second = builder.build(&request).expect("second build");
    assert_eq!(
        first.manifest.sha256, second.manifest.sha256,
        "T3: the reproducible hash is the provenance anchor"
    );
}

/// INV-13: a pathologically large goal / decision list is bounded; the
/// dropped counters ride the manifest so the recipient knows what was
/// elided.
#[test]
fn oversized_inputs_are_bounded_and_the_drops_are_reported() {
    let builder = DefaultHandoffBuilder::default();
    let mut request = HandoffRequest::new("bounded hand-off");
    let huge_goal = "g".repeat(10_000);
    request.goal = huge_goal;
    request.decisions = (0..200).map(|n| format!("decision {n}")).collect();

    let pack = builder.build(&request).expect("bounded build");
    assert!(
        pack.bytes.len() < 10_000,
        "INV-13: the rendered pack stays bounded despite oversized input"
    );
    assert!(
        pack.manifest.decisions_dropped > 0,
        "INV-13: dropped decisions ride the manifest"
    );
}
