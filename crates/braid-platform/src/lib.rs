//! Platform services for `ContextBraid`: editor/workspace discovery, locale
//! selection, notification copy, occlusion math, the capability trait family
//! with a deterministic `FakePlatform`, and — on macOS — the `AppKit` /
//! `CoreGraphics` / Accessibility / `UNUserNotificationCenter` implementation.
//!
//! Created by the workspace restructure (`docs/milestones/M1.md`) from the
//! former 1,480-line `crates/braid/src/macos.rs`; the capability traits,
//! `FakePlatform` and `default_handles()` injection land with
//! `docs/milestones/M2.md`. Every Apple-framework dependency is gated behind
//! `cfg(target_os = "macos")` so the rest of the workspace builds and tests on
//! any OS.

rust_i18n::i18n!();

pub mod editor;
pub mod editor_state;
pub mod fake;
pub mod fake_activator;
pub mod focus;
pub mod fsx;
pub mod geometry;
pub mod locale;
pub mod nm;
pub mod notify;
pub mod occlusion;
pub mod permissions;
pub mod platform_registry;
pub mod project_files;
pub mod scenario;
pub mod secrets;
pub mod sound;
pub mod terminal;
pub mod terminal_session;
pub mod traits;
pub mod window_discovery;
pub mod workspace_parse;

#[cfg(unix)]
pub mod unix;

#[cfg(target_os = "linux")]
pub mod linux_proc;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_impl;

#[cfg(target_os = "macos")]
pub use macos_impl::macos_platform;

/// The platform capability bundle for the running OS: the AppKit-backed
/// implementation on macOS, the deterministic [`FakePlatform`] elsewhere.
#[must_use]
pub fn default_handles() -> traits::PlatformHandles {
    #[cfg(target_os = "macos")]
    {
        macos_platform()
    }
    #[cfg(not(target_os = "macos"))]
    {
        FakePlatform::new().handles()
    }
}

/// The installed-application probe for the running OS (M47 T1): the
/// LaunchServices-backed probe on macOS; off-macOS the empty fake — the
/// installer cannot detect app presence there, so only the undetectable
/// registry targets register (their manifests simply wait).
#[must_use]
pub fn default_app_probe() -> std::sync::Arc<dyn traits::AppInstallationProbe> {
    #[cfg(target_os = "macos")]
    {
        std::sync::Arc::new(macos_impl::MacAppInstallation)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::sync::Arc::new(fake::FakeAppInstallation::default())
    }
}

pub use crate::locale::{
    PluralForm, SUPPORTED_LOCALES, body_truncation_limit, body_truncation_limit_for, form_suffix,
    plural_form, plural_key,
};
pub use editor::{
    EditorChoice, EditorSpec, editor_entry, is_known_editor, is_known_editor_with_custom,
    resolve_editor_choice, resolve_editor_spec,
};
pub use fake::{
    FakeAppActivator, FakeAppInstallation, FakeAxProbe, FakeClock, FakeFsWatcher, FakeNotifier,
    FakePermissionProbe, FakePlatform, FakeProcessTable, FakeSoundPlayer, FakeWindowSystem,
};
pub use focus::{
    ActivationOutcome, FOCUS_ERROR_CODE, FocusPolicy, FocusPoll, FocusVerifier, VerificationNote,
    run_verified_activation,
};
pub use geometry::{
    DisplayInfo, DisplayTopology, SpaceResidency, TopologyChange, residency_of, topology_change,
};
#[cfg(target_os = "linux")]
pub use linux_proc::LinuxProcTable;
pub use locale::init_system_locale;
pub use notify::render_notification_copy_in;
pub use notify::{
    AlertKind, AttachmentKind, InterruptionLevel, LifecycleOp, NotificationAction,
    NotificationActionView, NotificationAttachment, NotificationPayload, NotificationWithdrawal,
    RenderedCopy, SnoozePreset, WithdrawalReason, action_identifier, alert_kind_label,
    detect_platform_entry, guarded_https_url, humanize_duration, interruption_for,
    notification_actions, render_action_label, render_notification_copy, snooze_until_ms,
    snooze_until_system, stamp_notification_actions, stamp_rendered_copy, thread_identifier,
};
pub use occlusion::{
    ScreenWindowRect, SuppressionDecision, Visibility, decide_suppression,
    is_window_unobstructed_on_screen, visible_ratio,
};
pub use permissions::{
    PermissionKind, PermissionManager, PermissionObserver, PermissionSnapshot, PermissionState,
    Remediation,
};
pub use project_files::{
    JetbrainsProject, ProjectFilesCache, jetbrains_projects_from_xml, scan_project_markers,
    sublime_session_workspaces,
};
pub use secrets::{MemorySecretStore, SecretStore};
pub use sound::{
    NotificationSound, custom_sound_search_dirs, effective_sound, resolve_custom_sound,
    resolve_sound_choice,
};
pub use traits::{
    AppActivator, AppInstallationProbe, AxProbe, Clock, EditorWindowDetails, FsEvent, FsEventKind,
    FsWatcher, Notifier, PermissionProbe, PlatformHandles, ProcessSample, ProcessTable,
    SoundPlayer, WatcherHandle, WindowSystem,
};
#[cfg(unix)]
pub use unix::{process_uid, try_singleton_lock};
pub use window_discovery::{
    CgWindow, DiscoveredWindow, DiscoveryReport, SkipReason, SkippedSource, WindowConfidence,
    WindowDiscovery, WindowSource,
};
