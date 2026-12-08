//! Project-state discovery benchmark (M63, `docs/milestones/M63.md`): pins
//! the cost of the new platform-independent parsers on realistic document
//! shapes — the strategy runs per editor probe on every window-discovery
//! refresh. Runs with
//! `cargo test -p braid-platform --bench project_files_criterion`
//! (harness-free, prints one line).
//!
//! The discovery-cost budget rides the M62 A3 rule ("Discovery cost < 5 ms
//! per refresh, cached by mtime"): the warm loop exercises the mtime cache
//! exactly as a refresh does and fails the bench when a cached refresh
//! exceeds the budget. The marker scan is bounded to one level under the
//! repos root (INV-13), so its cost grows with the repo count, not tree
//! depth.

use braid_platform::project_files::{
    ProjectFilesCache, jetbrains_projects_from_xml, scan_project_markers,
    sublime_session_workspaces,
};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

/// A `recentProjects.xml` in the shape `IntelliJ` writes: 96 projects under
/// `additionalInfo` (every third flagged `opened="true"`) plus a legacy
/// `recentPaths` list of 32 entries.
fn synthetic_recent_projects(entries: usize) -> String {
    let mut doc = String::from(
        "<application>\n  <component name=\"RecentProjectsManager\">\n    \
         <option name=\"additionalInfo\">\n      <map>\n",
    );
    for index in 0..entries {
        let _ = write!(
            doc,
            "        <entry key=\"$USER_HOME$/repos/repo-{index}\">\n          \
             <value>\n            <RecentProjectMetaInfo opened=\"{}\" \
             projectWorkspaceId=\"w-{index}\" />\n          </value>\n        </entry>\n",
            index % 3 == 0,
        );
    }
    doc.push_str("      </map>\n    </option>\n    <option name=\"recentPaths\">\n      <list>\n");
    for index in 0..32 {
        let _ = writeln!(
            doc,
            "        <option value=\"$USER_HOME$/work/legacy-{index}\" />"
        );
    }
    doc.push_str("      </list>\n    </option>\n  </component>\n</application>\n");
    doc
}

/// A `Session.sublime_session` with 64 workspace references.
fn synthetic_session(entries: usize) -> String {
    let mut doc = String::from("{\"windows\": [");
    for index in 0..entries {
        if index > 0 {
            doc.push(',');
        }
        let _ = write!(
            doc,
            "{{\"workspace\": \"/repos/repo-{index}/r.sublime-workspace\"}}"
        );
    }
    doc.push_str("]}");
    doc
}

fn main() {
    const ITERATIONS: usize = 500;
    const XML_ENTRIES: usize = 96;
    const SESSION_ENTRIES: usize = 64;
    const MARKER_REPOS: usize = 120;
    const DISCOVERY_BUDGET: Duration = Duration::from_millis(5);

    let home = Path::new("/");
    let xml = synthetic_recent_projects(XML_ENTRIES);
    let cold_start = Instant::now();
    let projects = jetbrains_projects_from_xml(&xml, home);
    let cold = cold_start.elapsed();
    assert_eq!(projects.len(), XML_ENTRIES + 32, "every entry parses");
    assert_eq!(
        projects.iter().filter(|project| project.opened).count(),
        XML_ENTRIES.div_ceil(3),
        "the opened flags survive the parse"
    );

    let session = synthetic_session(SESSION_ENTRIES);
    let workspaces = sublime_session_workspaces(&session, home);
    assert_eq!(workspaces.len(), SESSION_ENTRIES);

    // Marker scan over a bounded synthetic repos tree.
    let Ok(repos) = tempfile::Builder::new()
        .prefix("m63-bench-markers-")
        .tempdir()
    else {
        return;
    };
    for index in 0..MARKER_REPOS {
        let repo = repos.path().join(format!("repo-{index}"));
        if std::fs::create_dir_all(&repo).is_err() {
            return;
        }
        if index % 4 == 0 {
            if std::fs::create_dir_all(repo.join("App.xcodeproj")).is_err() {
                return;
            }
        } else if index % 4 == 1 && std::fs::create_dir_all(repo.join(".nova")).is_err() {
            return;
        }
    }
    let markers = ["*.xcodeproj", "*.xcworkspace", ".nova"];
    let scan_start = Instant::now();
    let found = scan_project_markers(repos.path(), &markers);
    let scan = scan_start.elapsed();
    assert_eq!(
        found.len(),
        MARKER_REPOS.div_ceil(4) + MARKER_REPOS.div_ceil(4)
    );

    // Warm cache loop: the per-refresh cost after the first parse.
    let mut cache = ProjectFilesCache::new();
    let state = repos.path().join("state");
    if std::fs::create_dir_all(state.join("options")).is_err() {
        return;
    }
    let state_file = state.join("options").join("recentProjects.xml");
    if std::fs::write(&state_file, &xml).is_err() {
        return;
    }
    let mut warm = Duration::ZERO;
    for _ in 0..ITERATIONS {
        let start = Instant::now();
        let cached = cache.recent_projects_for(&state_file, home);
        warm += start.elapsed();
        assert_eq!(cached.len(), XML_ENTRIES + 32);
    }
    let warm_avg = warm / u32::try_from(ITERATIONS).unwrap_or(1);

    println!(
        "m63 project_files: cold xml parse (96+32 entries) {cold:?}, \
         session scan (64 refs) ≈ {:?} (single pass over {ITERATIONS} iterations), \
         marker scan ({MARKER_REPOS} repos) {scan:?}, \
         warm cached refresh {warm_avg:?} (budget {DISCOVERY_BUDGET:?})",
        {
            let start = Instant::now();
            for _ in 0..ITERATIONS {
                let _parsed = sublime_session_workspaces(&session, home);
            }
            start.elapsed() / u32::try_from(ITERATIONS).unwrap_or(1)
        },
    );
    assert!(
        warm_avg < DISCOVERY_BUDGET,
        "cached discovery refresh {warm_avg:?} exceeded the M62 A3 budget {DISCOVERY_BUDGET:?}"
    );
    assert!(
        scan < DISCOVERY_BUDGET,
        "marker scan {scan:?} exceeded the M62 A3 discovery budget {DISCOVERY_BUDGET:?}"
    );
}
