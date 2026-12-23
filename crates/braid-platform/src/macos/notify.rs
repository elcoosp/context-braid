//! macOS notification delivery (M111, `docs/milestones/M111.md`): the
//! one-shot headless helper — launch, post via UNUserNotificationCenter,
//! exit — plus the localized copy shared with the portable
//! [`crate::notify`] module. The pre-M111 transport (a long-lived accessory
//! helper behind a run-dir socket and flock lock, polling ~2×/s and an
//! `osascript` fallback) is removed by the milestone's T2: the daemon's
//! app-first routing (`crates/braid-daemon/src/app_notify.rs`) covers the
//! subscribed case, and this one-shot covers the no-app fallback — no
//! process wakes periodically for notifications (A1).

use crate::notify::{NotificationPayload, agent_alert_plan, render_notification_copy};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Delivers an agent alert through the one-shot helper launch (T1's
/// headless fallback, used only when no app connection is subscribed):
/// `open -g -a <bundle> --args notify-agent <json>` — the app posts the
/// alert with its own identity (bundle id, icon, T4) and exits. With no
/// installed bundle the launch is skipped and the state is logged; the
/// M111 doctor check (`notifications.authorization`) surfaces it to the
/// user, and the alert sound already played via the `MacSoundPlayer` trait
/// implementation.
pub fn deliver_agent_alert(payload: &NotificationPayload) {
    let Ok(json_line) = serde_json::to_string(payload) else {
        return;
    };
    let Some(plan) = agent_alert_plan(&json_line) else {
        tracing::warn!(
            "no ContextBraid.app bundle installed; agent alert not posted \
             (run `braid doctor` for the notification setup check)"
        );
        return;
    };
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.args);
    super::spawn_and_reap(cmd);
}

fn send_ipc_to_daemon(msg: &braid_proto::IpcMessage) {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    static SOCK_PATH: OnceLock<String> = OnceLock::new();
    let sock_path = SOCK_PATH.get_or_init(|| {
        braid_model::BraidConfig::load_or_default().map_or_else(
            |_| {
                braid_model::default_run_dir()
                    .join("braid.sock")
                    .to_string_lossy()
                    .into_owned()
            },
            |c| c.daemon.socket_path,
        )
    });
    if let Ok(mut stream) = UnixStream::connect(sock_path.as_str())
        && let Ok(line) = serde_json::to_string(msg)
    {
        let _ = stream.write_all(line.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn handle_notification_click(
    action_id: &str,
    browser: &str,
    window_id: i64,
    tab_id: i64,
    repo_name: &str,
    actions: &[braid_platform::NotificationActionView],
) {
    // M113 T1: the stamped action set is the routing table — the semantic
    // action (with its resolved durations/ids) rides the payload, so the
    // helper serves exactly what the label promised (A2). The legacy ids
    // keep the pre-M113 behavior for payloads that predate the stamp.
    for view in actions {
        if braid_platform::action_identifier(&view.action) != action_id {
            continue;
        }
        match &view.action {
            braid_platform::NotificationAction::Focus => break,
            braid_platform::NotificationAction::Mute { duration_ms } => {
                if !repo_name.is_empty() {
                    send_snooze_or_mute(&braid_proto::IpcMessage::ToggleRepoMute {
                        repo_name: repo_name.to_string(),
                        duration_ms: *duration_ms,
                    });
                }
                return;
            }
            braid_platform::NotificationAction::Snooze { preset } => {
                if !repo_name.is_empty() {
                    send_snooze_v2(repo_name, *preset);
                }
                return;
            }
            braid_platform::NotificationAction::OpenDiff => {
                send_repo_open_v2(repo_name);
                return;
            }
            braid_platform::NotificationAction::OpenPr { url }
            | braid_platform::NotificationAction::OpenRun { url } => {
                open_guarded_url(url);
                return;
            }
            braid_platform::NotificationAction::ApplyArtifact { artifact_id } => {
                // The risky action stays a user-visible confirmation: the
                // app deep-links into its confirmed apply flow, the helper
                // degrades to opening the alert URL (INV-12: never a
                // straight write from a click).
                open_guarded_url(&actions_url(actions));
                return;
            }
        }
    }
    if action_id == "cb-mute" && !repo_name.is_empty() {
        send_snooze_or_mute(&braid_proto::IpcMessage::ToggleRepoMute {
            repo_name: repo_name.to_string(),
            duration_ms: 30 * 60 * 1000,
        });
        return;
    }
    if tab_id > 0 && !browser.is_empty() {
        super::workspace::activate_browser_app(browser);
        send_snooze_or_mute(&braid_proto::IpcMessage::FocusTarget {
            browser: browser.to_string(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            window_id,
            tab_id,
        });
    } else if let Some(home) = dirs::home_dir() {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        cmd.arg(home.join("Downloads"));
        super::spawn_and_reap(cmd);
    }
}

/// The https-guarded URL open for the deep-link actions (INV-11: the
/// alert's page-derived URL is data — https only, else no-op).
fn open_guarded_url(url: &str) {
    let Some(url) = braid_platform::guarded_https_url(url) else {
        return;
    };
    let mut cmd = std::process::Command::new("/usr/bin/open");
    cmd.arg(url);
    super::spawn_and_reap(cmd);
}

/// The first stamped deep link (the apply fallback's target).
fn actions_url(actions: &[braid_platform::NotificationActionView]) -> String {
    actions
        .iter()
        .filter_map(|view| view.action.carried_url())
        .next()
        .cloned()
        .unwrap_or_default()
}

/// Sends one v1 IPC line to the daemon socket (the helper's legacy route).
fn send_snooze_or_mute(msg: &braid_proto::IpcMessage) {
    send_ipc_to_daemon(msg);
}

/// M113 T2: the snooze button routes through the `repo.snooze` v2 method —
/// arm-or-extend semantics, the same seam the app's router calls.
fn send_snooze_v2(repo_name: &str, preset: braid_platform::SnoozePreset) {
    let envelope = serde_json::json!({
        "v": 2,
        "id": format!("snooze-{repo_name}"),
        "kind": "request",
        "method": "repo.snooze",
        "params": {"repo_name": repo_name, "preset": preset}
    });
    send_raw_line(&envelope.to_string());
}

/// M113 T1: the diff button opens the repo in the editor through
/// `repo.open` (the cockpit's diff surface lives in the editor flow).
fn send_repo_open_v2(repo_name: &str) {
    let envelope = serde_json::json!({
        "v": 2,
        "id": format!("open-diff-{repo_name}"),
        "kind": "request",
        "method": "repo.open",
        "params": {"repo_path": repo_name, "target": "editor"}
    });
    send_raw_line(&envelope.to_string());
}

fn send_raw_line(line: &str) {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    static SOCK_PATH: OnceLock<String> = OnceLock::new();
    let sock_path = SOCK_PATH.get_or_init(|| {
        braid_model::BraidConfig::load_or_default().map_or_else(
            |_| {
                braid_model::default_run_dir()
                    .join("braid.sock")
                    .to_string_lossy()
                    .into_owned()
            },
            |c| c.daemon.socket_path,
        )
    });
    if let Ok(mut stream) = UnixStream::connect(sock_path.as_str()) {
        let _ = stream.write_all(line.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn request_notification_auth(
    center: &objc2_user_notifications::UNUserNotificationCenter,
    run_loop: &objc2_foundation::NSRunLoop,
) -> bool {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSDate, NSError};
    use objc2_user_notifications::UNAuthorizationOptions;
    use std::cell::Cell;
    use std::rc::Rc;

    let done = Rc::new(Cell::new(false));
    let granted_flag = Rc::new(Cell::new(false));
    let done_c = Rc::clone(&done);
    let granted_c = Rc::clone(&granted_flag);

    let auth_block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
        granted_c.set(granted.as_bool());
        done_c.set(true);
    });

    let opts = UNAuthorizationOptions::Alert
        | UNAuthorizationOptions::Sound
        | UNAuthorizationOptions::Badge;
    center.requestAuthorizationWithOptions_completionHandler(opts, &auth_block);

    for _ in 0..30 {
        if done.get() {
            break;
        }
        let next = NSDate::dateWithTimeIntervalSinceNow(0.05);
        run_loop.runUntilDate(&next);
    }
    granted_flag.get()
}

/// The current notification authorization state (M111 T3): a real
/// `UNUserNotificationCenter.getNotificationSettings` round trip, mapped
/// onto the platform tri-state — `authorized`/`provisional`/`ephemeral`
/// count as granted, `denied` as denied, `notDetermined` as unknown (the
/// honest INV-15 answer: never prompted is not denied). Used by the M111
/// doctor check and the M97 permissions center row; the pump bridge is the
/// same run-loop pattern `request_notification_auth` uses for the async
/// callback.
#[must_use]
pub fn notification_authorization_state() -> crate::permissions::PermissionState {
    use block2::RcBlock;
    use objc2::runtime::ProtocolObject;
    use objc2_foundation::{NSDate, NSRunLoop};
    use objc2_user_notifications::{UNAuthorizationStatus, UNUserNotificationCenter};
    use std::cell::Cell;
    use std::rc::Rc;

    let Some(_) = objc2::MainThreadMarker::new() else {
        return crate::permissions::PermissionState::Unknown;
    };
    let center = UNUserNotificationCenter::currentNotificationCenter();
    // The settings round trip needs a delegate-registered center on app
    // launches; installing the shared delegate keeps the probe identical
    // to the posting path.
    let delegate = new_notification_delegate();
    let delegate_proto = ProtocolObject::from_ref(&*delegate);
    center.setDelegate(Some(delegate_proto));

    let done = Rc::new(Cell::new(false));
    let status = Rc::new(Cell::new(UNAuthorizationStatus::NotDetermined));
    let done_c = Rc::clone(&done);
    let status_c = Rc::clone(&status);
    let settings_block =
        RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            status_c.set(unsafe { settings.as_ref() }.authorizationStatus());
            done_c.set(true);
        });
    center.getNotificationSettingsWithCompletionHandler(&settings_block);

    let run_loop = NSRunLoop::currentRunLoop();
    for _ in 0..30 {
        if done.get() {
            break;
        }
        let next = NSDate::dateWithTimeIntervalSinceNow(0.05);
        run_loop.runUntilDate(&next);
    }
    match status.get() {
        UNAuthorizationStatus::Denied => crate::permissions::PermissionState::Denied,
        UNAuthorizationStatus::Authorized
        | UNAuthorizationStatus::Provisional
        | UNAuthorizationStatus::Ephemeral => crate::permissions::PermissionState::Granted,
        // NotDetermined (or a timed-out round trip): never a guess (INV-15).
        _ => crate::permissions::PermissionState::Unknown,
    }
}

objc2::define_class!(
    #[unsafe(super(objc2_foundation::NSObject))]
    #[name = "BraidNotificationDelegate"]
    struct BraidNotificationDelegate;
    unsafe impl NSObjectProtocol for BraidNotificationDelegate {}
    unsafe impl UNUserNotificationCenterDelegate for BraidNotificationDelegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &objc2_user_notifications::UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &block2::Block<dyn Fn()>,
        ) {
            let action_id = response.actionIdentifier().to_string();
            let content = response.notification().request().content();
            let user_info = content.userInfo();
            let get_str = |k: &str| -> String {
                let key = NSString::from_str(k);
                match user_info.objectForKey(&key) {
                    Some(obj) => match obj.downcast::<NSString>() {
                        Ok(ns_s) => ns_s.to_string(),
                        Err(_) => String::new(),
                    },
                    None => String::new(),
                }
            };
            let browser = get_str("browser");
            let window_id: i64 = str::parse(&get_str("window_id")).unwrap_or(0);
            let tab_id: i64 = str::parse(&get_str("tab_id")).unwrap_or(0);
            let repo_name = get_str("repo_name");
            // M113 T1: the stamped action set rides the userInfo — the
            // routing table for the click, with resolved durations/ids.
            let actions: Vec<braid_platform::NotificationActionView> = get_str("actions_json")
                .lines()
                .flat_map(|json| serde_json::from_str::<Vec<_>>(json))
                .next()
                .unwrap_or_default();
            let default_act = unsafe { UNNotificationDefaultActionIdentifier.to_string() };
            if action_id == default_act || action_id == "cb-focus" || action_id == "cb-mute" {
                handle_notification_click(
                    &action_id, &browser, window_id, tab_id, &repo_name, &actions,
                );
            }
            completion_handler.call(());
        }
    }
);

use objc2::runtime::NSObjectProtocol;
use objc2_foundation::NSString;
use objc2_user_notifications::UNUserNotificationCenterDelegate;
use objc2_user_notifications::{UNNotificationDefaultActionIdentifier, UNNotificationResponse};

fn new_notification_delegate() -> objc2::rc::Retained<BraidNotificationDelegate> {
    use objc2::{AnyThread, msg_send};
    unsafe { msg_send![BraidNotificationDelegate::alloc(), init] }
}

fn register_alert_categories(center: &objc2_user_notifications::UNUserNotificationCenter) {
    use objc2_foundation::{NSArray, NSSet};
    use objc2_user_notifications::{
        UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
        UNNotificationCategoryOptions,
    };

    let focus_title = NSString::from_str(&rust_i18n::t!("notif.action.focus_tab"));
    let mute_title = NSString::from_str(&rust_i18n::t!("notif.action.mute_repo"));
    let focus_action = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str("cb-focus"),
        &focus_title,
        UNNotificationActionOptions::Foreground,
    );
    let mute_action = UNNotificationAction::actionWithIdentifier_title_options(
        &NSString::from_str("cb-mute"),
        &mute_title,
        UNNotificationActionOptions::empty(),
    );
    let actions = NSArray::from_slice(&[&*focus_action, &*mute_action]);
    let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
        &NSString::from_str("cb-agent-alert"),
        &actions,
        &NSArray::new(),
        UNNotificationCategoryOptions::empty(),
    );
    center.setNotificationCategories(&NSSet::from_slice(&[&*category]));
}

/// M114 T1: builds the `UNNotificationSound` for the stamped named custom
/// sound. `None` when the file is not installed under `~/Library/Sounds` —
/// the caller posts the banner silently (INV-15). The stat guard also keeps
/// the binding's non-null return honest: `soundNamed` only runs for a file
/// verified to exist, so the documented nil-for-missing-file behavior can
/// never surface as a failed `Retained` unwrap.
fn named_notification_sound(name: &str) -> Option<objc2::rc::Retained<UNNotificationSound>> {
    use objc2_foundation::NSString;
    use objc2_user_notifications::UNNotificationSound;

    let home = std::env::var("HOME").ok()?;
    let candidate = std::path::Path::new(&home)
        .join("Library")
        .join("Sounds")
        .join(name);
    if !candidate.is_file() {
        return None;
    }
    Some(UNNotificationSound::soundNamed(&NSString::from_str(name)))
}

fn build_notification_content(
    payload: &NotificationPayload,
    title: &str,
    subtitle: &str,
    body: &str,
) -> objc2::rc::Retained<objc2_user_notifications::UNMutableNotificationContent> {
    use objc2_foundation::NSDictionary;
    use objc2_user_notifications::{UNMutableNotificationContent, UNNotificationSound};

    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    // M114 T1/A2 (`docs/milestones/M114.md`): the daemon-stamped sound —
    // the per-kind config choice (`system`/`silent`/named custom file).
    // The effective sound honors the interruption level (A1: a passive
    // banner is system-suppressed and never sounds).
    match crate::sound::effective_sound(&payload.sound, payload.interruption) {
        crate::sound::NotificationSound::System => {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        crate::sound::NotificationSound::Silent => {
            // No sound resource: the banner lands without sound.
        }
        crate::sound::NotificationSound::Named(name) => match named_notification_sound(&name) {
            Some(sound) => content.setSound(Some(&sound)),
            None => tracing::warn!(
                "custom notification sound '{name}' not installed in ~/Library/Sounds; \
                 banner posts without sound (INV-15)"
            ),
        },
    }
    content.setSubtitle(&NSString::from_str(subtitle));
    content.setBody(&NSString::from_str(body));
    content.setCategoryIdentifier(&NSString::from_str("cb-agent-alert"));
    // M112 T1/A2: per-session thread identity (the app's threadIdentifier
    // rides the same helper — one grouping rule, both transports).
    content.setThreadIdentifier(&NSString::from_str(&crate::notify::thread_identifier(
        payload,
    )));
    // M115 T2 (`docs/milestones/M115.md`): the stamped summary argument —
    // the localized kind label the Notification Center's grouped stack
    // renders under the session thread (one grouping rule, both
    // transports, like the thread identity above).
    if let Some(summary) = &payload.summary_argument
        && !summary.trim().is_empty()
    {
        content.setSummaryArgument(&NSString::from_str(summary));
    }
    // M112 T3: the interruption level by kind (time-sensitive may break
    // through Focus; passive lands in the history silently).
    content.setInterruptionLevel(match payload.interruption {
        crate::notify::InterruptionLevel::Passive => {
            objc2_user_notifications::UNNotificationInterruptionLevel::Passive
        }
        crate::notify::InterruptionLevel::Active => {
            objc2_user_notifications::UNNotificationInterruptionLevel::Active
        }
        crate::notify::InterruptionLevel::TimeSensitive => {
            objc2_user_notifications::UNNotificationInterruptionLevel::TimeSensitive
        }
    });
    // M112 T2: the optional chart attachment — a failed attachment degrades
    // to a text-only notification (logged, never blocks the alert).
    if let Some(attachment) = &payload.attachment {
        match build_notification_attachment(attachment) {
            Some(image) => {
                let images = objc2_foundation::NSArray::from_slice(&[&*image]);
                content.setAttachments(&images);
            }
            None => {
                tracing::warn!(
                    "notification attachment could not be created from {}",
                    attachment.path
                );
            }
        }
    }
    let k_browser = NSString::from_str("browser");
    let k_win = NSString::from_str("window_id");
    let k_tab = NSString::from_str("tab_id");
    let k_repo = NSString::from_str("repo_name");
    let v_browser = NSString::from_str(&payload.browser);
    let v_win = NSString::from_str(&payload.window_id.to_string());
    let v_tab = NSString::from_str(&payload.tab_id.to_string());
    let v_repo = NSString::from_str(&payload.repo_name);
    let user_info = NSDictionary::from_slices(
        &[&*k_browser, &*k_win, &*k_tab, &*k_repo],
        &[&*v_browser, &*v_win, &*v_tab, &*v_repo],
    );
    let raw_dict: &objc2_foundation::NSDictionary =
        unsafe { &*(objc2::rc::Retained::as_ptr(&user_info).cast()) };
    unsafe { content.setUserInfo(raw_dict) };
    content
}

/// M112 T2: builds the `UNNotificationAttachment` for a rendered chart
/// path. `None` when the path cannot become a file URL or macOS refuses
/// the image — the caller posts without the attachment.
fn build_notification_attachment(
    attachment: &crate::notify::NotificationAttachment,
) -> Option<objc2::rc::Retained<objc2_user_notifications::UNNotificationAttachment>> {
    use objc2_user_notifications::UNNotificationAttachment;
    let url =
        objc2_foundation::NSURL::from_path(std::path::Path::new(&attachment.path), false, None)?;
    let identifier = NSString::from_str("cb-notification-image");
    // SAFETY: the class method only reads its arguments; `options` stays
    // `None` (no typed dictionary payload to mis-declare).
    unsafe {
        UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(
            &identifier,
            &url,
            None,
        )
        .ok()
    }
}

/// Posts one alert. The M111 T2 osascript fallback is gone: without
/// authorization the post is skipped and the state logged — the M111
/// doctor check (`notifications.authorization`) and the M97 permissions
/// center tell the user how to grant it (INV-15: honest, never a shell
/// escape around TCC).
fn post_notification(
    center: &objc2_user_notifications::UNUserNotificationCenter,
    authorized: bool,
    raw_json: &str,
) {
    use objc2_user_notifications::UNNotificationRequest;

    let Ok(payload) = serde_json::from_str::<NotificationPayload>(raw_json) else {
        return;
    };
    // M112 T1: the stamped copy wins — the daemon decided locale, suffix
    // cleanup and truncation in exactly one place; an unstamped payload
    // (a pre-M112 daemon) renders lazily here exactly as before.
    let (title, subtitle, body) = payload.rendered.as_ref().map_or_else(
        || render_notification_copy(&payload),
        |copy| (copy.title.clone(), copy.subtitle.clone(), copy.body.clone()),
    );
    if !authorized {
        tracing::warn!(
            "notification authorization denied or not determined; alert for '{}' \
             not posted (grant in System Settings → Notifications → ContextBraid)",
            payload.repo_name
        );
        return;
    }
    let content = build_notification_content(&payload, &title, &subtitle, &body);
    // M0 H-047: stable id per (repo, browser, window, tab) — the old
    // wall-clock-millis id made every alert brand-new, so banners piled
    // up instead of replacing their predecessor.
    // M115 T1 (`docs/milestones/M115.md`): the daemon-stamped
    // `(session, turn, kind)` identifier wins when present — the
    // update-in-place identity (A2: a re-notify under the same id replaces
    // the banner); payloads predating the field keep the per-tab shape.
    let req_id = if payload.identifier.trim().is_empty() {
        format!(
            "cb-{}-{}-{}-{}",
            payload.repo_name.replace(' ', "-"),
            payload.browser,
            payload.window_id,
            payload.tab_id
        )
    } else {
        payload.identifier.clone()
    };
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&req_id),
        &content,
        None,
    );
    center.addNotificationRequest_withCompletionHandler(&request, None);
}

/// Runs the headless one-shot helper (M111 T2): AppKit setup, notification
/// categories and delegate, the authorization round trip, one post, exit.
/// The socket, flock and poll loop of the pre-M111 helper are removed —
/// this function never blocks after the post, so no process wakes
/// periodically for notifications (A1). A click on a posted banner
/// relaunches the app through LaunchServices and the delegate answers the
/// response there (A3: click-to-focus survives the helper removal).
pub fn run_notification_agent_app(initial_payload_json: Option<&str>) {
    use objc2::MainThreadMarker;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSRunLoop;
    use objc2_user_notifications::UNUserNotificationCenter;

    crate::locale::init_system_locale();

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate = new_notification_delegate();
    let delegate_proto = ProtocolObject::from_ref(&*delegate);
    center.setDelegate(Some(delegate_proto));
    register_alert_categories(&center);
    let authorized = request_notification_auth(&center, &NSRunLoop::currentRunLoop());

    if let Some(init_json) = initial_payload_json {
        post_notification(&center, authorized, init_json);
        // Give the async addNotificationRequest a beat to reach the
        // system before the one-shot exits.
        let next = objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.3);
        NSRunLoop::currentRunLoop().runUntilDate(&next);
    }
}

// The settings type the authorization probe reads (`UNNotificationSettings`,
// imported above): the generated binding, never a hand mirror.
