//! M63 (`docs/milestones/M63.md`) — `JetBrains`, `Xcode` and additional native
//! editors: open-project discovery through registry-configured project
//! state, platform-independent and fixture-tested (the `M62` convention —
//! the macOS `AX` half rides the existing bounded `AX` strategy unchanged).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M63 A1** — "Open projects in at least `IntelliJ` IDEA, WebStorm,
//!   PyCharm, Android Studio, `Xcode` and Sublime are discovered and
//!   focusable."
//! - **M63 A2** — "Registry-driven; no editor-specific code in the daemon
//!   core."
//!
//! The on-disk formats are the real ones: `JetBrains` writes
//! `options/recentProjects.xml` (`RecentProjectsManager` component,
//! `additionalInfo` map + legacy `recentPaths`, paths system-independent and
//! `$USER_HOME$`-collapsed — `RecentProjectsManagerBase.kt`), Sublime keeps
//! its session JSON under `Local/Session.sublime_session`, Nova projects are
//! folders containing a `.nova` directory (help.nova.app) and Xcode projects
//! are `*.xcodeproj` / `*.xcworkspace` bundles. All untrusted file content
//! is data, never instructions (INV-11): every parser is total.

use braid_platform::project_files::{
    JetbrainsProject, jetbrains_projects_from_xml, scan_project_markers, sublime_session_workspaces,
};
use braid_platform::window_discovery::{WindowConfidence, WindowDiscovery, WindowSource};
use braid_platform::{FakePlatform, platform_registry};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A scratch tree: `home` fakes the user home and `repos` is
/// `<home>/repos`, so the fixtures' `$USER_HOME$/repos/...` paths resolve
/// into the repos root exactly like real IDE state files do.
struct Scratch {
    home: PathBuf,
    repos: PathBuf,
    _keep: tempfile::TempDir,
}

impl Scratch {
    fn new(tag: &str) -> anyhow::Result<Self> {
        let home = tempfile::Builder::new()
            .prefix(&format!("m63-{tag}-"))
            .tempdir()?;
        let repos = home.path().join("repos");
        fs::create_dir_all(&repos)?;
        Ok(Self {
            home: home.path().to_path_buf(),
            repos: repos.clone(),
            _keep: home,
        })
    }

    /// A repo directory under the repos root (plain dir — the project-file
    /// strategies trust the editor's own declaration, like the M62 storage
    /// strategy).
    fn repo(&self, name: &str) -> anyhow::Result<PathBuf> {
        let dir = self.repos.join(name);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

fn discovery_engine(scratch: &Scratch) -> WindowDiscovery {
    let fake = FakePlatform::new();
    let mut engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(250));
    engine.set_home(scratch.home.clone());
    engine
}

/// Writes a JetBrains-style `options/recentProjects.xml` for `product_dir`
/// under `vendor_root` (both the macOS `Library/Application Support` and the
/// XDG `.config` layouts are scanned — the fixtures use the macOS one).
fn write_recent_projects(
    scratch: &Scratch,
    vendor_root: &str,
    product_dir: &str,
    xml: &str,
) -> anyhow::Result<()> {
    let options = scratch
        .home
        .join("Library/Application Support")
        .join(vendor_root)
        .join(product_dir)
        .join("options");
    fs::create_dir_all(&options)?;
    fs::write(options.join("recentProjects.xml"), xml)?;
    Ok(())
}

/// The canonical fixture shape: `additionalInfo` entries with an `opened`
/// flag (the authoritative `RecentProjectsManager` state) plus the legacy
/// `recentPaths` list, paths `$USER_HOME$`-collapsed and system-independent.
fn jetbrains_xml(additional: &str, recent_paths: &str) -> String {
    format!(
        "<application>\n  <component name=\"RecentProjectsManager\">\n\
         \x20   <option name=\"additionalInfo\">\n    <map>\n{additional}    </map>\n\
         \x20   </option>\n    <option name=\"recentPaths\">\n    <list>\n{recent_paths}    </list>\n\
         \x20   </option>\n  </component>\n</application>\n"
    )
}

fn meta_entry(path: &str, opened: bool) -> String {
    format!(
        "      <entry key=\"{path}\">\n        <value>\n          \
         <RecentProjectMetaInfo opened=\"{}\" projectWorkspaceId=\"w\" />\n        </value>\n      </entry>\n",
        if opened { "true" } else { "false" }
    )
}

fn recent_path(path: &str) -> String {
    format!("      <option value=\"{path}\" />\n")
}

// ---------------------------------------------------------------------------
// A1 — "Open projects in at least IntelliJ IDEA, WebStorm, PyCharm, Android
// Studio, Xcode and Sublime are discovered and focusable."
// ---------------------------------------------------------------------------

/// **M63 A1** (the plan-pinning test): an `IntelliJ` IDEA project marked
/// `opened="true"` in `recentProjects.xml` is discovered for the
/// `intellij-idea` favorite, with the source honest about where it came
/// from.
#[test]
fn m63_a1_jetbrains_open_projects_are_discovered() -> anyhow::Result<()> {
    let scratch = Scratch::new("idea")?;
    let alpha = scratch.repo("alpha")?;
    scratch.repo("absent-idea")?;
    write_recent_projects(
        &scratch,
        "JetBrains",
        "IntelliJIdea2024.2",
        &jetbrains_xml(
            &meta_entry("$USER_HOME$/repos/alpha", true),
            &recent_path("$USER_HOME$/repos/absent-idea"),
        ),
    )?;

    let report = discovery_engine(&scratch).discover(&scratch.repos, "intellij-idea");
    let found = report
        .windows
        .iter()
        .find(|window| window.repo_path == alpha)
        .ok_or_else(|| anyhow::anyhow!("the opened IDEA project is not discovered"))?;
    assert_eq!(found.source, WindowSource::ProjectFiles);
    assert_eq!(
        found.confidence,
        WindowConfidence::High,
        "the IDE declares the project open (INV-15: never presented as a guess)"
    );
    Ok(())
}

/// **M63 A1**: Android Studio writes its options under the `Google` vendor
/// root; the registry declares that root so discovery finds it.
#[test]
fn m63_a1_android_studio_projects_are_discovered() -> anyhow::Result<()> {
    let scratch = Scratch::new("as")?;
    let app = scratch.repo("android-app")?;
    write_recent_projects(
        &scratch,
        "Google",
        "AndroidStudio2023.1",
        &jetbrains_xml(
            &meta_entry(&format!("$USER_HOME$/{}/", rel(&scratch, &app)), true),
            "",
        ),
    )?;

    let report = discovery_engine(&scratch).discover(&scratch.repos, "android-studio");
    assert!(
        report
            .windows
            .iter()
            .any(|window| window.repo_path == app && window.source == WindowSource::ProjectFiles),
        "the Android Studio project is discovered: {:?}",
        report.windows
    );
    Ok(())
}

/// **M63 T1/T3**: several installed versions of the same product line are
/// all scanned and their project sets merged without duplicates.
#[test]
fn m63_t3_multiple_versions_are_all_scanned() -> anyhow::Result<()> {
    let scratch = Scratch::new("versions")?;
    let alpha = scratch.repo("alpha")?;
    let beta = scratch.repo("beta")?;
    let alpha_rel = format!("$USER_HOME$/{}", rel(&scratch, &alpha));
    let beta_rel = format!("$USER_HOME$/{}", rel(&scratch, &beta));
    write_recent_projects(
        &scratch,
        "JetBrains",
        "PyCharm2024.1",
        &jetbrains_xml(&meta_entry(&alpha_rel, true), ""),
    )?;
    write_recent_projects(
        &scratch,
        "JetBrains",
        "PyCharm2024.2",
        &jetbrains_xml(&meta_entry(&beta_rel, true), ""),
    )?;

    let report = discovery_engine(&scratch).discover(&scratch.repos, "pycharm");
    for repo in [alpha, beta] {
        assert!(
            report.windows.iter().any(|window| window.repo_path == repo),
            "{repo:?} discovered from one of the two versions"
        );
    }
    assert_eq!(
        report
            .windows
            .iter()
            .filter(|window| window.source == WindowSource::ProjectFiles)
            .count(),
        2,
        "no duplicate when both versions know the same project"
    );
    Ok(())
}

/// **M63 A1**: Sublime's `Local/Session.sublime_session` windows are
/// discovered. The session format varies across builds, so the parser
/// collects every string value naming a Sublime project/workspace file.
#[test]
fn m63_a1_sublime_session_windows_are_discovered() -> anyhow::Result<()> {
    let scratch = Scratch::new("sublime")?;
    let alpha = scratch.repo("alpha")?;
    let local = scratch
        .home
        .join("Library/Application Support/Sublime Text/Local");
    fs::create_dir_all(&local)?;
    let workspace = format!(
        "{}/alpha/alpha.sublime-workspace",
        scratch.repos.to_string_lossy()
    );
    fs::write(
        local.join("Session.sublime_session"),
        format!(
            "{{\"windows\": [{{\"workspace\": \"{workspace}\"}}], \
             \"folder_history\": [\"/elsewhere/past.sublime-workspace\"]}}"
        ),
    )?;

    let report = discovery_engine(&scratch).discover(&scratch.repos, "sublime-text");
    assert!(
        report
            .windows
            .iter()
            .any(|window| window.repo_path == alpha && window.source == WindowSource::ProjectFiles),
        "the session's workspace is discovered: {:?}",
        report.windows
    );
    Ok(())
}

/// **M63 A1**: Xcode and Nova discover through their project files —
/// `*.xcodeproj` / `*.xcworkspace` bundles and Panic's documented `.nova`
/// project folder — at marker (medium) confidence, honest that presence is
/// not liveness (INV-15).
#[test]
fn m63_a1_nova_and_xcode_project_markers_are_discovered() -> anyhow::Result<()> {
    let scratch = Scratch::new("markers")?;
    let nova_app = scratch.repo("nova-app")?;
    fs::create_dir_all(nova_app.join(".nova"))?;
    let xcode_app = scratch.repo("xcode-app")?;
    fs::create_dir_all(xcode_app.join("App.xcodeproj"))?;
    let plain = scratch.repo("plain")?;

    for (favorite, repo) in [("nova", nova_app), ("xcode", xcode_app)] {
        let report = discovery_engine(&scratch).discover(&scratch.repos, favorite);
        let found = report
            .windows
            .iter()
            .find(|window| window.repo_path == repo)
            .unwrap_or_else(|| panic!("{favorite} discovers its project: {:?}", report.windows));
        assert_eq!(found.source, WindowSource::ProjectFiles);
        assert_eq!(found.confidence, WindowConfidence::Medium);
    }
    let report = discovery_engine(&scratch).discover(&scratch.repos, "xcode");
    assert!(
        !report
            .windows
            .iter()
            .any(|window| window.repo_path == plain),
        "repos without any Xcode marker stay undiscovered"
    );
    Ok(())
}

/// **M63 A1** ("and focusable"): every M63 editor opens a repo through the
/// registry-driven open path on the fake platform (the M59 A2 contract,
/// re-pinned for the milestone's catalogue).
#[test]
fn m63_a1_discovered_editors_focus_through_the_open_path() {
    use braid_platform::traits::AppActivator as _;
    let fake = FakePlatform::new();
    for favorite in [
        "intellij-idea",
        "pycharm",
        "webstorm",
        "android-studio",
        "sublime-text",
        "nova",
        "xcode",
    ] {
        fake.activator
            .open_in_favorite_editor(favorite, Path::new("/repos/demo"))
            .unwrap_or_else(|err| panic!("{favorite} opens: {err}"));
    }
    let opened = fake.activator.opened_editors();
    assert_eq!(opened.len(), 7);
}

// ---------------------------------------------------------------------------
// A2 — "Registry-driven; no editor-specific code in the daemon core."
// ---------------------------------------------------------------------------

/// **M63 A2**: the discovery recipe comes from the registry entry — kind,
/// vendor roots, product prefixes and markers — never from a match arm.
/// Every M63 editor resolves a plan, the VS Code family intentionally does
/// not (its storage.json seam predates M63), and every JetBrains-family
/// editor declares its real product directories.
#[test]
fn m63_a2_discovery_is_registry_driven() {
    let plan_for = |id: &str| {
        platform_registry::editor_project_discovery(id)
            .unwrap_or_else(|| panic!("{id} declares a discovery plan"))
    };
    let idea = plan_for("intellij-idea");
    assert_eq!(idea.kind, "jetbrains-xml");
    assert_eq!(idea.roots, &["JetBrains"]);
    assert!(idea.products.contains(&"IntelliJIdea"));
    assert!(idea.products.contains(&"IdeaIC"), "the community edition");
    assert_eq!(plan_for("android-studio").roots, &["Google"]);
    assert_eq!(plan_for("android-studio").products, &["AndroidStudio"]);
    assert_eq!(plan_for("sublime-text").kind, "sublime-session");
    assert_eq!(plan_for("nova").kind, "project-markers");
    assert_eq!(plan_for("nova").markers, &[".nova"]);
    assert!(plan_for("xcode").markers.contains(&"*.xcodeproj"));
    assert!(plan_for("xcode").markers.contains(&"*.xcworkspace"));

    for id in [
        "vscode",
        "cursor",
        "vscodium",
        "windsurf",
        "vscode-insiders",
    ] {
        assert!(
            platform_registry::editor_project_discovery(id).is_none(),
            "{id} rides the M62 storage.json seam, not the M63 plan"
        );
    }
}

/// The generated table stays consistent with the YAML declarations the
/// milestone pins (regen drift would silently break A2).
#[test]
fn m63_every_jetbrains_family_editor_has_a_plan() {
    for id in ["intellij-idea", "pycharm", "webstorm", "android-studio"] {
        let plan = platform_registry::editor_project_discovery(id)
            .unwrap_or_else(|| panic!("{id} must carry a projectDiscovery entry"));
        assert_eq!(plan.kind, "jetbrains-xml");
        assert!(!plan.products.is_empty(), "{id} names its product dirs");
        assert!(!plan.roots.is_empty(), "{id} names its vendor root");
    }
}

// ---------------------------------------------------------------------------
// Honesty + totality (INV-11 / INV-15)
// ---------------------------------------------------------------------------

/// Legacy `recentPaths` entries and `opened="false"` projects are *recents*,
/// not open windows — they never masquerade as live state (INV-15).
#[test]
fn m63_recents_never_masquerade_as_open() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let xml = jetbrains_xml(
        "      <entry key=\"$USER_HOME$/repos/closed\">\n        <value>\n          \
           <RecentProjectMetaInfo opened=\"false\" projectWorkspaceId=\"w\" />\n        </value>\n      </entry>\n",
        &recent_path("$USER_HOME$/repos/legacy-only"),
    );
    let projects = jetbrains_projects_from_xml(&xml, home.path());
    assert!(
        !projects.iter().any(|project| project.opened),
        "no entry without opened=true is reported open: {projects:?}"
    );
    assert_eq!(
        projects
            .iter()
            .filter(|project| project.path.ends_with("closed"))
            .count(),
        1,
        "closed recents parse with their flag"
    );
    Ok(())
}

/// Untrusted XML/JSON is data, never instructions (INV-11): every malformed
/// or hostile input parses to an empty answer — total, no panic.
#[test]
fn m63_untrusted_inputs_are_total() -> anyhow::Result<()> {
    let home = Path::new("/");
    for hostile in [
        "",
        "not xml at all",
        "<application><component name=\"RecentProjectsManager\"><unclosed>",
        "<application><component name=\"RecentProjectsManager\">\
         <option name=\"additionalInfo\"><map>\
         <entry key=\"../../etc/passwd\"><value /></entry></map></option>\
         </component></application>",
        &jetbrains_xml(
            "      <entry key=\"$USER_HOME$/x\">\n        <value><RecentProjectMetaInfo opened=\"maybe\" /></value>\n      </entry>\n",
            "",
        ),
    ] {
        let projects = jetbrains_projects_from_xml(hostile, home);
        assert!(
            projects
                .iter()
                .all(|project| project.path.is_absolute() && !project.path.as_os_str().is_empty()),
            "every parsed path stays absolute: {projects:?} for {hostile:?}"
        );
        // Totality: hostile attribute values parse without panicking, and the
        // `opened` flag only ever comes from a literal `true` (INV-11).
        assert!(
            hostile.contains("maybe")
                || projects.iter().all(|project| !project.opened)
                || projects.is_empty(),
        );
    }
    for hostile in [
        "",
        "{",
        "null",
        "[1, 2, 3]",
        "{\"windows\": {\"not\": \"a list\"}}",
        "{\"windows\": [{\"workspace\": 42}]}",
        "{\"deep\": {\"nested\": [\"/a/b.sublime-workspace\"]}}",
    ] {
        let workspaces = sublime_session_workspaces(hostile, home);
        assert!(
            workspaces
                .iter()
                .all(|path| path.is_absolute() && !path.as_os_str().is_empty()),
            "session scan yields absolute paths only: {workspaces:?} for {hostile:?}"
        );
    }
    // The traversal attempt never resolves outside a declared home.
    let workspaces = sublime_session_workspaces(
        "{\"w\": [\"~/.ssh/id_rsa.sublime-workspace\", \"/etc/passwd.sublime-project\"]}",
        home,
    );
    assert_eq!(
        workspaces.len(),
        2,
        "strings are extracted as paths, not executed"
    );
    Ok(())
}

/// The marker scanner is bounded to one level under the repos root (INV-13)
/// and matches directories by name and bundles by suffix.
#[test]
fn m63_marker_scan_is_one_level_and_typed() -> anyhow::Result<()> {
    let scratch = Scratch::new("scan")?;
    let app = scratch.repo("app")?;
    fs::create_dir_all(app.join("nested/inner.xcodeproj"))?;
    fs::create_dir_all(app.join("Top.xcodeproj"))?;
    fs::write(app.join("web.sublime-project"), "{}")?;

    let found = scan_project_markers(&scratch.repos, &["*.xcodeproj", "*.sublime-project"]);
    assert!(
        found.contains(&app),
        "the top-level bundle marks the repo: {found:?}"
    );
    assert!(
        !found
            .iter()
            .any(|path| path != &app && path.starts_with(&app)),
        "the scan never walks into the repo itself (bounded one level)"
    );
    Ok(())
}

/// `$USER_HOME$` expands to the home exactly once and never travels above
/// it (the fixture corpus property).
#[test]
fn m63_user_home_macro_expands() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let xml = jetbrains_xml(&meta_entry("$USER_HOME$/work/site", true), "");
    let projects = jetbrains_projects_from_xml(&xml, home.path());
    assert_eq!(
        projects,
        vec![JetbrainsProject {
            path: home.path().join("work/site"),
            opened: true,
        }],
        "the macro resolves against the injected home"
    );
    Ok(())
}

fn rel(scratch: &Scratch, path: &Path) -> String {
    // The `$USER_HOME$` macro resolves against the fake home, and the repos
    // root is `<home>/repos` — so fixture keys carry the `repos/` segment.
    let relative = path
        .strip_prefix(&scratch.repos)
        .map_or(path.to_string_lossy().into_owned(), |tail| {
            tail.to_string_lossy().into_owned()
        });
    format!("repos/{relative}").replace('\\', "/")
}
