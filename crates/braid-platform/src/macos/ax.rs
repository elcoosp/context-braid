//! Accessibility (AX) probing and window raising via the `ApplicationServices`
//! framework. Every AX element gets a 0.25 s messaging timeout
//! (`AXUIElementSetMessagingTimeout`, M60 A3: "No unbounded AX call can
//! block longer than 250 ms"); the M60 discovery engine additionally bounds
//! the whole sweep at the call site.

use objc2_core_foundation::{CFArray, CFRetained, CFString};
use std::ffi::c_void;

/// The per-call AX messaging timeout in seconds (M60 A3).
const AX_MESSAGING_TIMEOUT_SECS: f64 = 0.25;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const CFString,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementPerformAction(element: *const c_void, action: *const CFString) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, timeout: f64) -> i32;
    fn AXIsProcessTrusted() -> bool;
    fn CFRelease(cf: *const c_void);
}

/// Whether this process currently holds Accessibility permission
/// (`AXIsProcessTrusted`).
#[must_use]
pub fn accessibility_granted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Creates the AX application element for `pid` with the M60 messaging
/// timeout applied.
unsafe fn app_element_bounded(pid: i32) -> *mut c_void {
    let app_el = unsafe { AXUIElementCreateApplication(pid) };
    if !app_el.is_null() {
        unsafe { AXUIElementSetMessagingTimeout(app_el, AX_MESSAGING_TIMEOUT_SECS) };
    }
    app_el
}

/// Reads the focused window title of the application owning `pid` via AX.
#[must_use]
pub fn ax_focused_window_title(pid: i32) -> Option<String> {
    let app_el = unsafe { app_element_bounded(pid) };
    if app_el.is_null() {
        return None;
    }

    let attr_focused = CFString::from_static_str("AXFocusedWindow");
    let mut win_el: *const c_void = std::ptr::null();
    let err1 =
        unsafe { AXUIElementCopyAttributeValue(app_el, attr_focused.as_ref(), &raw mut win_el) };
    unsafe { CFRelease(app_el) };
    if err1 != 0 || win_el.is_null() {
        return None;
    }

    let attr_title = CFString::from_static_str("AXTitle");
    let mut title_cf: *const c_void = std::ptr::null();
    let err2 =
        unsafe { AXUIElementCopyAttributeValue(win_el, attr_title.as_ref(), &raw mut title_cf) };
    unsafe { CFRelease(win_el) };
    if err2 != 0 || title_cf.is_null() {
        return None;
    }

    let title_str: CFRetained<CFString> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            title_cf.cast_mut().cast::<CFString>(),
        ))
    };
    let s = title_str.to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// Reads every AX window title of the application owning `pid`.
#[must_use]
pub fn ax_all_window_titles(pid: i32) -> Vec<String> {
    let mut out = Vec::new();
    let app_el = unsafe { app_element_bounded(pid) };
    if app_el.is_null() {
        return out;
    }

    let attr_windows = CFString::from_static_str("AXWindows");
    let mut wins_cf: *const c_void = std::ptr::null();
    let err =
        unsafe { AXUIElementCopyAttributeValue(app_el, attr_windows.as_ref(), &raw mut wins_cf) };
    unsafe { CFRelease(app_el) };
    if err != 0 || wins_cf.is_null() {
        return out;
    }

    let wins: CFRetained<CFArray> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            wins_cf.cast_mut().cast::<CFArray>(),
        ))
    };
    let attr_title = CFString::from_static_str("AXTitle");
    for i in 0..wins.len() {
        let w_ptr = unsafe { wins.value_at_index(i.cast_signed()) };
        if w_ptr.is_null() {
            continue;
        }
        let mut title_cf: *const c_void = std::ptr::null();
        let t_err =
            unsafe { AXUIElementCopyAttributeValue(w_ptr, attr_title.as_ref(), &raw mut title_cf) };
        if t_err == 0 && !title_cf.is_null() {
            let title_str: CFRetained<CFString> = unsafe {
                CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
                    title_cf.cast_mut().cast::<CFString>(),
                ))
            };
            let s = title_str.to_string().trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
        }
    }
    out
}

/// Focuses the favorite editor application and raises the window whose title
/// contains `repo_name` (AX `AXRaise`).
pub fn focus_specific_editor_window(favorite: &str, repo_name: &str) {
    focus_editor_app(favorite);
    let spec = crate::editor::resolve_editor_spec(favorite);

    let Some(pid) = super::appkit::find_running_app_pid(spec.bundle_id) else {
        return;
    };
    if pid <= 0 {
        return;
    }

    let app_el = unsafe { app_element_bounded(pid) };
    if app_el.is_null() {
        return;
    }

    let attr_windows = CFString::from_static_str("AXWindows");
    let mut wins_cf: *const c_void = std::ptr::null();
    let err =
        unsafe { AXUIElementCopyAttributeValue(app_el, attr_windows.as_ref(), &raw mut wins_cf) };
    unsafe { CFRelease(app_el) };
    if err != 0 || wins_cf.is_null() {
        return;
    }

    let wins: CFRetained<CFArray> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            wins_cf.cast_mut().cast::<CFArray>(),
        ))
    };
    let attr_title = CFString::from_static_str("AXTitle");
    let act_raise = CFString::from_static_str("AXRaise");
    let target_low = repo_name.to_lowercase();

    for i in 0..wins.len() {
        let w_ptr = unsafe { wins.value_at_index(i.cast_signed()) };
        if w_ptr.is_null() {
            continue;
        }
        let mut title_cf: *const c_void = std::ptr::null();
        let t_err =
            unsafe { AXUIElementCopyAttributeValue(w_ptr, attr_title.as_ref(), &raw mut title_cf) };
        if t_err == 0 && !title_cf.is_null() {
            let title_str: CFRetained<CFString> = unsafe {
                CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
                    title_cf.cast_mut().cast::<CFString>(),
                ))
            };
            if title_str.to_string().to_lowercase().contains(&target_low) {
                unsafe { AXUIElementPerformAction(w_ptr, act_raise.as_ref()) };
                break;
            }
        }
    }
}

/// Activates the favorite editor application (no specific window).
pub fn focus_editor_app(favorite: &str) {
    let spec = crate::editor::resolve_editor_spec(favorite);
    // Best-effort focus: the caller has no recovery action if activation fails.
    let _ = super::appkit::activate_bundle_id(spec.bundle_id);
}
