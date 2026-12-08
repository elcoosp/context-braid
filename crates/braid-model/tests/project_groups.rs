//! M71 (`docs/milestones/M71.md`) — the workspace-groups data model:
//! `ProjectGroup`/`ProjectDirectory` (T1), the deterministic group
//! suggester (T1), the project-level binding resolution (T3) and the
//! project-alias match channel (T3).
//!
//! Plan acceptance criteria pinned here:
//! > **A2.** Project membership affects ordering and grouping
//! > deterministically (snapshot tests).
//! (the A1 mute cascade is pinned by
//! `crates/braid-daemon/tests/project_groups_v2.rs`)

use braid_model::projects::{
    CO_EDIT_MIN_WEIGHT, ProjectBinding, ProjectDirectory, ProjectError, ProjectGroup,
    RepoDescriptor, suggest_groups,
};
use std::path::PathBuf;

fn group(name: &str, repos: &[&str]) -> ProjectGroup {
    ProjectGroup::new(
        name,
        repos.iter().copied().map(String::from).collect(),
        "",
        "",
        Vec::new(),
        false,
        1_000,
    )
    .expect("valid group")
}

/// T1: the directory upserts validated groups, replaces by name, removes
/// and resolves membership. INV-13: bounded at [`braid_model::projects::PROJECTS_CAP`].
#[test]
fn project_directory_upsert_remove_and_membership() {
    let mut directory = ProjectDirectory::new();
    directory
        .upsert(group("frontend", &["web", "docs"]))
        .expect("upsert");
    directory
        .upsert(group("backend", &["api"]))
        .expect("upsert");
    assert_eq!(directory.len(), 2, "two groups stored");
    let frontend = directory.group_of("web").expect("web is grouped");
    assert_eq!(frontend.name, "frontend");
    assert!(
        directory.group_of("unrelated").is_none(),
        "ungrouped repos resolve to None"
    );
    // Re-upserting the same name replaces (create/edit, T2).
    directory
        .upsert(group("frontend", &["web"]))
        .expect("replace");
    assert_eq!(directory.len(), 2, "replace does not grow the directory");
    assert!(directory.group_of("docs").is_none(), "old members released");
    assert!(directory.remove("backend"), "remove reports the removal");
    assert!(!directory.remove("backend"), "second remove is a no-op");
    assert!(directory.group_of("api").is_none());
}

/// T1/INV-13: the directory and its members are bounded, and invalid
/// groups are rejected with a coded error instead of silently accepted.
#[test]
fn project_directory_rejects_invalid_groups_and_enforces_caps() {
    let mut directory = ProjectDirectory::new();
    assert!(matches!(
        ProjectGroup::new(
            String::new(),
            vec!["api".into()],
            \"\",
            "",
            Vec::new(),
            false,
            0
        ),
        Err(ProjectError::EmptyName)
    ));
    assert!(matches!(
        ProjectGroup::new(
            "  ",
            vec!["api".into()],
            \"\",
            "",
            Vec::new(),
            false,
            0
        ),
        Err(ProjectError::EmptyName)
    ));
    assert!(matches!(
        group_with_repos("bad", Vec::new()),
        Err(ProjectError::NoMembers)
    ));
    for index in 0..braid_model::projects::PROJECTS_CAP {
        let name = format!("g{index:04}");
        directory
            .upsert(group(&name, &[&format!("repo-{index:04}")]))
            .expect("within cap");
    }
    assert!(
        matches!(
            directory.upsert(group("overflow", &["overflow-repo"])),
            Err(ProjectError::DirectoryFull)
        ),
        "INV-13: the directory cap is enforced"
    );
    assert_eq!(directory.len(), braid_model::projects::PROJECTS_CAP);
}

fn group_with_repos(name: &str, repos: Vec<String>) -> Result<ProjectGroup, ProjectError> {
    ProjectGroup::new(
        name.into(),
        repos,
        \"\",
        "",
        Vec::new(),
        false,
        0,
    )
}

/// T1: the suggester proposes deterministic groups from org names, shared
/// parent directories (monorepo-style layouts) and co-edit patterns, and
/// never suggests a group for repos that are already grouped (A2: the
/// output order is deterministic — sorted by group name).
#[test]
fn suggest_groups_are_deterministic_from_orgs_dirs_and_co_edits() {
    let repos = vec![
        RepoDescriptor {
            name: "web".into(),
            path: PathBuf::from("/code/acme/web"),
            org: Some("acme".into()),
        },
        RepoDescriptor {
            name: "docs".into(),
            path: PathBuf::from("/code/acme/docs"),
            org: Some("acme".into()),
        },
        RepoDescriptor {
            name: "api".into(),
            path: PathBuf::from("/code/other/api"),
            org: Some("other".into()),
        },
        RepoDescriptor {
            name: "monorepo-core".into(),
            path: PathBuf::from("/code/work/packages/core"),
            org: None,
        },
        RepoDescriptor {
            name: "monorepo-cli".into(),
            path: PathBuf::from("/code/work/packages/cli"),
            org: None,
        },
    ];
    let co_edits = vec![
        ("api".to_string(), "infra".to_string(), CO_EDIT_MIN_WEIGHT),
        ("infra".to_string(), "api".to_string(), 9),
    ];
    let mut existing = ProjectDirectory::new();
    existing
        .upsert(group("infra", &["infra"]))
        .expect("pre-grouped");

    let suggestions = suggest_groups(&repos, &co_edits, &existing, 1_000);
    let names: Vec<&str> = suggestions
        .iter()
        .map(|group| group.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["acme", "api + infra", "packages"],
        "one group per signal, sorted by name: {names:?}"
    );
    let acme = suggestions
        .iter()
        .find(|g| g.name == "acme")
        .expect("org group");
    assert_eq!(
        acme.repos,
        vec!["docs".to_string(), "web".to_string()],
        "org members sorted deterministically"
    );
    let packages = suggestions
        .iter()
        .find(|g| g.name == "packages")
        .expect("dir group");
    assert_eq!(
        packages.repos,
        vec!["monorepo-cli".to_string(), "monorepo-core".to_string()],
        "same-parent-dir (monorepo) members grouped"
    );
    let pair = suggestions
        .iter()
        .find(|g| g.name == "api + infra")
        .expect("co-edit group");
    assert_eq!(
        pair.repos,
        vec!["api".to_string(), "infra".to_string()],
        "co-edit partners grouped; already-grouped repos may join"
    );
    assert!(
        !names.iter().any(|n| *n == "other"),
        "single-repo orgs produce no group"
    );

    // A2 determinism: the same inputs produce byte-identical suggestions.
    let again = suggest_groups(&repos, &co_edits, &existing, 1_000);
    assert_eq!(suggestions, again, "the suggester is a pure function");
}

/// T3: a bound tab resolves to its project — the primary repo plus the
/// deterministic alternates (the project's other members, sorted).
#[test]
fn project_binding_resolves_primary_with_sorted_alternates() {
    let mut directory = ProjectDirectory::new();
    directory
        .upsert(group("platform", &["web", "api", "cli", "docs"]))
        .expect("upsert");
    let binding = directory.binding_for("api").expect("api is grouped");
    let ProjectBinding {
        project,
        primary,
        alternates,
    } = binding;
    assert_eq!(project, "platform");
    assert_eq!(primary, "api");
    assert_eq!(
        alternates,
        vec!["cli".to_string(), "docs".to_string(), "web".to_string()],
        "alternates are the sorted project siblings"
    );
    assert!(directory.binding_for("unrelated").is_none());
}

/// T3: a project alias is declarative match evidence — evidence carrying a
/// group alias lifts that group's member repos the way the M70 learned
/// aliases do (reason recorded, threshold policy unchanged).
#[test]
fn project_alias_evidence_binds_the_member_repo() {
    use braid_model::{MatchContext, TabContextPayload, match_tab_v2};

    let mut directory = ProjectDirectory::new();
    directory
        .upsert(
            ProjectGroup::new(
                "billing",
                vec!["invoice-api".into()],
                \"\",
                "",
                vec!["billing"],
                false,
                0,
            )
            .expect("valid"),
        )
        .expect("upsert");

    let tab = TabContextPayload {
        browser: "brave".into(),
        window_id: 1,
        tab_id: 7,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.example.com".into(),
        title: "fix the billing export flow".into(),
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 0,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
    };
    let repos = vec![
        (
            "invoice-api".to_string(),
            PathBuf::from("/code/invoice-api"),
        ),
        ("unrelated".to_string(), PathBuf::from("/code/unrelated")),
    ];
    let inherited = std::collections::HashMap::new();
    let decision = match_tab_v2(
        &tab,
        &MatchContext::new(&repos, &inherited).projects(&directory),
    );
    let braid_model::MatchDecision::Bind(outcome) = decision else {
        panic!("the project alias must bind the member repo, got {decision:?}");
    };
    assert_eq!(outcome.repo, "invoice-api");
    assert!(
        outcome
            .reasons
            .iter()
            .any(|reason| reason.contains("project alias") && reason.contains("billing")),
        "the explanation names the project alias: {:?}",
        outcome.reasons
    );

    // Without the project directory the evidence stays below the threshold:
    // the alias was the only signal (the control proves the channel works).
    let control = match_tab_v2(&tab, &MatchContext::new(&repos, &inherited));
    assert!(
        matches!(control, braid_model::MatchDecision::Unassigned),
        "the alias channel is the only evidence source here: {control:?}"
    );
}

/// T4: the learning export includes the project groups (serde round trip;
/// unknown newer fields are ignored on import, M70 T3 compatibility).
#[test]
fn learning_export_includes_project_groups() {
    use braid_model::corrections::{export_learning, import_learning};
    use braid_model::projects::ProjectGroup;

    let mut directory = ProjectDirectory::new();
    directory
        .upsert(
            ProjectGroup::new(
                "platform".into(),
                vec!["web".into(), "api".into()],
                "#ff8800",
                "layers",
                Vec::new(),
                true,
                5_000,
            )
            .expect("valid"),
        )
        .expect("upsert");
    let corrections = braid_model::CorrectionLayer::new();
    let aliases = braid_model::LearnedAliases::new();
    let exported = export_learning(&corrections, &aliases, &directory);
    let (round_tripped, _, projects) = import_learning(&exported).expect("re-import");
    assert!(round_tripped.is_empty());
    assert_eq!(projects.len(), 1, "the group rides the export");
    let restored = projects.group_of("web").expect("membership restored");
    assert_eq!(restored.name, "platform");
    assert!(restored.favorite, "the favorite flag survives the export");
}
