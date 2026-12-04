//! NSRunningApplication helpers over the raw ObjC runtime: bundle-id
//! activation and PID enumeration/lookup.

use std::ffi::{CString, c_void};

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

/// Activates the first running application matching `bundle_id` (with
/// `NSApplicationActivateIgnoringOtherApps`).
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
    // NSApplicationActivateIgnoringOtherApps = 1 << 1 = 2
    unsafe { fn_trigger(app, sel_activate, 2) }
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
