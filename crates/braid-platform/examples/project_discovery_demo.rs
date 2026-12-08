//! M63 example (`docs/milestones/M63.md`): the registry-configured
//! open-project discovery for the editors beyond the VS Code family. The
//! demo builds a realistic fake home inside a temp directory — a `JetBrains`
//! `recentProjects.xml` for `IntelliJ` IDEA *and* Android Studio, a Sublime
//! session document, Nova/Xcode project markers — then runs the discovery
//! engine per favorite and prints the honest report (source + confidence).
//! Run with
//! `cargo run -p braid-platform --example project_discovery_demo`.

use braid_platform::FakePlatform;
use braid_platform::window_discovery::WindowDiscovery;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// Writes `content` to `<dir>/<file>`, creating parents (the fixture
/// layout helper).
///
/// # Panics
///
/// Exits when the fixture directory cannot be created — the demo has no
/// recovery.
fn write_file(dir: &Path, file: &str, content: &str) {
    if let Err(err) = fs::create_dir_all(dir) {
        eprintln!("fixture dir failed: {err}");
        std::process::exit(1);
    }
    if let Err(err) = fs::write(dir.join(file), content) {
        eprintln!("fixture file failed: {err}");
        std::process::exit(1);
    }
}

/// A minimal `RecentProjectsManager` document with one opened project.
fn opened_project_xml(repo_name: &str) -> String {
    format!(
        "<application>\n  <component name=\"RecentProjectsManager\">\n    \
         <option name=\"additionalInfo\">\n      <map>\n        \
         <entry key=\"$USER_HOME$/repos/{repo_name}\">\n          <value>\n            \
         <RecentProjectMetaInfo opened=\"true\" projectWorkspaceId=\"w\" />\n\
         \x20         </value>\n        </entry>\n      </map>\n    </option>\n  </component>\n</application>\n"
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = tempfile::Builder::new()
        .prefix("m63-demo-home-")
        .tempdir()?;
    let home_path = home.path().to_path_buf();
    let repos = home_path.join("repos");
    for name in [
        "braid-lab",
        "pycharm-plugin",
        "android-app",
        "xcode-app",
        "nova-app",
    ] {
        fs::create_dir_all(repos.join(name))?;
    }
    let user_home = home_path.to_string_lossy().replace('\\', "/");

    // IntelliJ IDEA (2024.2): the opened project is discovered; the same
    // vendor root also hosts PyCharm, whose directory the product prefix
    // filter skips.
    write_file(
        &home_path.join("Library/Application Support/JetBrains/IntelliJIdea2024.2/options"),
        "recentProjects.xml",
        &opened_project_xml("braid-lab"),
    );
    // Android Studio writes under the Google vendor root.
    write_file(
        &home_path.join("Library/Application Support/Google/AndroidStudio2023.1/options"),
        "recentProjects.xml",
        &opened_project_xml("android-app"),
    );
    // Sublime's session names the open workspace file inside the repo; the
    // folder history (past sessions) never becomes a window.
    write_file(
        &home_path.join("Library/Application Support/Sublime Text/Local"),
        "Session.sublime_session",
        &format!(
            "{{\"windows\": [{{\"workspace\": \"{user_home}/repos/pycharm-plugin/plugin.sublime-workspace\"}}], \
             \"folder_history\": [\"/elsewhere/past.sublime-workspace\"]}}"
        ),
    );
    // Nova and Xcode markers live in the repos themselves.
    fs::create_dir_all(repos.join("nova-app").join(".nova"))?;
    fs::create_dir_all(repos.join("xcode-app").join("App.xcodeproj"))?;

    let fake = FakePlatform::new();
    let mut engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(250));
    engine.set_home(home_path);

    for favorite in [
        "intellij-idea",
        "android-studio",
        "sublime-text",
        "nova",
        "xcode",
        "vscode",
    ] {
        let report = engine.discover(&repos, favorite);
        println!("favorite: {favorite}");
        for window in &report.windows {
            println!(
                "  discovered {} — source={:?} confidence={:?}",
                window.repo_path.display(),
                window.source,
                window.confidence
            );
        }
        if report.windows.is_empty() {
            println!("  (no project state found)");
        }
    }
    Ok(())
}
