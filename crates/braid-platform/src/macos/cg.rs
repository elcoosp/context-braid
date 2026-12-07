//! CoreGraphics window enumeration: title listing for PIDs, frontmost app
//! detection, the on-screen window stack used for occlusion checks, the
//! full (minimized/other-Space included) list backing the M60 discovery
//! sources, and the Screen Recording preflight probe.

use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFNumberType, CFRetained, CFString};
use std::ffi::{CStr, c_void};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const c_void;
    // M60 T1: the honest Screen Recording preflight — `false` covers both
    // "denied" and "not yet prompted"; callers surface Denied either way.
    fn CGPreflightScreenCaptureAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const i8,
        encoding: u32,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut i8,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> bool;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
}

/// Whether this process currently holds Screen Recording permission
/// (`CGPreflightScreenCaptureAccess`, M60 T1).
#[must_use]
pub fn screen_capture_granted() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Lists the layer-0 window titles of the given application PIDs.
#[must_use]
pub fn list_window_titles_for_pids(target_pids: &[i32]) -> Vec<String> {
    let mut titles = Vec::new();
    if target_pids.is_empty() {
        return titles;
    }
    unsafe {
        // 17 = kCGWindowListOptionOnScreenOnly (1) |
        //      kCGWindowListExcludeDesktopElements (16)
        // Occlusion scanning only ever needs visible windows; the
        // minimized/other-Space sweep lives in `capture_all_windows` (M60).
        let list = CGWindowListCopyWindowInfo(17, 0);
        if list.is_null() {
            return titles;
        }
        // kCFStringEncodingUTF8 = 0x0800_0100
        let k_pid =
            CFStringCreateWithCString(std::ptr::null(), c"kCGWindowOwnerPID".as_ptr(), 0x0800_0100);
        let k_name =
            CFStringCreateWithCString(std::ptr::null(), c"kCGWindowName".as_ptr(), 0x0800_0100);
        let k_layer =
            CFStringCreateWithCString(std::ptr::null(), c"kCGWindowLayer".as_ptr(), 0x0800_0100);

        let count = CFArrayGetCount(list);
        for i in 0..count {
            let dict = CFArrayGetValueAtIndex(list, i);
            if dict.is_null() {
                continue;
            }
            let pid_ref = CFDictionaryGetValue(dict, k_pid);
            let mut pid: i32 = 0;
            // kCFNumberSInt32Type = 3
            if pid_ref.is_null() || !CFNumberGetValue(pid_ref, 3, (&raw mut pid).cast::<c_void>()) {
                continue;
            }
            if !target_pids.contains(&pid) {
                continue;
            }
            let layer_ref = CFDictionaryGetValue(dict, k_layer);
            let mut layer: i32 = 0;
            if !layer_ref.is_null() {
                CFNumberGetValue(layer_ref, 3, (&raw mut layer).cast::<c_void>());
            }
            if layer != 0 {
                continue;
            }
            let name_ref = CFDictionaryGetValue(dict, k_name);
            if !name_ref.is_null() {
                let mut buf = [0i8; 512];
                if CFStringGetCString(
                    name_ref,
                    buf.as_mut_ptr(),
                    buf.len().cast_signed(),
                    0x0800_0100,
                ) {
                    let s = CStr::from_ptr(buf.as_ptr())
                        .to_string_lossy()
                        .trim()
                        .to_string();
                    if !s.is_empty() {
                        titles.push(s);
                    }
                }
            }
        }

        CFRelease(k_pid);
        CFRelease(k_name);
        CFRelease(k_layer);
        CFRelease(list);
    }
    titles
}

/// Returns `(owner app name, window title)` of the topmost non-system layer-0
/// window, falling back to the AX focused-window title.
#[must_use]
pub fn frontmost_app_and_window() -> (String, String) {
    let raw_list = unsafe { CGWindowListCopyWindowInfo(17, 0) };
    if raw_list.is_null() {
        return (String::new(), String::new());
    }
    let list: CFRetained<CFArray> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            raw_list.cast_mut().cast::<CFArray>(),
        ))
    };

    let k_layer = CFString::from_static_str("kCGWindowLayer");
    let k_owner = CFString::from_static_str("kCGWindowOwnerName");
    let k_name = CFString::from_static_str("kCGWindowName");
    let k_pid = CFString::from_static_str("kCGWindowOwnerPID");

    let count = list.len();
    for i in 0..count {
        let ptr = unsafe { list.value_at_index(i.cast_signed()) };
        if ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(ptr.cast::<CFDictionary>()) };

        let layer_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_layer.as_ref()).cast::<c_void>())
        };
        let mut layer: i64 = -1;
        if !layer_ptr.is_null() {
            let num = unsafe { &*(layer_ptr.cast::<CFNumber>()) };
            unsafe { num.value(CFNumberType::SInt64Type, (&raw mut layer).cast::<c_void>()) };
        }
        if layer != 0 {
            continue;
        }

        let owner_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_owner.as_ref()).cast::<c_void>())
        };
        let owner = if owner_ptr.is_null() {
            String::new()
        } else {
            unsafe { &*(owner_ptr.cast::<CFString>()) }.to_string()
        };
        let owner_low = owner.to_lowercase();
        if owner_low.is_empty()
            || owner_low.contains("raycast")
            || owner_low == "window server"
            || owner_low == "dock"
        {
            continue;
        }

        let mut win_name = String::new();
        let name_ptr =
            unsafe { dict.value(std::ptr::from_ref::<CFString>(k_name.as_ref()).cast::<c_void>()) };
        if !name_ptr.is_null() {
            win_name = unsafe { &*(name_ptr.cast::<CFString>()) }.to_string();
        }

        if win_name.is_empty() {
            let pid_ptr = unsafe {
                dict.value(std::ptr::from_ref::<CFString>(k_pid.as_ref()).cast::<c_void>())
            };
            let mut pid: i32 = 0;
            if !pid_ptr.is_null() {
                let num = unsafe { &*(pid_ptr.cast::<CFNumber>()) };
                unsafe { num.value(CFNumberType::SInt32Type, (&raw mut pid).cast::<c_void>()) };
            }
            if pid > 0 {
                win_name = super::ax::ax_focused_window_title(pid).unwrap_or_default();
            }
        }

        return (owner, win_name);
    }

    (String::new(), String::new())
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct CGRectRaw {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGRectMakeWithDictionaryRepresentation(dict: *const c_void, rect: *mut CGRectRaw) -> bool;
}

/// Captures every visible layer-0 window as an [`ScreenWindowRect`] stack in
/// front-to-back order.
#[must_use]
pub fn capture_onscreen_window_stack() -> Vec<crate::occlusion::ScreenWindowRect> {
    let mut out = Vec::new();
    let raw_list = unsafe { CGWindowListCopyWindowInfo(17, 0) };
    if raw_list.is_null() {
        return out;
    }
    let list: CFRetained<CFArray> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            raw_list.cast_mut().cast::<CFArray>(),
        ))
    };
    let k_layer = CFString::from_static_str("kCGWindowLayer");
    let k_owner = CFString::from_static_str("kCGWindowOwnerName");
    let k_bounds = CFString::from_static_str("kCGWindowBounds");
    for i in 0..list.len() {
        let ptr = unsafe { list.value_at_index(i.cast_signed()) };
        if ptr.is_null() {
            continue;
        }
        let dict: &CFDictionary = unsafe { &*ptr.cast::<CFDictionary>() };
        let layer_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_layer.as_ref()).cast::<c_void>())
        };
        let mut layer: i64 = -1;
        if !layer_ptr.is_null() {
            let num: &CFNumber = unsafe { &*layer_ptr.cast::<CFNumber>() };
            unsafe { num.value(CFNumberType::SInt64Type, (&raw mut layer).cast::<c_void>()) };
        }
        if layer != 0 {
            continue;
        }
        let owner_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_owner.as_ref()).cast::<c_void>())
        };
        let owner_low = if owner_ptr.is_null() {
            String::new()
        } else {
            let cf_s: &CFString = unsafe { &*owner_ptr.cast::<CFString>() };
            cf_s.to_string().to_lowercase()
        };
        if owner_low.is_empty()
            || matches!(
                owner_low.as_str(),
                "window server" | "dock" | "control center" | "notification center"
            )
        {
            continue;
        }
        let bounds_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_bounds.as_ref()).cast::<c_void>())
        };
        if bounds_ptr.is_null() {
            continue;
        }
        let mut rect = CGRectRaw::default();
        if unsafe { CGRectMakeWithDictionaryRepresentation(bounds_ptr, &raw mut rect) }
            && rect.width > 40.0
            && rect.height > 40.0
        {
            out.push(crate::occlusion::ScreenWindowRect {
                owner_low,
                left: rect.x,
                top: rect.y,
                width: rect.width,
                height: rect.height,
            });
        }
    }
    out
}

/// Captures every layer-0 application window — minimized and other-Space
/// windows included (M60 T2/A2): the typed wrapper over
/// `CGWindowListCopyWindowInfo` with
/// `kCGWindowListOptionAll | kCGWindowListExcludeDesktopElements` (16 = 0|16),
/// replacing the raw FFI the discovery path used to duplicate (M60 T3).
/// `kCGWindowName` requires Screen Recording; denied hosts see empty titles
/// and the M60 permission manager routes consumers to the honest skip.
#[must_use]
pub fn capture_all_windows() -> Vec<crate::window_discovery::CgWindow> {
    let mut out = Vec::new();
    let raw_list = unsafe { CGWindowListCopyWindowInfo(16, 0) };
    if raw_list.is_null() {
        return out;
    }
    let list: CFRetained<CFArray> = unsafe {
        CFRetained::from_raw(std::ptr::NonNull::new_unchecked(
            raw_list.cast_mut().cast::<CFArray>(),
        ))
    };
    let k_pid = CFString::from_static_str("kCGWindowOwnerPID");
    let k_owner = CFString::from_static_str("kCGWindowOwnerName");
    let k_name = CFString::from_static_str("kCGWindowName");
    let k_layer = CFString::from_static_str("kCGWindowLayer");
    let k_onscreen = CFString::from_static_str("kCGWindowIsOnscreen");

    for i in 0..list.len() {
        let ptr = unsafe { list.value_at_index(i.cast_signed()) };
        if ptr.is_null() {
            continue;
        }
        let dict: &CFDictionary = unsafe { &*ptr.cast::<CFDictionary>() };
        let layer_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_layer.as_ref()).cast::<c_void>())
        };
        let mut layer: i64 = -1;
        if !layer_ptr.is_null() {
            let num: &CFNumber = unsafe { &*layer_ptr.cast::<CFNumber>() };
            unsafe { num.value(CFNumberType::SInt64Type, (&raw mut layer).cast::<c_void>()) };
        }
        if layer != 0 {
            continue;
        }

        let pid_ptr =
            unsafe { dict.value(std::ptr::from_ref::<CFString>(k_pid.as_ref()).cast::<c_void>()) };
        let mut pid: i32 = 0;
        if !pid_ptr.is_null() {
            let num: &CFNumber = unsafe { &*pid_ptr.cast::<CFNumber>() };
            unsafe { num.value(CFNumberType::SInt32Type, (&raw mut pid).cast::<c_void>()) };
        }
        if pid <= 0 {
            continue;
        }

        let owner_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_owner.as_ref()).cast::<c_void>())
        };
        let owner = if owner_ptr.is_null() {
            String::new()
        } else {
            let cf_s: &CFString = unsafe { &*owner_ptr.cast::<CFString>() };
            cf_s.to_string().to_lowercase()
        };
        if owner.is_empty() {
            continue;
        }

        let name_ptr =
            unsafe { dict.value(std::ptr::from_ref::<CFString>(k_name.as_ref()).cast::<c_void>()) };
        let title = if name_ptr.is_null() {
            String::new()
        } else {
            let cf_s: &CFString = unsafe { &*name_ptr.cast::<CFString>() };
            cf_s.to_string()
        };

        let onscreen_ptr = unsafe {
            dict.value(std::ptr::from_ref::<CFString>(k_onscreen.as_ref()).cast::<c_void>())
        };
        let on_screen = !onscreen_ptr.is_null() && unsafe { CFBooleanGetValue(onscreen_ptr) };

        out.push(crate::window_discovery::CgWindow {
            pid,
            owner,
            title,
            on_screen,
        });
    }
    out
}
