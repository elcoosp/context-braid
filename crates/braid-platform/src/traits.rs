//! Capability-sized platform traits (`docs/milestones/M2.md` T1) and the
//! handle bundle the daemon injects into its state via `Arc<dyn …>`.
//!
//! The traits are deliberately small so tests can script one capability
//! without faking the rest (deterministic fakes in [`crate::fake`]; the
//! Apple-framework implementation in `crate::macos_impl`).

use braid_model::WindowBounds;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::notify::{AlertKind, NotificationPayload};
use crate::occlusion::ScreenWindowRect;
use crate::permissions::{PermissionKind, PermissionState};
use crate::window_discovery::CgWindow;

/// Monotonic wall clock in epoch milliseconds (INV-01: no sleeps in tests).
pub trait Clock: Send + Sync {
    /// Current epoch milliseconds.
    fn now_millis(&self) -> u64;

    /// The machine's local UTC offset in seconds (the M193 reset-time
    /// seam: banners name local wall times). Defaults to UTC (`0`) —
    /// a platform whose locale data is unavailable answers `0` honestly
    /// rather than guessing.
    fn utc_offset_seconds(&self) -> i64 {
        0
    }
}

/// Plays the alert sound associated with an agent alert (M114 T1:
/// `docs/milestones/M114.md`). The sound is the daemon-stamped
/// [`NotificationSound`] — the per-kind config choice, not a platform
/// default — so every transport plays exactly what the config chose.
pub trait SoundPlayer: Send + Sync {
    /// Plays `sound` for `kind` (best effort, never blocks long). A
    /// [`NotificationSound::Silent`] choice never plays; the macOS
    /// implementation stays silent because the banner itself carries the
    /// stamped sound (M0 H-046: one sound path).
    fn play_alert_sound(&self, kind: AlertKind, sound: &crate::sound::NotificationSound);
}

/// Delivers agent notifications through the platform notification centre.
pub trait Notifier: Send + Sync {
    /// Delivers (or records, on the fake) one agent alert.
    fn notify(&self, payload: &NotificationPayload);

    /// M115 T1 (`docs/milestones/M115.md`): withdraws delivered
    /// notifications by their stable identifier — the transport-side half
    /// of `removeDeliveredNotifications` (A1: focus, resume, mute and
    /// session end clear banners). Every transport decides its own honest
    /// behaviour: the app channel publishes the withdrawal push, the fake
    /// records it (the T3 sequences), and the one-shot helper transport
    /// logs it — a post-and-exit process cannot remove banners, so the
    /// subscribed app owns the removal there (INV-15: no silent pretend).
    fn withdraw(&self, withdrawal: &crate::notify::NotificationWithdrawal);
}

/// Accessibility (AX) probing of running applications.
pub trait AxProbe: Send + Sync {
    /// Reads the focused window title of the app owning `pid`.
    fn focused_window_title(&self, pid: i32) -> Option<String>;

    /// Reads every AX window title of the app owning `pid`.
    fn all_window_titles(&self, pid: i32) -> Vec<String>;

    /// Whether the process currently holds Accessibility permission.
    fn accessibility_granted(&self) -> bool;
}

/// Honest tri-state permission answers for the TCC-gated capabilities
/// (M60 T1): the macOS probe answers `AXIsProcessTrusted` and
/// `CGPreflightScreenCaptureAccess`; the fake scripts any combination. A
/// probe that cannot answer reports [`PermissionState::Unknown`] — never a
/// guess (INV-15).
pub trait PermissionProbe: Send + Sync {
    /// The current state of `kind`.
    fn state(&self, kind: PermissionKind) -> PermissionState;
}

/// One process as reported by a [`ProcessTable`] sweep (`docs/milestones/M53.md`
/// T1). `args` is observed for transient signature matching only — the
/// milestone's privacy bar (M53 A2) forbids persisting process arguments, so
/// every consumer must treat this field as short-lived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSample {
    /// Process id.
    pub pid: u32,
    /// Parent process id.
    pub ppid: u32,
    /// Real user id of the process owner (M53 T3: other users are ignored).
    pub uid: u32,
    /// Best-effort executable path.
    pub exe_path: Option<PathBuf>,
    /// Observed argv — transient, never persisted (M53 A2).
    pub args: Vec<String>,
    /// Working directory of the process.
    pub cwd: Option<PathBuf>,
    /// Controlling terminal (`/dev/pts/N`, `/dev/tty…`), when one exists.
    pub tty: Option<String>,
}

impl ProcessSample {
    /// Lowercased executable basename used for signature matching
    /// (`/usr/local/bin/Claude` → `claude`).
    #[must_use]
    pub fn exe_name(&self) -> Option<String> {
        self.exe_path
            .as_ref()?
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    }
}

/// Process lookup for application bundles plus the M53 full-table sweep.
pub trait ProcessTable: Send + Sync {
    /// All running PIDs matching `bundle_id`.
    fn running_pids_for_bundle(&self, bundle_id: &str) -> Vec<i32>;

    /// PID of the first running app matching `bundle_id`.
    fn find_running_app_pid(&self, bundle_id: &str) -> Option<i32>;

    /// One low-overhead sweep of the whole process table (`docs/milestones/M53.md`
    /// T1): pid, parent, owner uid, executable path, transient argv, cwd and
    /// controlling tty. Pollers keep the interval adaptive (M53 T4) and never
    /// persist `args` (M53 A2).
    fn snapshot(&self) -> Vec<ProcessSample>;
}

/// One favorite-editor window with its Accessibility title (M58 T3,
/// `docs/milestones/M58.md`): the fallback agent-signal source when no
/// companion extension reports. `title` is empty on platforms that do not
/// plumb titles for the listing (the heuristics skip empty titles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorWindowDetails {
    /// The repository path the window shows.
    pub repo_path: std::path::PathBuf,
    /// The window title, when the platform can read one.
    pub title: String,
}

/// Window enumeration and occlusion checks.
pub trait WindowSystem: Send + Sync {
    /// Captures the on-screen layer-0 window stack, front to back.
    fn capture_onscreen_window_stack(&self) -> Vec<ScreenWindowRect>;

    /// Captures the full layer-0 window list — minimized and other-Space
    /// windows included (`kCGWindowListOptionAll` on macOS; M60 T3's typed
    /// wrapper, and the M60 A2 discovery source).
    fn capture_all_window_stack(&self) -> Vec<CgWindow>;

    /// Whether the browser window described by `bounds` is visible enough to
    /// skip a notification (the daemon suppresses alerts for visible tabs).
    fn is_window_unobstructed_on_screen(&self, browser: &str, bounds: Option<WindowBounds>)
    -> bool;

    /// `(owner app, window title)` of the topmost user window.
    fn frontmost_app_and_window(&self) -> (String, String);

    /// Repository paths currently open in the favorite editor.
    fn list_editor_windows(&self, repos_root: &Path, favorite: &str) -> Vec<PathBuf>;

    /// The favorite editor's open windows with their titles (M58 T3) — the
    /// title heuristics' source. The default maps over
    /// [`WindowSystem::list_editor_windows`] with empty titles: platforms
    /// without title plumbing keep the old shape and the fallback
    /// heuristics honestly stay idle.
    fn editor_window_details(&self, repos_root: &Path, favorite: &str) -> Vec<EditorWindowDetails> {
        self.list_editor_windows(repos_root, favorite)
            .into_iter()
            .map(|repo_path| EditorWindowDetails {
                repo_path,
                title: String::new(),
            })
            .collect()
    }
}

/// App activation and opening (browsers, editors, terminals, deep links).
pub trait AppActivator: Send + Sync {
    /// Activates the browser application by its well-known bundle id.
    fn activate_browser_app(&self, browser: &str);

    /// Activates the favorite editor and raises the window showing
    /// `repo_name`.
    fn focus_specific_editor_window(&self, favorite: &str, repo_name: &str);

    /// Opens `repo_path` in the favorite editor.
    ///
    /// # Errors
    ///
    /// Returns an error when the editor cannot be launched.
    fn open_in_favorite_editor(&self, favorite: &str, repo_path: &Path) -> anyhow::Result<()>;

    /// Executes a user-defined editor's launch argv (M59 T3): `argv[0]` is
    /// spawned directly with the remaining arguments — `{path}` already
    /// substituted by the caller — never through a shell.
    ///
    /// # Errors
    ///
    /// Returns an error when the program cannot be launched or exits
    /// non-zero.
    fn open_editor_command(&self, argv: &[String], repo_path: &Path) -> anyhow::Result<()>;

    /// Opens `repo_path` in the platform terminal (detached).
    fn open_in_terminal(&self, repo_path: &str);

    /// Captures the stdout of one terminal-tool query (M57 T1/T2,
    /// `docs/milestones/M57.md`: `kitty @ ls`, `wezterm cli list`,
    /// `tmux list-panes`). The argv is produced by the
    /// `braid_platform::terminal` plan builders only — the platform never
    /// accepts caller-shaped commands. The spawn is bounded and blocking;
    /// the effects executor runs it off the actor loop (INV-01).
    ///
    /// # Errors
    ///
    /// Returns an error when the tool cannot be spawned or exits non-zero.
    fn capture_terminal_query(&self, argv: &[String]) -> anyhow::Result<String>;

    /// Spawns one terminal focus/open argv and waits for the tool to exit
    /// (M57 T1: the osascript / kitty / wezterm / tmux / zellij raises are
    /// fast CLI calls, spawned directly — never through a shell).
    ///
    /// # Errors
    ///
    /// Returns an error when the program cannot be spawned or exits
    /// non-zero.
    fn focus_terminal_session(&self, argv: &[String]) -> anyhow::Result<()>;
}

/// Installed-application lookup (M47 T1 / M59 T1, `docs/milestones/M47.md`):
/// answers "is this app present on this machine" without launching anything.
/// The macOS implementation resolves bundle ids through `LaunchServices`
/// (`NSWorkspace::URLForApplicationWithBundleIdentifier`); the deterministic
/// fake scripts the answer so installer and doctor tests stay off-macOS.
pub trait AppInstallationProbe: Send + Sync {
    /// The subset of `bundle_ids` that resolves to an installed application,
    /// in candidate order (duplicates never repeat).
    fn installed_apps(&self, bundle_ids: &[&str]) -> Vec<String>;

    /// The subset of `names` found as executables on the launch search path
    /// (M59 T1: `PATH` plus the fixed macOS application bins), in candidate
    /// order (duplicates never repeat).
    fn executables_on_path(&self, names: &[&str]) -> Vec<String>;
}

/// Kind of a filesystem change reported by [`FsWatcher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsEventKind {
    Created,
    Modified,
    Removed,
}

/// One filesystem change reported by [`FsWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEvent {
    pub path: PathBuf,
    pub kind: FsEventKind,
}

/// Handle to a subscription created by [`FsWatcher::watch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherHandle {
    id: u64,
}

impl WatcherHandle {
    #[must_use]
    pub(crate) fn new(id: u64) -> Self {
        Self { id }
    }

    #[must_use]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
}

/// Filesystem event subscription (FSEvents-backed macOS implementation lands
/// with the watching git engine, `docs/milestones/M67.md`).
pub trait FsWatcher: Send + Sync {
    /// Subscribes to change events for `path`.
    ///
    /// # Errors
    ///
    /// Returns an error when the platform cannot watch the path.
    fn watch(&self, path: &Path) -> anyhow::Result<WatcherHandle>;

    /// Drains all events recorded for `handle` since the previous call.
    fn take_events(&self, handle: &WatcherHandle) -> Vec<FsEvent>;
}

/// The injected platform capability set held by the daemon state
/// (`Arc<dyn …>` per `docs/milestones/M2.md` T1).
#[derive(Clone)]
pub struct PlatformHandles {
    pub windows: Arc<dyn WindowSystem>,
    pub activator: Arc<dyn AppActivator>,
    pub ax: Arc<dyn AxProbe>,
    pub notifier: Arc<dyn Notifier>,
    pub sound: Arc<dyn SoundPlayer>,
    pub processes: Arc<dyn ProcessTable>,
    pub fs_watcher: Arc<dyn FsWatcher>,
    pub clock: Arc<dyn Clock>,
    /// Installed-application lookup (M47 T1): which registry browsers and
    /// editors are present on this machine.
    pub apps: Arc<dyn AppInstallationProbe>,
    /// Honest tri-state TCC permission answers (M60 T1).
    pub permissions: Arc<dyn PermissionProbe>,
}
