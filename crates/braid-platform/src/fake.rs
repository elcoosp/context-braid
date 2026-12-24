//! Deterministic in-memory [`FakePlatform`] (`docs/milestones/M2.md` T2):
//! scriptable windows, apps, permission states, recorded notifications and a
//! controllable clock, so daemon logic is testable off-macOS without sleeps.

use crate::geometry::{DisplayInfo, DisplayTopology};
use crate::notify::{AlertKind, NotificationPayload};
use crate::occlusion::{ScreenWindowRect, decide_suppression};
use crate::permissions::{PermissionKind, PermissionState};
use crate::traits::{
    AppInstallationProbe, AxProbe, Clock, EditorWindowDetails, FsEvent, FsWatcher, Notifier,
    PermissionProbe, PlatformHandles, ProcessSample, ProcessTable, SoundPlayer, WatcherHandle,
    WindowSystem,
};
use crate::window_discovery::CgWindow;
use anyhow::Result;
use braid_model::WindowBounds;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The full fake capability bundle; every field is an individually scriptable
/// fake behind an `Arc`.
pub struct FakePlatform {
    pub windows: Arc<FakeWindowSystem>,
    pub activator: Arc<FakeAppActivator>,
    pub ax: Arc<FakeAxProbe>,
    pub notifier: Arc<FakeNotifier>,
    pub sound: Arc<FakeSoundPlayer>,
    pub processes: Arc<FakeProcessTable>,
    pub fs_watcher: Arc<FakeFsWatcher>,
    pub clock: Arc<FakeClock>,
    pub apps: Arc<FakeAppInstallation>,
    pub permissions: Arc<FakePermissionProbe>,
}

impl FakePlatform {
    /// Creates a fresh, fully quiescent fake platform.
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: Arc::new(FakeWindowSystem::default()),
            activator: Arc::new(FakeAppActivator::default()),
            ax: Arc::new(FakeAxProbe::default()),
            notifier: Arc::new(FakeNotifier::default()),
            sound: Arc::new(FakeSoundPlayer::default()),
            processes: Arc::new(FakeProcessTable::default()),
            fs_watcher: Arc::new(FakeFsWatcher::default()),
            clock: Arc::new(FakeClock::default()),
            apps: Arc::new(FakeAppInstallation::default()),
            permissions: Arc::new(FakePermissionProbe::default()),
        }
    }

    /// Returns the trait-object bundle for injection into daemon state.
    #[must_use]
    pub fn handles(&self) -> PlatformHandles {
        PlatformHandles {
            windows: self.windows.clone(),
            activator: self.activator.clone(),
            ax: self.ax.clone(),
            notifier: self.notifier.clone(),
            sound: self.sound.clone(),
            processes: self.processes.clone(),
            fs_watcher: self.fs_watcher.clone(),
            clock: self.clock.clone(),
            apps: self.apps.clone(),
            permissions: self.permissions.clone(),
        }
    }
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

pub use crate::fake_activator::FakeAppActivator;

/// Scriptable window stack + frontmost app + editor windows + display
/// topology (M65 T2). Occlusion answers run through the same pure math as
/// the macOS capture, so the fake exercises the real policy code.
#[derive(Default)]
pub struct FakeWindowSystem {
    stack: Mutex<Vec<ScreenWindowRect>>,
    frontmost: Mutex<(String, String)>,
    editor_windows: Mutex<Vec<EditorWindowDetails>>,
    all_windows: Mutex<Vec<CgWindow>>,
    displays: Mutex<Vec<DisplayInfo>>,
}

impl FakeWindowSystem {
    /// Replaces the scripted on-screen window stack (front to back).
    pub fn set_onscreen_stack(&self, stack: Vec<ScreenWindowRect>) {
        if let Ok(mut guard) = self.stack.lock() {
            *guard = stack;
        }
    }

    /// Replaces the scripted display topology (M65 T2: Retina, negative
    /// origins, mixed scale). Empty stays the honest "unknown" default.
    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        if let Ok(mut guard) = self.displays.lock() {
            *guard = displays;
        }
    }

    /// The scripted topology as an owned [`DisplayTopology`].
    #[must_use]
    pub fn topology(&self) -> DisplayTopology {
        DisplayTopology::new(match self.displays.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        })
    }

    /// Replaces the scripted full window list (M60 A2: minimized and
    /// other-Space windows, `on_screen: false`).
    pub fn set_all_windows(&self, windows: Vec<CgWindow>) {
        if let Ok(mut guard) = self.all_windows.lock() {
            *guard = windows;
        }
    }

    /// Replaces the scripted `(owner, window title)` frontmost answer.
    pub fn set_frontmost(&self, owner: &str, window_title: &str) {
        if let Ok(mut guard) = self.frontmost.lock() {
            *guard = (owner.to_string(), window_title.to_string());
        }
    }

    /// Replaces the scripted editor-open repository list (titles empty —
    /// the M58 T3 heuristics honestly stay idle without one).
    pub fn set_editor_windows(&self, paths: Vec<PathBuf>) {
        self.set_editor_window_details(
            paths
                .into_iter()
                .map(|repo_path| EditorWindowDetails {
                    repo_path,
                    title: String::new(),
                })
                .collect(),
        );
    }

    /// Replaces the scripted editor windows with titles (M58 T3: the
    /// Accessibility-title fallback signal source).
    pub fn set_editor_window_details(&self, details: Vec<EditorWindowDetails>) {
        if let Ok(mut guard) = self.editor_windows.lock() {
            *guard = details;
        }
    }
}

impl WindowSystem for FakeWindowSystem {
    fn capture_onscreen_window_stack(&self) -> Vec<ScreenWindowRect> {
        match self.stack.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    fn capture_all_window_stack(&self) -> Vec<CgWindow> {
        match self.all_windows.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    fn is_window_unobstructed_on_screen(
        &self,
        browser: &str,
        bounds: Option<WindowBounds>,
    ) -> bool {
        let stack = self.capture_onscreen_window_stack();
        decide_suppression(&stack, &self.topology(), browser, bounds).visible_enough
    }

    fn frontmost_app_and_window(&self) -> (String, String) {
        match self.frontmost.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => (String::new(), String::new()),
        }
    }

    fn list_editor_windows(&self, repos_root: &Path, favorite: &str) -> Vec<PathBuf> {
        self.editor_window_details(repos_root, favorite)
            .into_iter()
            .map(|details| details.repo_path)
            .collect()
    }

    fn editor_window_details(
        &self,
        _repos_root: &Path,
        _favorite: &str,
    ) -> Vec<EditorWindowDetails> {
        match self.editor_windows.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }
}

/// Scriptable Accessibility state (M2 A3: "Accessibility revoked" simulation);
/// granted unless revoked, mirroring a healthy developer machine.
pub struct FakeAxProbe {
    granted: AtomicBool,
    titles_by_pid: Mutex<HashMap<i32, Vec<String>>>,
    focused_by_pid: Mutex<HashMap<i32, String>>,
    /// Scripted AX call latency in milliseconds — simulates a wedged
    /// Accessibility probe for the M60 A3 bounded-call test.
    delay_millis: AtomicU64,
}

impl Default for FakeAxProbe {
    fn default() -> Self {
        Self {
            granted: AtomicBool::new(true),
            titles_by_pid: Mutex::new(HashMap::new()),
            focused_by_pid: Mutex::new(HashMap::new()),
            delay_millis: AtomicU64::new(0),
        }
    }
}

impl FakeAxProbe {
    /// Revokes Accessibility: title probing degrades to empty answers.
    pub fn revoke_accessibility(&self) {
        self.granted.store(false, Ordering::SeqCst);
    }

    /// Grants Accessibility (the default).
    pub fn grant_accessibility(&self) {
        self.granted.store(true, Ordering::SeqCst);
    }

    /// Scripts the AX window titles for `pid`.
    pub fn set_window_titles(&self, pid: i32, titles: Vec<String>) {
        if let Ok(mut guard) = self.titles_by_pid.lock() {
            guard.insert(pid, titles);
        }
    }

    /// Scripts the focused window title for `pid`.
    pub fn set_focused_window_title(&self, pid: i32, title: &str) {
        if let Ok(mut guard) = self.focused_by_pid.lock() {
            guard.insert(pid, title.to_string());
        }
    }

    /// Scripts a per-call latency for every AX read (M60 A3: the bounded
    /// probe path must fall through when this exceeds the engine bound).
    pub fn set_delay_millis(&self, millis: u64) {
        self.delay_millis.store(millis, Ordering::SeqCst);
    }

    fn apply_delay(&self) {
        let millis = self.delay_millis.load(Ordering::SeqCst);
        if millis > 0 {
            thread::sleep(Duration::from_millis(millis));
        }
    }
}

impl AxProbe for FakeAxProbe {
    fn focused_window_title(&self, pid: i32) -> Option<String> {
        if !self.accessibility_granted() {
            return None;
        }
        self.apply_delay();
        self.focused_by_pid
            .lock()
            .ok()
            .and_then(|g| g.get(&pid).cloned())
    }

    fn all_window_titles(&self, pid: i32) -> Vec<String> {
        if !self.accessibility_granted() {
            return Vec::new();
        }
        self.apply_delay();
        self.titles_by_pid
            .lock()
            .ok()
            .and_then(|g| g.get(&pid).cloned())
            .unwrap_or_default()
    }

    fn accessibility_granted(&self) -> bool {
        self.granted.load(Ordering::SeqCst)
    }
}

/// Scriptable tri-state permission answers (M60 T1): every kind defaults to
/// `Unknown` so a test that forgets to script a permission observes the
/// honest skip, never a silent grant.
#[derive(Default)]
pub struct FakePermissionProbe {
    states: Mutex<HashMap<PermissionKind, PermissionState>>,
}

impl FakePermissionProbe {
    /// Replaces the scripted state for `kind`.
    pub fn set_state(&self, kind: PermissionKind, state: PermissionState) {
        if let Ok(mut guard) = self.states.lock() {
            guard.insert(kind, state);
        }
    }
}

impl PermissionProbe for FakePermissionProbe {
    fn state(&self, kind: PermissionKind) -> PermissionState {
        match self.states.lock() {
            Ok(guard) => guard
                .get(&kind)
                .copied()
                .unwrap_or(PermissionState::Unknown),
            Err(_) => PermissionState::Unknown,
        }
    }
}

/// Records delivered payloads; `denied` simulates revoked notification
/// authorization (M2 A3: "notification denied" simulation). M115 T3
/// (`docs/milestones/M115.md`): withdrawals and the interleaved
/// add/update/remove sequence are recorded too, so deterministic tests
/// assert the lifecycle order, not just the final set.
#[derive(Default)]
pub struct FakeNotifier {
    delivered: Mutex<Vec<NotificationPayload>>,
    denied: AtomicBool,
    /// M115 T3: the withdrawals the fake received (latest last).
    withdrawals: Mutex<Vec<crate::notify::NotificationWithdrawal>>,
    /// M115 T3: the interleaved lifecycle sequence (delivered/withdrawn).
    ops: Mutex<Vec<crate::notify::LifecycleOp>>,
}

impl FakeNotifier {
    /// Payloads delivered so far (denied ones are never recorded).
    #[must_use]
    pub fn recorded(&self) -> Vec<NotificationPayload> {
        match self.delivered.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// Denies (or re-grants) notification authorization.
    pub fn set_denied(&self, denied: bool) {
        self.denied.store(denied, Ordering::SeqCst);
    }

    /// Drains every recorded payload (bench/utility helper).
    pub fn clear(&self) {
        if let Ok(mut guard) = self.delivered.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.withdrawals.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.ops.lock() {
            guard.clear();
        }
    }

    /// M115 T3: the withdrawals recorded so far (latest last).
    #[must_use]
    pub fn withdrawn(&self) -> Vec<crate::notify::NotificationWithdrawal> {
        match self.withdrawals.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// M115 T3: the interleaved add/update/remove sequence, oldest first.
    #[must_use]
    pub fn lifecycle_ops(&self) -> Vec<crate::notify::LifecycleOp> {
        match self.ops.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }
}

impl Notifier for FakeNotifier {
    fn notify(&self, payload: &NotificationPayload) {
        if self.denied.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut guard) = self.delivered.lock() {
            guard.push(payload.clone());
        }
        if let Ok(mut guard) = self.ops.lock() {
            guard.push(crate::notify::LifecycleOp::Delivered(Box::new(
                payload.clone(),
            )));
        }
    }

    fn withdraw(&self, withdrawal: &crate::notify::NotificationWithdrawal) {
        if let Ok(mut guard) = self.withdrawals.lock() {
            guard.push(withdrawal.clone());
        }
        if let Ok(mut guard) = self.ops.lock() {
            guard.push(crate::notify::LifecycleOp::Withdrawn(withdrawal.clone()));
        }
    }
}

/// Records played alert sounds — the kind and the daemon-stamped choice
/// (M114: the deterministic assertions read both).
#[derive(Default)]
pub struct FakeSoundPlayer {
    played: Mutex<Vec<(AlertKind, crate::sound::NotificationSound)>>,
}

impl FakeSoundPlayer {
    /// `(kind, sound)` pairs played so far.
    #[must_use]
    pub fn played(&self) -> Vec<(AlertKind, crate::sound::NotificationSound)> {
        match self.played.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }
}

impl SoundPlayer for FakeSoundPlayer {
    fn play_alert_sound(&self, kind: AlertKind, sound: &crate::sound::NotificationSound) {
        if let Ok(mut guard) = self.played.lock() {
            guard.push((kind, sound.clone()));
        }
    }
}

/// Scriptable bundle-id → PID table plus the M53 process-sample sweep.
#[derive(Default)]
pub struct FakeProcessTable {
    pids_by_bundle: Mutex<HashMap<String, Vec<i32>>>,
    samples: Mutex<Vec<ProcessSample>>,
    snapshot_calls: AtomicU64,
}

impl FakeProcessTable {
    /// Replaces the scripted PID table.
    pub fn set_pids(&self, bundle_id: &str, pids: Vec<i32>) {
        if let Ok(mut guard) = self.pids_by_bundle.lock() {
            guard.insert(bundle_id.to_string(), pids);
        }
    }

    /// Replaces the scripted process samples returned by
    /// [`ProcessTable::snapshot`] (M53 detector tests).
    pub fn set_samples(&self, samples: Vec<ProcessSample>) {
        if let Ok(mut guard) = self.samples.lock() {
            *guard = samples;
        }
    }

    /// Number of `snapshot` sweeps performed (adaptive-poll tests, benches).
    #[must_use]
    pub fn snapshot_calls(&self) -> u64 {
        self.snapshot_calls.load(Ordering::SeqCst)
    }
}

impl ProcessTable for FakeProcessTable {
    fn running_pids_for_bundle(&self, bundle_id: &str) -> Vec<i32> {
        match self.pids_by_bundle.lock() {
            Ok(guard) => guard.get(bundle_id).cloned().unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    fn find_running_app_pid(&self, bundle_id: &str) -> Option<i32> {
        self.running_pids_for_bundle(bundle_id).into_iter().next()
    }

    fn snapshot(&self) -> Vec<ProcessSample> {
        self.snapshot_calls.fetch_add(1, Ordering::SeqCst);
        match self.samples.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }
}

/// In-memory filesystem watcher: records subscriptions and lets tests push
/// synthetic [`FsEvent`]s.
#[derive(Default)]
pub struct FakeFsWatcher {
    next_id: AtomicU64,
    subscriptions: Mutex<HashMap<u64, PathBuf>>,
    events: Mutex<HashMap<u64, Vec<FsEvent>>>,
}

impl FakeFsWatcher {
    /// Paths currently subscribed.
    #[must_use]
    pub fn subscriptions(&self) -> Vec<PathBuf> {
        match self.subscriptions.lock() {
            Ok(guard) => guard.values().cloned().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Pushes a synthetic event to `handle`'s queue.
    pub fn push_event(&self, handle: &WatcherHandle, event: FsEvent) {
        if let Ok(mut guard) = self.events.lock()
            && let Some(queue) = guard.get_mut(&handle.id())
        {
            queue.push(event);
        }
    }
}

impl FsWatcher for FakeFsWatcher {
    fn watch(&self, path: &Path) -> Result<WatcherHandle> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut subs) = self.subscriptions.lock() {
            subs.insert(id, path.to_path_buf());
        }
        if let Ok(mut events) = self.events.lock() {
            events.insert(id, Vec::new());
        }
        Ok(WatcherHandle::new(id))
    }

    fn take_events(&self, handle: &WatcherHandle) -> Vec<FsEvent> {
        self.events
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&handle.id()))
            .unwrap_or_default()
    }
}

/// Scriptable installed-application table (M47 T1): the test's answer to
/// "which of these bundle ids / executables exist on this machine".
#[derive(Default)]
pub struct FakeAppInstallation {
    installed: Mutex<BTreeSet<String>>,
    on_path: Mutex<BTreeSet<String>>,
}

impl FakeAppInstallation {
    /// Replaces the scripted installed-application bundle-id set.
    pub fn set_installed(&self, bundle_ids: &[&str]) {
        if let Ok(mut guard) = self.installed.lock() {
            *guard = bundle_ids.iter().map(|id| (*id).to_string()).collect();
        }
    }

    /// Replaces the scripted executable basenames found on the search path.
    pub fn set_executables_on_path(&self, names: &[&str]) {
        if let Ok(mut guard) = self.on_path.lock() {
            *guard = names.iter().map(|name| (*name).to_string()).collect();
        }
    }
}

impl AppInstallationProbe for FakeAppInstallation {
    fn installed_apps(&self, bundle_ids: &[&str]) -> Vec<String> {
        match self.installed.lock() {
            Ok(guard) => bundle_ids
                .iter()
                .filter(|id| guard.contains(**id))
                .map(|id| (*id).to_string())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn executables_on_path(&self, names: &[&str]) -> Vec<String> {
        match self.on_path.lock() {
            Ok(guard) => names
                .iter()
                .filter(|name| guard.contains(**name))
                .map(|name| (*name).to_string())
                .collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// Controllable clock; starts at epoch 0 so tests are deterministic.
#[derive(Default)]
pub struct FakeClock {
    millis: AtomicU64,
}

impl FakeClock {
    /// Sets the current epoch milliseconds.
    pub fn set_millis(&self, millis: u64) {
        self.millis.store(millis, Ordering::SeqCst);
    }

    /// Advances the clock by `ms` milliseconds.
    pub fn advance(&self, ms: u64) {
        self.millis.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_millis(&self) -> u64 {
        self.millis.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::FsEventKind;

    #[test]
    fn fake_watcher_round_trips_subscriptions_and_events() -> anyhow::Result<()> {
        let watcher = FakeFsWatcher::default();
        let handle = watcher.watch(Path::new("/repos"))?;
        assert!(
            watcher.subscriptions().contains(&PathBuf::from("/repos")),
            "subscription must be recorded"
        );
        watcher.push_event(
            &handle,
            FsEvent {
                path: PathBuf::from("/repos/demo"),
                kind: FsEventKind::Created,
            },
        );
        assert_eq!(
            watcher.take_events(&handle),
            vec![FsEvent {
                path: PathBuf::from("/repos/demo"),
                kind: FsEventKind::Created,
            }]
        );
        assert_eq!(watcher.take_events(&handle).len(), 0);
        Ok(())
    }

    /// M115 T3 (`docs/milestones/M115.md`): "Tests with fake notifier
    /// verifying add/update/remove sequences" — the fake records the
    /// interleaved order the daemon drives, so the lifecycle tests pin the
    /// exact sequence (a re-delivery under the same stable identifier is
    /// the update-in-place shape, A2).
    #[test]
    fn fake_notifier_records_the_add_withdraw_sequence() {
        use crate::notify::{LifecycleOp, NotificationWithdrawal, WithdrawalReason};

        let notifier = FakeNotifier::default();
        let delivered_payload = crate::notify::NotificationPayload {
            identifier: "session|web|conv-1|2|needs_attention".to_string(),
            ..Default::default()
        };
        notifier.notify(&delivered_payload);
        let withdrawal = NotificationWithdrawal {
            identifiers: vec![delivered_payload.identifier.clone()],
            reason: WithdrawalReason::Focus,
        };
        notifier.withdraw(&withdrawal);
        notifier.notify(&delivered_payload);

        let ops = notifier.lifecycle_ops();
        assert_eq!(
            ops,
            vec![
                LifecycleOp::Delivered(Box::new(delivered_payload.clone())),
                LifecycleOp::Withdrawn(withdrawal.clone()),
                LifecycleOp::Delivered(Box::new(delivered_payload)),
            ],
            "the sequence is recorded in order (T3)"
        );
        assert_eq!(
            notifier.withdrawn(),
            vec![withdrawal],
            "the withdrawal carries its identifiers and reason"
        );
        // The legacy `recorded` view stays the delivery-only projection.
        assert_eq!(notifier.recorded().len(), 2);
        notifier.clear();
        assert!(notifier.recorded().is_empty() && notifier.lifecycle_ops().is_empty());
    }
}
