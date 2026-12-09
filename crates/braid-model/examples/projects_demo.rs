//! The M71 project-groups walkthrough (`docs/milestones/M71.md`): build a
//! directory, auto-suggest groups from a synthetic catalogue, resolve a
//! project binding with its alternates and mute a project (the cascade
//! data lives here; the daemon applies it). Run with:
//! `cargo run -p braid-model --example projects_demo`.
//!
//! Fallible steps propagate through `?` (the workspace denies `expect`
//! outside test code).

use braid_model::projects::{ProjectDirectory, ProjectGroup, RepoDescriptor, suggest_groups};

fn main() -> anyhow::Result<()> {
    // T1: the data model — validate, upsert, replace.
    let mut directory = ProjectDirectory::new();
    let frontend = ProjectGroup::new(
        "frontend",
        vec!["web".to_string(), "docs".to_string()],
        "#0af",
        "layers",
        vec!["fe".to_string()],
        true,
        1_000,
    )?;
    directory.upsert(frontend)?;
    directory.upsert(ProjectGroup::new(
        "backend",
        ["api".to_string()].into(),
        "",
        "",
        Vec::new(),
        false,
        1_000,
    )?)?;
    println!("groups: {}", directory.len());

    // T1: the deterministic suggester over a synthetic catalogue.
    let catalogue = vec![
        RepoDescriptor {
            name: "web".into(),
            path: "/code/acme/web".into(),
            org: Some("acme".into()),
        },
        RepoDescriptor {
            name: "docs".into(),
            path: "/code/acme/docs".into(),
            org: Some("acme".into()),
        },
        RepoDescriptor {
            name: "api".into(),
            path: "/code/other/api".into(),
            org: Some("other".into()),
        },
    ];
    for suggestion in suggest_groups(&catalogue, &[], &directory, 2_000) {
        println!("suggested: {} <- {:?}", suggestion.name, suggestion.repos);
    }

    // T3: a tab bound to `docs` resolves its project plus the alternates.
    if let Some(binding) = directory.binding_for("docs") {
        println!(
            "binding: project={} primary={} alternates={:?}",
            binding.project, binding.primary, binding.alternates
        );
    }

    // A2: ordering data — the favorite pins to the top of its band.
    if let Some(reference) = directory.ref_for("docs") {
        println!(
            "project reference: name={} favorite={}",
            reference.name, reference.favorite
        );
    }

    // T4: the store mirror document (the daemon persists this JSON row).
    if let Some(group) = directory.iter().next() {
        let stored = serde_json::to_string_pretty(group)?;
        println!("store document:\n{stored}");
    }
    Ok(())
}
