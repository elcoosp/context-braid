//! M86 — monorepo awareness (`docs/milestones/M86.md`): workspace/manifest
//! detection over a repository tree, all fixtures local (no network).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M86 T1** — "Detect workspaces (pnpm/npm/yarn workspaces, Cargo
//!   workspaces, Nx/Turborepo/Bazel, Go modules, Python projects)."
//! - **M86 T2** — "Sub-project entities with their own tags, matching
//!   signals (package names) and test commands."
//! - **M86 A1** — "Matching uses package names; sessions bind to
//!   sub-projects with explanations." (The engine side is pinned by
//!   `package_intel_binds_its_repository` in the matcher; this file pins
//!   the bridge that turns detection into the intel map the daemon feeds
//!   the engine.)
//! - **M86 A2** — "Detection of workspace config cost < 20 ms per repo
//!   (cached)." (The cached path is asserted here; the cold path is
//!   measured by the `monorepo_criterion` bench.)

use braid_git::monorepo::{
    MonorepoReport, SubProjectKind, WorkspaceKind, detect_workspaces, repo_intel,
};
use braid_model::RepoIntel;
use std::fs;

/// Writes `rel → content` under `root` and creates parent directories.
fn put(root: &std::path::Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        // Fixture setup failures surface as the test's own assertion
        // failures (the lints deny `expect` outside `#[test]` fns).
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, content);
}

/// M86 T1: a pnpm workspace's `packages:` members surface as sub-projects
/// with their package names and the pnpm test command.
#[test]
fn pnpm_workspaces_detect_members() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - packages/*\n  - apps/web\n",
    );
    put(
        root.path(),
        "packages/cart/package.json",
        r#"{"name":"@shop/cart","scripts":{"test":"vitest run"}}"#,
    );
    put(
        root.path(),
        "apps/web/package.json",
        r#"{"name":"@shop/web","scripts":{}}"#,
    );

    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Pnpm));
    let names: Vec<&str> = report
        .sub_projects
        .iter()
        .map(|sub| sub.name.as_str())
        .collect();
    assert_eq!(names, vec!["@shop/cart", "@shop/web"], "T2: package names");
    let cart = &report.sub_projects[0];
    assert_eq!(cart.kind, SubProjectKind::Pnpm);
    assert_eq!(
        cart.test_cmd.as_deref(),
        Some("pnpm test"),
        "T2: a package with a test script carries its test command"
    );
    assert!(
        report.sub_projects[1].test_cmd.is_none(),
        "a package without a test script answers honestly (no invented command)"
    );
}

/// M86 T1: an npm/yarn `workspaces` field in `package.json` detects the
/// same way; the kind follows the lockfile (yarn.lock → yarn).
#[test]
fn npm_and_yarn_workspaces_detect_members() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "package.json",
        r#"{"name":"root","workspaces":["packages/*"]}"#,
    );
    put(
        root.path(),
        "packages/api/package.json",
        r#"{"name":"@shop/api","scripts":{"test":"jest"}}"#,
    );
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Npm));
    assert_eq!(report.sub_projects.len(), 1);
    assert_eq!(report.sub_projects[0].name, "@shop/api");
    assert_eq!(report.sub_projects[0].test_cmd.as_deref(), Some("npm test"));

    put(root.path(), "yarn.lock", "# yarn lockfile v1\n");
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Yarn));
}

/// M86 T1: a Cargo workspace's `members` globs expand into crate
/// sub-projects whose test command is `cargo test -p <name>`.
#[test]
fn cargo_workspaces_detect_members() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    put(
        root.path(),
        "crates/billing/Cargo.toml",
        "[package]\nname = \"billing\"\nversion = \"0.1.0\"\n",
    );
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Cargo));
    assert_eq!(report.sub_projects.len(), 1, "the crates/* glob expanded");
    let billing = &report.sub_projects[0];
    assert_eq!(billing.name, "billing");
    assert_eq!(billing.kind, SubProjectKind::Cargo);
    assert_eq!(billing.test_cmd.as_deref(), Some("cargo test -p billing"));
    assert!(
        billing.path.ends_with("crates/billing"),
        "the member's path is absolute under the repo root"
    );
}

/// M86 T1: a `go.work` file lists its module members; each member is a Go
/// sub-project with the `go test ./...` command.
#[test]
fn go_work_modules_detect() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "go.work",
        "go 1.22\n\nuse (\n\t./services/cart\n\t./services/web\n)\n",
    );
    put(root.path(), "services/cart/go.mod", "module shop/cart\n");
    put(root.path(), "services/web/go.mod", "module shop/web\n");
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Go));
    let names: Vec<&str> = report
        .sub_projects
        .iter()
        .map(|sub| sub.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["cart", "web"],
        "member names come from the dirs"
    );
    assert_eq!(report.sub_projects[0].kind, SubProjectKind::GoModule);
    assert_eq!(
        report.sub_projects[0].test_cmd.as_deref(),
        Some("go test ./..."),
        "T2: the Go test command rides the sub-project"
    );
}

/// M86 T1: Nx/Turborepo/Bazel are detected by their marker files and do
/// not mask the underlying package manager's members.
#[test]
fn turborepo_and_bazel_markers_detect() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "package.json",
        r#"{"name":"root","workspaces":["apps/*"]}"#,
    );
    put(root.path(), "turbo.json", r#"{"tasks":{}}"#);
    put(root.path(), "apps/ios/package.json", r#"{"name":"ios"}"#);
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Turborepo));
    assert_eq!(report.sub_projects.len(), 1);

    put(root.path(), "MODULE.bazel", "module(name = \"shop\")\n");
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Bazel));
}

/// M86 T1: a Python uv workspace's `members` detect; poetry-style root
/// projects answer without invented members.
#[test]
fn python_workspace_detects_members() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "pyproject.toml",
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    );
    put(
        root.path(),
        "packages/ledger/pyproject.toml",
        "[project]\nname = \"ledger\"\nversion = \"0.1.0\"\n",
    );
    let report = detect_workspaces(root.path());
    assert_eq!(report.root_kind, Some(WorkspaceKind::Python));
    assert_eq!(report.sub_projects.len(), 1);
    assert_eq!(report.sub_projects[0].name, "ledger");
    assert_eq!(report.sub_projects[0].kind, SubProjectKind::Python);
    assert_eq!(report.sub_projects[0].test_cmd.as_deref(), Some("pytest"));
}

/// A single-package repository is not a monorepo: the report is empty
/// (honest absence, INV-15) and detection never invents sub-projects.
#[test]
fn single_package_repo_answers_empty() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "package.json",
        r#"{"name":"solo","scripts":{"test":"node test.js"}}"#,
    );
    let report = detect_workspaces(root.path());
    assert_eq!(report, MonorepoReport::default());
}

/// Detection is total on hostile input: unreadable manifests, malformed
/// YAML/JSON/TOML and missing members degrade to an empty report — never
/// a panic, never a partial guess (INV-11: untrusted content is data).
#[test]
fn hostile_manifests_degrade_to_empty() {
    let root = tempfile::tempdir().expect("tmp");
    put(root.path(), "pnpm-workspace.yaml", "\t::not yaml [\n");
    put(root.path(), "package.json", "{broken json");
    put(root.path(), "Cargo.toml", "[workspace\nmembers = = =");
    put(root.path(), "go.work", "use ((\n");
    let report = detect_workspaces(root.path());
    assert!(
        report.sub_projects.is_empty(),
        "malformed manifests yield no members"
    );
}

/// INV-13: a glob that would expand beyond the member cap stops at the
/// cap instead of walking unbounded.
#[test]
fn member_expansion_is_bounded() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - packages/*\n",
    );
    for index in 0..(braid_git::monorepo::SUB_PROJECT_CAP + 16) {
        put(
            root.path(),
            &format!("packages/pkg-{index}/package.json"),
            &format!(r#"{{"name":"pkg-{index}"}}"#),
        );
    }
    let report = detect_workspaces(root.path());
    assert_eq!(
        report.sub_projects.len(),
        braid_git::monorepo::SUB_PROJECT_CAP,
        "the member set is capped (INV-13)"
    );
}

/// M86 A1: detection feeds the matcher's package intel — the sub-project
/// names become the repo's package names, exactly the map
/// `package_intel_binds_its_repository` exercises.
#[test]
fn detection_bridges_into_the_matching_intel() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - packages/*\n",
    );
    put(
        root.path(),
        "packages/checkout-service/package.json",
        r#"{"name":"@shop/checkout-service"}"#,
    );
    let report = detect_workspaces(root.path());
    let intel: RepoIntel = repo_intel("shop", &report);
    assert_eq!(
        intel.packages.get("shop").map(Vec::as_slice),
        Some(&["@shop/checkout-service".to_string()][..]),
        "M86 A1: the sub-project names ride the repo's intel entry"
    );
}

/// M86 A2: the cached detection answers well under the 20 ms budget — a
/// second call for the same tree is served from the cache (INV-01: cheap
/// enough for the per-poll assembly).
#[test]
fn cached_detection_answers_under_budget() {
    let root = tempfile::tempdir().expect("tmp");
    put(
        root.path(),
        "pnpm-workspace.yaml",
        "packages:\n  - packages/*\n",
    );
    put(
        root.path(),
        "packages/cart/package.json",
        r#"{"name":"@shop/cart"}"#,
    );
    let _ = detect_workspaces(root.path()); // prime the cache
    let started = std::time::Instant::now();
    let report = detect_workspaces(root.path());
    let elapsed = started.elapsed();
    assert_eq!(report.sub_projects.len(), 1);
    assert!(
        elapsed.as_millis() < 20,
        "M86 A2: cached detection must stay < 20 ms per repo, took {elapsed:?}"
    );
}
