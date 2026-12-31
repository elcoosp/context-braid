//! The macOS Keychain wrapper (M74 T1, `docs/milestones/M74.md`): per-service
//! generic-password items stored through the `SecItem*` API with
//! `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` access control (the
//! item never leaves this device and stays readable while the daemon runs).
//! Values are raw bytes; the zeroization contract for typed handles lives
//! in the consuming vault layer (`braid_git::vault`).

use crate::secrets::SecretStore;
use std::ffi::{CString, c_void};

/// `errSecItemNotFound` — a missing read target or an already-deleted item.
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
/// `errSecDuplicateItem` — the add target already exists; update instead.
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
/// `kCFStringEncodingUTF8`.
const K_CF_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecItemCopyMatching(query: *const c_void, result: *mut *const c_void) -> i32;
    fn SecItemAdd(attributes: *const c_void, result: *mut *const c_void) -> i32;
    fn SecItemUpdate(query: *const c_void, attributes: *const c_void) -> i32;
    fn SecItemDelete(query: *const c_void) -> i32;

    static kSecClass: *const c_void;
    static kSecClassGenericPassword: *const c_void;
    static kSecAttrService: *const c_void;
    static kSecAttrAccount: *const c_void;
    static kSecAttrAccessible: *const c_void;
    static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: *const c_void;
    static kSecValueData: *const c_void;
    static kSecReturnData: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(cf: *const c_void);
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const i8,
        encoding: u32,
    ) -> *const c_void;
    fn CFDataCreate(alloc: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFDataGetLength(data: *const c_void) -> isize;
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFDictionaryCreateMutable(
        alloc: *const c_void,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFDictionarySetValue(dict: *const c_void, key: *const c_void, value: *const c_void);
}

/// A mutable `CFDictionary` with the default type callbacks.
unsafe fn new_dictionary() -> *const c_void {
    unsafe {
        CFDictionaryCreateMutable(
            std::ptr::null(),
            0,
            (&raw const kCFTypeDictionaryKeyCallBacks).cast::<c_void>(),
            (&raw const kCFTypeDictionaryValueCallBacks).cast::<c_void>(),
        )
    }
}

/// Sets a string attribute value (service / account) — the Rust string is
/// copied into a NUL-terminated buffer before the CF call.
unsafe fn set_string_value(
    dict: *const c_void,
    key: *const c_void,
    value: &str,
) -> Result<(), String> {
    let c_value = CString::new(value).map_err(|_| "NUL byte in secret-store key")?;
    let cf_string = unsafe {
        CFStringCreateWithCString(std::ptr::null(), c_value.as_ptr(), K_CF_ENCODING_UTF8)
    };
    unsafe { CFDictionarySetValue(dict, key, cf_string) };
    unsafe { CFRelease(cf_string) };
    Ok(())
}

/// The `SecItem*`-backed store. The calls are stateless — one instance per
/// process, shared behind an `Arc`, is plenty.
#[derive(Default)]
pub struct KeychainStore;

impl KeychainStore {
    /// The `(service, account)` query dictionary shared by all four
    /// operations.
    fn query(service: &str, account: &str) -> Result<*const c_void, String> {
        unsafe {
            let dict = new_dictionary();
            CFDictionarySetValue(dict, kSecClass, kSecClassGenericPassword);
            set_string_value(dict, kSecAttrService, service)?;
            set_string_value(dict, kSecAttrAccount, account)?;
            Ok(dict)
        }
    }
}

impl SecretStore for KeychainStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
        unsafe {
            let query = Self::query(service, account)?;
            CFDictionarySetValue(query, kSecReturnData, kCFBooleanTrue);
            let mut data: *const c_void = std::ptr::null();
            let status = SecItemCopyMatching(query, &raw mut data);
            let result = if status == ERR_SEC_ITEM_NOT_FOUND {
                Ok(None)
            } else if status != 0 {
                Err(format!("SecItemCopyMatching failed with status {status}"))
            } else if data.is_null() {
                Ok(None)
            } else {
                let len = CFDataGetLength(data);
                let bytes = CFDataGetBytePtr(data);
                // Empty items return a null pointer: never hand it to
                // `from_raw_parts` (the debug UB check aborts the process).
                let payload = if len <= 0 || bytes.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(bytes, len.cast_unsigned()).to_vec()
                };
                Ok(Some(payload))
            };
            CFRelease(query);
            if !data.is_null() {
                CFRelease(data);
            }
            result
        }
    }

    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), String> {
        unsafe {
            let query = Self::query(service, account)?;
            let attributes = new_dictionary();
            let data = CFDataCreate(std::ptr::null(), value.as_ptr(), value.len().cast_signed());
            CFDictionarySetValue(attributes, kSecValueData, data);
            CFDictionarySetValue(
                attributes,
                kSecAttrAccessible,
                kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            );

            let mut out: *const c_void = std::ptr::null();
            let mut status = SecItemAdd(query, &raw mut out);
            if status == ERR_SEC_DUPLICATE_ITEM {
                status = SecItemUpdate(query, attributes);
            }
            CFRelease(data);
            CFRelease(attributes);
            CFRelease(query);
            if status == 0 {
                Ok(())
            } else {
                Err(format!("SecItemAdd/Update failed with status {status}"))
            }
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        unsafe {
            let query = Self::query(service, account)?;
            let status = SecItemDelete(query);
            CFRelease(query);
            // Idempotent (INV-14): deleting a missing item is success.
            if status == 0 || status == ERR_SEC_ITEM_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("SecItemDelete failed with status {status}"))
            }
        }
    }

    fn persistent(&self) -> bool {
        true
    }
}
