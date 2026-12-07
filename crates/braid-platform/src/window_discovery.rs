//! Privilege-ordered window discovery (M60 T2/T3, `docs/milestones/M60.md`):
//! one engine that walks the enumeration strategies from least to most
//! permission-hungry — workspace/storage files, Accessibility, CoreGraphics
//! on-screen, CoreGraphics all — and reports every discovered window with
//! its `source` and `confidence`, plus an honest skip list for the
//! strategies that could not run.
//!
//! Plan contract: **T2** "Implement window enumeration strategies ordered by
//! privilege: workspace/storage files, AX (with
//! `AXUIElementSetMessagingTimeout`), CG on-screen, CG all; return
//! `confidence` and `source`." A3 pins the bound: "No unbounded AX call can
//! block longer than 250 ms" — the engine runs every AX probe behind an
//! injected bound (default 250 ms) and falls through on timeout, so a wedged
//! AX call can never stall discovery.
//!
//! Honesty bar (INV-15): a strategy that cannot run because a permission is
//! denied/unknown is reported in [`DiscoveryReport::skipped`] with the exact
//! [`SkipReason`] — the UI never guesses silently.

use crate::editor::resolve_editor_spec;
use crate::permissions::{PermissionKind, PermissionState};
use crate::project_files::ProjectFilesCache;
use crate::traits::{AxProbe, PermissionProbe, PlatformHandles, ProcessTable, WindowSystem};
use crate::workspace_parse::{RemoteWorkspace, WorkspaceFileCache};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

/// The default AX probe bound (M60 A3: no unbounded AX call).
pub const DEFAULT_AX_TIMEOUT: Duration = Duration::from_millis(250);

/// One window of the full (minimized and other-Space included) CoreGraphics
/// window list — the typed M60 T3 wrapper over `CGWindowListCopyWindowInfo`
/// with `kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CgWindow {
    /// Owning process id.
    pub pid: i32,
    /// Lowercased owner application name.
    pub owner: String,
    /// Window title (`kCGWindowName`; empty when Screen Recording is denied).
    pub title: String,
    /// Whether the window is currently on screen (minimized and
    /// other-Space windows report `false` — M60 A2).
    pub on_screen: bool,
}

/// Where a discovered window came from, in privilege order (M60 T2): the
/// lower the enum value, the more the source is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WindowSource {
    /// Editor workspace/storage files (VS Code family `storage.json`) — no
    /// TCC permission needed.
    WorkspaceFiles,
    /// Editor project state beyond the VS Code family (M63): registry-
    /// configured `recentProjects.xml` / Sublime session parses and
    /// repo-local project markers — also no TCC permission needed.
    ProjectFiles,
    /// Accessibility window titles of the editor's processes.
    Accessibility,
    /// CoreGraphics list restricted to on-screen windows.
    CoreGraphicsOnScreen,
    /// Full CoreGraphics list: minimized and other-Space windows too (A2).
    CoreGraphicsAll,
}

/// How much trust to put in a match from a given source (M60 T2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WindowConfidence {
    /// Declared by the editor itself (storage files).
    High,
    /// AX window title of the editor's own process.
    Medium,
    /// Screen-scraped CoreGraphics title match.
    Low,
}

/// One discovered editor window mapped to a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredWindow {
    /// The repository directory the window was mapped to.
    pub repo_path: PathBuf,
    /// The raw window title (or the workspace folder URI source for
    /// storage-file matches — never parsed as instructions, INV-11).
    pub title: String,
    /// Which enumeration strategy found it.
    pub source: WindowSource,
    /// The match confidence for that strategy.
    pub confidence: WindowConfidence,
}

/// Why a strategy could not run (M60 A1 "precise guidance": the skip list
/// names the exact permission and the remediation follows from it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The kind's permission is denied on this machine.
    PermissionDenied(PermissionKind),
    /// The probe cannot answer for the kind — honest skip, never a guess
    /// (INV-15).
    PermissionUnknown(PermissionKind),
    /// The AX probe exceeded the engine's bound (M60 A3); `after_ms` is the
    /// bound that elapsed.
    ProbeTimeout { after_ms: u64 },
    /// The favorite editor has no running process to probe.
    EditorNotRunning,
}

/// One strategy that did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSource {
    /// The strategy that was skipped.
    pub source: WindowSource,
    /// Why it could not run.
    pub reason: SkipReason,
}

/// The engine's answer: discovered windows (deduplicated by repository path
/// with the most privileged source winning), the remote sessions the editor
/// declared (M62 T1), plus the honest skip list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    /// Windows discovered by the strategies that ran.
    pub windows: Vec<DiscoveredWindow>,
    /// Remote workspace sessions from the storage-file strategy (M62 T1:
    /// `vscode-remote` ssh / dev-container / WSL authorities), deduplicated.
    pub remote: Vec<RemoteWorkspace>,
    /// Strategies that could not run, with reasons.
    pub skipped: Vec<SkippedSource>,
}

impl DiscoveryReport {
    /// The deduplicated remediation guidance keys for every skipped source
    /// with a permission-shaped reason (M60 A1 "precise guidance"; keys fit
    /// the M16 remedy catalogue).
    #[must_use]
    pub fn remediation_keys(&self) -> Vec<String> {
        let mut keys = BTreeSet::new();
        for skip in &self.skipped {
            let kind = match &skip.reason {
                SkipReason::PermissionDenied(kind) | SkipReason::PermissionUnknown(kind) => *kind,
                SkipReason::ProbeTimeout { .. } | SkipReason::EditorNotRunning => continue,
            };
            keys.insert(
                crate::permissions::PermissionManager::remediation(kind)
                    .guidance_key
                    .to_string(),
            );
        }
        keys.into_iter().collect()
    }
}

/// The privilege-ordered discovery engine (M60 T2). Built from the platform
/// handle bundle; `ax_timeout` bounds every AX probe (A3). Workspace files
/// are parsed through an mtime-keyed [`WorkspaceFileCache`] so a refresh that
/// finds no change re-parses nothing (M62 A3).
pub struct WindowDiscovery {
    home: PathBuf,
    processes: Arc<dyn ProcessTable>,
    ax: Arc<dyn AxProbe>,
    windows: Arc<dyn WindowSystem>,
    permissions: Arc<dyn PermissionProbe>,
    ax_timeout: Duration,
    workspace_cache: Mutex<WorkspaceFileCache>,
    /// M63: the mtime-keyed parse cache for the registry-configured
    /// `JetBrains`/Sublime state files.
    project_cache: Mutex<ProjectFilesCache>,
}

impl WindowDiscovery {
    /// An engine over the platform handles with the default 250 ms AX bound
    /// (M60 A3) and the real user home.
    #[must_use]
    pub fn new(handles: &PlatformHandles) -> Self {
        Self::with_ax_timeout(handles, DEFAULT_AX_TIMEOUT)
    }

    /// An engine with an explicit AX bound (tests shrink it so the A3
    /// timeout path stays fast and deterministic).
    #[must_use]
    pub fn with_ax_timeout(handles: &PlatformHandles, ax_timeout: Duration) -> Self {
        Self {
            home: dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
            processes: Arc::clone(&handles.processes),
            ax: Arc::clone(&handles.ax),
            windows: Arc::clone(&handles.windows),
            permissions: Arc::clone(&handles.permissions),
            ax_timeout,
            workspace_cache: Mutex::new(WorkspaceFileCache::new()),
            project_cache: Mutex::new(ProjectFilesCache::new()),
        }
    }

    /// Overrides the home directory the storage-file strategy scans (tests
    /// point this at a temp dir).
    pub fn set_home(&mut self, home: PathBuf) {
        self.home = home;
    }

    /// Runs every eligible strategy in privilege order and assembles the
    /// report. `repos_root` bounds both the storage-file parser (paths
    /// strictly inside it) and the title→repository matching.
    #[must_use]
    pub fn discover(&self, repos_root: &Path, favorite: &str) -> DiscoveryReport {
        let mut report = DiscoveryReport::default();
        let mut seen: BTreeSet<PathBuf> = BTreeSet::new();

        // Strategy 1 — editor state files (no TCC permission). The
        // mtime caches (M62 A3, M63) keep an unchanged editor state at
        // stat-only cost; the VS Code family fills `windows` (High) and
        // `report.remote` (M62 T1) from `storage.json`, the M63 editors
        // from their registry-configured project state.
        if let Some((paths, remote)) = self.storage_file_windows(repos_root, favorite) {
            for path in paths {
                if seen.insert(path.clone()) {
                    report.windows.push(DiscoveredWindow {
                        repo_path: path,
                        title: "workspace storage".to_string(),
                        source: WindowSource::WorkspaceFiles,
                        confidence: WindowConfidence::High,
                    });
                }
            }
            for session in remote {
                if !report.remote.contains(&session) {
                    report.remote.push(session);
                }
            }
        }
        if let Some(matches) = self.project_state_windows(repos_root, favorite) {
            for (path, confidence) in matches {
                if seen.insert(path.clone()) {
                    report.windows.push(DiscoveredWindow {
                        repo_path: path,
                        title: "editor project state".to_string(),
                        source: WindowSource::ProjectFiles,
                        confidence,
                    });
                }
            }
        }

        let spec = resolve_editor_spec(favorite);
        let pids = if spec.bundle_id.is_empty() {
            Vec::new()
        } else {
            self.processes.running_pids_for_bundle(spec.bundle_id)
        };

        // Strategy 2 — Accessibility window titles (M60 T2: bounded).
        match self.permissions.state(PermissionKind::Accessibility) {
            PermissionState::Granted if !pids.is_empty() => match self.bounded_ax_titles(&pids) {
                Some(titles) => {
                    for (title, path) in Self::match_titles(repos_root, &titles) {
                        if seen.insert(path.clone()) {
                            report.windows.push(DiscoveredWindow {
                                repo_path: path,
                                title,
                                source: WindowSource::Accessibility,
                                confidence: WindowConfidence::Medium,
                            });
                        }
                    }
                }
                None => report.skipped.push(SkippedSource {
                    source: WindowSource::Accessibility,
                    reason: SkipReason::ProbeTimeout {
                        after_ms: u64::try_from(self.ax_timeout.as_millis()).unwrap_or(u64::MAX),
                    },
                }),
            },
            PermissionState::Granted => report.skipped.push(SkippedSource {
                source: WindowSource::Accessibility,
                reason: SkipReason::EditorNotRunning,
            }),
            PermissionState::Denied => report.skipped.push(SkippedSource {
                source: WindowSource::Accessibility,
                reason: SkipReason::PermissionDenied(PermissionKind::Accessibility),
            }),
            PermissionState::Unknown => report.skipped.push(SkippedSource {
                source: WindowSource::Accessibility,
                reason: SkipReason::PermissionUnknown(PermissionKind::Accessibility),
            }),
        }

        // Strategies 3 + 4 — CoreGraphics on-screen and all (M60 T2/A2).
        // `kCGWindowName` requires Screen Recording, so both strategies are
        // gated on the same probe answer (INV-15: unknown skips honestly).
        let cg_skip = match self.permissions.state(PermissionKind::ScreenRecording) {
            PermissionState::Granted => None,
            PermissionState::Denied => Some(SkipReason::PermissionDenied(
                PermissionKind::ScreenRecording,
            )),
            PermissionState::Unknown => Some(SkipReason::PermissionUnknown(
                PermissionKind::ScreenRecording,
            )),
        };
        if let Some(reason) = cg_skip {
            report.skipped.push(SkippedSource {
                source: WindowSource::CoreGraphicsOnScreen,
                reason: reason.clone(),
            });
            report.skipped.push(SkippedSource {
                source: WindowSource::CoreGraphicsAll,
                reason,
            });
        } else {
            let all = self.windows.capture_all_window_stack();
            let (on_screen, off_screen): (Vec<CgWindow>, Vec<CgWindow>) =
                all.into_iter().partition(|window| window.on_screen);
            for (source, confidence, list) in [
                (
                    WindowSource::CoreGraphicsOnScreen,
                    WindowConfidence::Low,
                    on_screen,
                ),
                (
                    WindowSource::CoreGraphicsAll,
                    WindowConfidence::Low,
                    off_screen,
                ),
            ] {
                let titles: Vec<String> = list.into_iter().map(|w| w.title).collect();
                for (title, path) in Self::match_titles(repos_root, &titles) {
                    if seen.insert(path.clone()) {
                        report.windows.push(DiscoveredWindow {
                            repo_path: path,
                            title,
                            source,
                            confidence,
                        });
                    }
                }
            }
        }

        report
    }

    /// VS Code-family storage scan for the favorite editor, both the macOS
    /// and the XDG layout; `None` when the editor is not in the storage
    /// family (the strategy then reports nothing, it is not skipped). The
    /// parse rides the M62 mtime cache: local repos plus remote sessions.
    fn storage_file_windows(
        &self,
        repos_root: &Path,
        favorite: &str,
    ) -> Option<(Vec<PathBuf>, Vec<RemoteWorkspace>)> {
        let spec = resolve_editor_spec(favorite);
        let app_folder = match spec.id {
            "cursor" => "Cursor",
            "vscode" => "Code",
            "vscode-insiders" => "Code - Insiders",
            "windsurf" => "Windsurf",
            "vscodium" => "VSCodium",
            _ => return None,
        };
        for base in [
            self.home.join("Library/Application Support"),
            self.home.join(".config"),
        ] {
            let storage_path = base
                .join(app_folder)
                .join("User/globalStorage/storage.json");
            if !storage_path.exists() {
                continue;
            }
            // Lock scope: the parse itself is pure, so the mutex only guards
            // the cache mutation (INV-01: no blocking work is *held* across
            // it — the cache is the debounce for repeated refreshes).
            let mut cache = self
                .workspace_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mapping = cache.mapping_for(&storage_path, repos_root);
            return Some((mapping.local, mapping.remote));
        }
        Some((Vec::new(), Vec::new()))
    }

    /// Registry-configured project-state discovery for the editors beyond
    /// the VS Code family (M63 T1, `docs/milestones/M63.md`): `JetBrains`
    /// `recentProjects.xml` parses and Sublime session parses per vendor
    /// root (both the macOS and XDG layouts), plus the repo-local
    /// project-marker scan — every recipe comes from the editor's
    /// `projectDiscovery` registry entry (A2: no editor-specific arms
    /// here). Returns `None` when the favorite declares no plan (the VS
    /// Code family rides [`Self::storage_file_windows`]); an empty list
    /// means the plan ran and found nothing.
    fn project_state_windows(
        &self,
        repos_root: &Path,
        favorite: &str,
    ) -> Option<Vec<(PathBuf, WindowConfidence)>> {
        let spec = resolve_editor_spec(favorite);
        let plan = crate::platform_registry::editor_project_discovery(spec.id)?;
        let mut out: Vec<(PathBuf, WindowConfidence)> = Vec::new();
        let bases = [
            self.home.join("Library/Application Support"),
            self.home.join(".config"),
        ];
        match plan.kind {
            // JetBrains/Android Studio: `options/recentProjects.xml` under
            // every product directory of the vendor roots. Only entries the
            // IDE itself flags `opened="true"` become windows — the legacy
            // recents list never masquerades as live state (INV-15).
            "jetbrains-xml" => {
                for base in &bases {
                    for root in plan.roots {
                        let vendor = base.join(root);
                        let Ok(products) = std::fs::read_dir(&vendor) else {
                            continue;
                        };
                        let mut dirs: Vec<PathBuf> = products
                            .flatten()
                            .map(|entry| entry.path())
                            .filter(|path| path.is_dir())
                            .filter(|path| {
                                path.file_name().is_some_and(|name| {
                                    let name = name.to_string_lossy();
                                    plan.products.iter().any(|prefix| name.starts_with(prefix))
                                })
                            })
                            .collect();
                        dirs.sort();
                        for dir in dirs {
                            let file = dir.join("options").join("recentProjects.xml");
                            let mut cache = self
                                .project_cache
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            for project in cache.recent_projects_for(&file, &self.home) {
                                if project.opened && in_repos_root(&project.path, repos_root) {
                                    out.push((project.path, WindowConfidence::High));
                                }
                            }
                        }
                    }
                }
            }
            // Sublime Text: the session documents under `Local/` name the
            // project files of the open windows. A `.sublime-workspace` /
            // `.sublime-project` reference names a file *inside* the
            // project directory, so the discovered repo is its parent.
            "sublime-session" => {
                for base in &bases {
                    for root in plan.roots {
                        let local = base.join(root).join("Local");
                        for session in [
                            "Session.sublime_session",
                            "Auto Save Session.sublime_session",
                        ] {
                            let file = local.join(session);
                            let mut cache = self
                                .project_cache
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            for path in cache.session_workspaces_for(&file, &self.home) {
                                let dir = if path.extension().is_some_and(|ext| {
                                    ext == "sublime-workspace" || ext == "sublime-project"
                                }) {
                                    path.parent().map(Path::to_path_buf)
                                } else {
                                    Some(path.clone())
                                };
                                if let Some(dir) = dir
                                    && in_repos_root(&dir, repos_root)
                                {
                                    out.push((dir, WindowConfidence::High));
                                }
                            }
                        }
                    }
                }
            }
            // Xcode / Nova: the project files themselves mark recently used
            // repos — presence, not liveness, so the honest confidence is
            // Medium (INV-15).
            "project-markers" => {
                for path in crate::project_files::scan_project_markers(repos_root, plan.markers) {
                    out.push((path, WindowConfidence::Medium));
                }
            }
            _ => {}
        }
        Some(out)
    }

    /// Runs the AX sweep for `pids` behind the engine bound (M60 A3): the
    /// probe thread's answer arrives over a channel that is polled with
    /// `recv_timeout`, so a wedged probe costs at most the bound. The thread
    /// is detached — it can finish later against a drop-safe channel.
    fn bounded_ax_titles(&self, pids: &[i32]) -> Option<Vec<String>> {
        let ax = Arc::clone(&self.ax);
        let (sender, receiver) = mpsc::channel();
        let owned = pids.to_vec();
        thread::spawn(move || {
            let mut titles = Vec::new();
            for pid in owned {
                titles.extend(ax.all_window_titles(pid));
            }
            // A send failure only means the discovery call already timed out
            // and dropped its receiver — the probe result is discarded.
            let _ = sender.send(titles);
        });
        receiver.recv_timeout(self.ax_timeout).ok()
    }

    /// Maps window titles to repositories under `repos_root`: a title
    /// matches when it contains the repository's directory name
    /// (case-insensitive), mirroring the macOS scanner's rule.
    fn match_titles(repos_root: &Path, titles: &[String]) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(repos_root) else {
            return out;
        };
        let repos: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && path.join(".git").exists())
            .collect();
        for title in titles {
            let title_low = title.to_lowercase();
            for repo in &repos {
                let Some(name) = repo.file_name().map(|n| n.to_string_lossy().to_lowercase())
                else {
                    continue;
                };
                if !name.is_empty() && title_low.contains(&name) {
                    out.push((title.clone(), repo.clone()));
                }
            }
        }
        out
    }
}

/// Whether `path` is a declared project strictly inside `repos_root` (the
/// M62 storage parser's containment rule — the repos root itself never
/// counts).
fn in_repos_root(path: &Path, repos_root: &Path) -> bool {
    path.starts_with(repos_root) && path != repos_root
}
