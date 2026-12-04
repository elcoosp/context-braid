//! macOS notification delivery: agent alerts via the UNUserNotificationCenter
//! helper app, the notify-agent AppKit entry point, and the localized copy
//! shared with the portable [`crate::notify`] module.

use crate::notify::{NotificationPayload, render_notification_copy};
use std::io::{BufRead, BufReader};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::OnceLock;

// M0 H-004: the helper socket and lock move out of world-writable /tmp into
// the private per-user run directory (0700).
fn notify_app_sock() -> PathBuf {
    braid_model::default_run_dir().join("braid-notify-app.sock")
}

/// Delivers an agent alert through the notify-helper socket, falling back to
/// opening `ContextBraid.app` with the JSON payload (the alert sound is played
/// by the `MacSoundPlayer` trait implementation).
pub fn deliver_agent_alert(payload: &NotificationPayload) {
    let Ok(json_line) = serde_json::to_string(payload) else {
        return;
    };
    if send_to_notify_helper(&json_line) {
        return;
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
    let app_bundle = home.join("Library/Application Support/ContextBraid/ContextBraid.app");
    if app_bundle.exists() {
        let mut cmd = std::process::Command::new("open");
        cmd.args([
            "-g",
            "-a",
            &app_bundle.to_string_lossy(),
            "--args",
            "notify-agent",
            &json_line,
        ]);
        super::spawn_and_reap(cmd);
    }
}

fn send_to_notify_helper(json_line: &str) -> bool {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    if let Ok(mut stream) = UnixStream::connect(notify_app_sock())
        && stream.write_all(json_line.as_bytes()).is_ok()
        && stream.write_all(b"\n").is_ok()
        && stream.flush().is_ok()
    {
        return true;
    }
    false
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
) {
    if action_id == "cb-mute" && !repo_name.is_empty() {
        send_ipc_to_daemon(&braid_proto::IpcMessage::ToggleRepoMute {
            repo_name: repo_name.to_string(),
            duration_ms: 30 * 60 * 1000,
        });
        return;
    }
    if tab_id > 0 && !browser.is_empty() {
        super::workspace::activate_browser_app(browser);
        send_ipc_to_daemon(&braid_proto::IpcMessage::FocusTarget {
            browser: browser.to_string(),
            window_id,
            tab_id,
        });
    } else if let Some(home) = dirs::home_dir() {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        cmd.arg(home.join("Downloads"));
        super::spawn_and_reap(cmd);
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
            let default_act = unsafe { UNNotificationDefaultActionIdentifier.to_string() };
            if action_id == default_act || action_id == "cb-focus" || action_id == "cb-mute" {
                handle_notification_click(&action_id, &browser, window_id, tab_id, &repo_name);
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
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    content.setSubtitle(&NSString::from_str(subtitle));
    content.setBody(&NSString::from_str(body));
    content.setCategoryIdentifier(&NSString::from_str("cb-agent-alert"));
    content.setThreadIdentifier(&NSString::from_str(&format!(
        "cb-repo-{}",
        payload.repo_name
    )));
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

fn post_notification(
    center: &objc2_user_notifications::UNUserNotificationCenter,
    authorized: bool,
    raw_json: &str,
) {
    use objc2_user_notifications::UNNotificationRequest;

    let Ok(payload) = serde_json::from_str::<NotificationPayload>(raw_json) else {
        return;
    };
    let (title, subtitle, body) = render_notification_copy(&payload);
    if authorized {
        let content = build_notification_content(&payload, &title, &subtitle, &body);
        // M0 H-047: stable id per (repo, browser, window, tab) — the old
        // wall-clock-millis id made every alert brand-new, so banners piled
        // up instead of replacing their predecessor.
        let req_id = format!(
            "cb-{}-{}-{}-{}",
            payload.repo_name.replace(' ', "-"),
            payload.browser,
            payload.window_id,
            payload.tab_id
        );
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&req_id),
            &content,
            None,
        );
        center.addNotificationRequest_withCompletionHandler(&request, None);
    } else {
        let full = format!("ContextBraid • {title}");
        let script =
            format!("display notification {body:?} with title {full:?} subtitle {subtitle:?}");
        let mut cmd = std::process::Command::new("/usr/bin/osascript");
        cmd.args(["-e", &script]);
        super::spawn_and_reap(cmd);
    }
}

/// Runs the accessory notification-agent app: AppKit event loop, notification
/// categories, singleton lock and the JSON-line helper socket.
pub fn run_notification_agent_app(initial_payload_json: Option<&str>) {
    use objc2::MainThreadMarker;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
    use objc2_user_notifications::UNUserNotificationCenter;
    use std::os::unix::net::UnixListener;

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
    }

    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(notify_app_sock().with_extension("lock"));
    let got_lock = lock_file
        .as_ref()
        .is_ok_and(|f| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0);

    let pump_appkit = |secs: f64| {
        let deadline = NSDate::dateWithTimeIntervalSinceNow(secs);
        loop {
            let ev = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    objc2_app_kit::NSEventMask::Any,
                    Some(&deadline),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            match ev {
                Some(event) => app.sendEvent(&event),
                None => break,
            }
        }
        app.updateWindows();
    };
    if !got_lock {
        pump_appkit(0.8);
        return;
    }
    let sock_path = notify_app_sock();
    let _ = std::fs::remove_file(&sock_path);
    if let Some(parent) = sock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(listener) = UnixListener::bind(&sock_path) else {
        return;
    };
    let _ = listener.set_nonblocking(true);
    loop {
        while let Ok((stream, _)) = listener.accept() {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    post_notification(&center, authorized, trimmed);
                }
            }
        }
        // M0 H-034 interim mitigation: the accept loop is polled with a
        // 500 ms AppKit pump instead of 150 ms (~7 → ~2 idle wakeups/s);
        // TODO(M111): replace polling with NSFileHandle readiness
        // notifications on the helper socket (real event source).
        pump_appkit(0.5);
    }
}
