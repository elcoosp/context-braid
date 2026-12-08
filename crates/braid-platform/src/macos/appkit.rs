//! NSRunningApplication helpers over the raw ObjC runtime: bundle-id
//! activation and PID enumeration/lookup.

use anyhow::Result;
use std::ffi::{CString, c_void};
use std::path::Path;

type MsgStr = unsafe extern "C" fn(*const c_void, *const c_void, *const i8) -> *const c_void;
type MsgArr = unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> *const c_void;
type MsgCount = unsafe extern "C" fn(*const c_void, *const c_void) -> usize;
type MsgAt = unsafe extern "C" fn(*const c_void, *const c_void, usize) -> *const c_void;
type MsgTrigger = unsafe extern "C" fn(*const c_void, *const c_void, usize) -> bool;
type MsgPid = unsafe extern "C" fn(*const c_void, *const c_void) -> i32;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    fn objc_getClass(name: *const i8) -> *const c_void;
    fn sel_registerName(name: *const i8) -> *const c_void;
    fn objc_msgSend();
}

/// Detached spawn-and-reap helper, re-exported for the editor open path.
pub(crate) use super::spawn_and_reap;

/// Opens `repo_path` in the favorite editor: probe the editor CLI on `PATH`
/// first (M0 H-042), passing the path after `--` so option-injection is
/// impossible (H-006); fall back to `open -a <app> -- <path>`.
///
/// # Errors
///
/// Returns an error when neither the CLI binary nor `open` could launch.
pub fn open_in_favorite_editor(favorite: &str, repo_path: impl AsRef<Path>) -> Result<()> {
    use crate::editor::resolve_editor_spec;
    let spec = resolve_editor_spec(favorite);
    let path = repo_path.as_ref();
    // M59 T1 (`docs/milestones/M59.md`): the CLI probe comes from the
    // registry (`cliNames` in `registry/editors.yaml`) — the hard-coded
    // five-arm match is gone, so every registry editor is a first-class
    // open target.
    for cli in spec.cli_names {
        let mut cmd = std::process::Command::new(cli);
        cmd.arg("--").arg(path);
        if cmd.status().is_ok_and(|st| st.success()) {
            return Ok(());
        }
    }
    if !spec.cli_app.is_empty() {
        let mut cmd = std::process::Command::new("open");
        cmd.args(["-a", spec.cli_app, "--", &path.to_string_lossy()]);
        if cmd.status().is_ok_and(|st| st.success()) {
            return Ok(());
        }
    }
    Err(anyhow::anyhow!(
        "could not open {path:?} in {} (no CLI or app response)",
        spec.label
    ))
}

/// Executes a user-defined editor's launch argv directly (M59 T3): a
/// process spawn — never a shell — with the `{path}` substitution already
/// applied by the caller.
///
/// # Errors
///
/// Returns an error when the program cannot be spawned or exits non-zero.
pub fn open_editor_command(argv: &[String], repo_path: &Path) -> Result<()> {
    let Some(program) = argv.first() else {
        anyhow::bail!("editor command template is empty");
    };
    let mut cmd = std::process::Command::new(program);
    // The `{path}` token is already substituted by the caller
    // (`CustomEditor::launch_argv`): the argv is spawned verbatim.
    cmd.args(&argv[1..]);
    let _ = repo_path; // error context only
    if cmd.status().is_ok_and(|st| st.success()) {
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "could not open {repo_path:?} via custom editor command {:?}",
        argv
    ))
}

/// Activates the first running application matching `bundle_id`.
///
/// M61 T1 (`docs/milestones/M61.md`): the activation is cooperative-first —
/// a plain `activateWithOptions: 0` is honored for regular apps on current
/// macOS, and the deprecated `NSApplicationActivateIgnoringOtherApps` mask
/// (2) is retried only as the same-call fallback for stubborn
/// full-screen/other-Space apps. When both typed activations come back
/// falsy, `open -b` is the last-resort fallback: LaunchServices resolves
/// the running app and raises it reliably where the deprecated option is
/// ignored.
pub fn activate_bundle_id(bundle_id: &str) -> bool {
    let cls_ns_running = unsafe { objc_getClass(c"NSRunningApplication".as_ptr()) };
    let cls_ns_str = unsafe { objc_getClass(c"NSString".as_ptr()) };
    if cls_ns_running.is_null() || cls_ns_str.is_null() {
        return false;
    }

    let sel_str_utf8 = unsafe { sel_registerName(c"stringWithUTF8String:".as_ptr()) };
    let sel_running_by_id =
        unsafe { sel_registerName(c"runningApplicationsWithBundleIdentifier:".as_ptr()) };
    let sel_count = unsafe { sel_registerName(c"count".as_ptr()) };
    let sel_obj_at = unsafe { sel_registerName(c"objectAtIndex:".as_ptr()) };
    let sel_activate = unsafe { sel_registerName(c"activateWithOptions:".as_ptr()) };

    let Ok(c_bundle) = CString::new(bundle_id) else {
        return false;
    };

    let fn_str: MsgStr = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_arr: MsgArr = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_count: MsgCount = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_at: MsgAt = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_trigger: MsgTrigger = unsafe { std::mem::transmute(objc_msgSend as *const ()) };

    let ns_bundle = unsafe { fn_str(cls_ns_str, sel_str_utf8, c_bundle.as_ptr()) };
    let apps = unsafe { fn_arr(cls_ns_running, sel_running_by_id, ns_bundle) };
    if apps.is_null() {
        return false;
    }
    let count = unsafe { fn_count(apps, sel_count) };
    if count == 0 {
        return false;
    }
    let app = unsafe { fn_at(apps, sel_obj_at, 0) };
    // M61 T1: cooperative plain activate first (option 0), the deprecated
    // IgnoringOtherApps mask (2) only as fallback.
    let activated =
        unsafe { fn_trigger(app, sel_activate, 0) } || unsafe { fn_trigger(app, sel_activate, 2) };
    if activated {
        return true;
    }
    // M61 T1 fallback: `open -b` resolves the running app through
    // LaunchServices and raises it where the typed activation is ignored.
    // Fire-and-forget (spawn_and_reap); whether the app actually came
    // forward is the M61 verifier's honest answer, not this bool.
    let mut cmd = std::process::Command::new("open");
    cmd.args(["-b", bundle_id]);
    super::spawn_and_reap(cmd);
    true
}

/// Lists the PIDs of all running applications with `bundle_id`.
#[must_use]
pub fn running_pids_for_bundle(bundle_id: &str) -> Vec<i32> {
    let mut pids = Vec::new();
    unsafe {
        let cls_ns_running = objc_getClass(c"NSRunningApplication".as_ptr());
        let cls_ns_str = objc_getClass(c"NSString".as_ptr());
        if cls_ns_running.is_null() || cls_ns_str.is_null() {
            return pids;
        }
        let sel_str_utf8 = sel_registerName(c"stringWithUTF8String:".as_ptr());
        let sel_running_by_id =
            sel_registerName(c"runningApplicationsWithBundleIdentifier:".as_ptr());
        let sel_count = sel_registerName(c"count".as_ptr());
        let sel_obj_at = sel_registerName(c"objectAtIndex:".as_ptr());
        let sel_pid = sel_registerName(c"processIdentifier".as_ptr());

        let fn_str: MsgStr = std::mem::transmute(objc_msgSend as *const ());
        let fn_arr: MsgArr = std::mem::transmute(objc_msgSend as *const ());
        let fn_count: MsgCount = std::mem::transmute(objc_msgSend as *const ());
        let fn_at: MsgAt = std::mem::transmute(objc_msgSend as *const ());
        let fn_pid: MsgPid = std::mem::transmute(objc_msgSend as *const ());

        let Ok(c_bundle) = CString::new(bundle_id) else {
            return pids;
        };
        let ns_bundle = fn_str(cls_ns_str, sel_str_utf8, c_bundle.as_ptr());
        let apps = fn_arr(cls_ns_running, sel_running_by_id, ns_bundle);
        if apps.is_null() {
            return pids;
        }
        let count = fn_count(apps, sel_count);
        for i in 0..count {
            let app = fn_at(apps, sel_obj_at, i);
            let pid = fn_pid(app, sel_pid);
            if pid > 0 {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Looks up the PID of the first running application with `bundle_id`.
#[must_use]
pub fn find_running_app_pid(bundle_id: &str) -> Option<i32> {
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;

    let ns_bid = NSString::from_str(bundle_id);
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&ns_bid);
    apps.firstObject().map(|app| app.processIdentifier())
}

/// Whether an application with `bundle_id` is installed (M47 T1:
/// LaunchServices through `NSWorkspace`'s
/// `URLForApplicationWithBundleIdentifier`). Absent frameworks answer
/// `false` (the caller treats the target as not installed).
#[must_use]
pub fn app_installed(bundle_id: &str) -> bool {
    type MsgObj0 = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void;

    let cls_ws = unsafe { objc_getClass(c"NSWorkspace".as_ptr()) };
    let cls_ns_str = unsafe { objc_getClass(c"NSString".as_ptr()) };
    if cls_ws.is_null() || cls_ns_str.is_null() {
        return false;
    }
    let sel_shared = unsafe { sel_registerName(c"sharedWorkspace".as_ptr()) };
    let sel_str_utf8 = unsafe { sel_registerName(c"stringWithUTF8String:".as_ptr()) };
    let sel_url_for =
        unsafe { sel_registerName(c"URLForApplicationWithBundleIdentifier:".as_ptr()) };

    let Ok(c_bundle) = CString::new(bundle_id) else {
        return false;
    };

    let fn_shared: MsgObj0 = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_str: MsgStr = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let fn_url: MsgArr = unsafe { std::mem::transmute(objc_msgSend as *const ()) };

    let workspace = unsafe { fn_shared(cls_ws, sel_shared) };
    if workspace.is_null() {
        return false;
    }
    let ns_bundle = unsafe { fn_str(cls_ns_str, sel_str_utf8, c_bundle.as_ptr()) };
    // A nil URL means no installed application carries the bundle id.
    !unsafe { fn_url(workspace, sel_url_for, ns_bundle) }.is_null()
}
