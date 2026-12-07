//! The native-messaging browser registry and extension-approval ledger.
//!
//! M47 (`docs/milestones/M47.md`) moved the registry, the ledger and the
//! manifest writer into the platform crate ([`braid_platform::nm`]) so the
//! installer and the doctor share one implementation (the doctor cannot
//! depend on this crate, and the M47 T3 contract — "the doctor verifies
//! each manifest points to the current binary" — needs exactly that
//! table). The detection bundle ids, the M47 T2 explicit-pairing-only
//! origins and the manifest audit live there now; this module keeps the
//! installer's public surface (`braid_cli::installer::registry::*`) as a
//! re-export.

pub use braid_platform::nm::{
    ApprovalLedger, BrowserFamily, BrowserTarget, FIREFOX_ADDON_ID, NM_HOST_NAME, NM_MANIFEST_FILE,
    SHIPPED_EXTENSION_IDS, browser_registry, detected_targets, installed_targets,
    is_valid_extension_id, remove_native_messaging_manifests, write_native_messaging_manifests,
    write_native_messaging_manifests_for,
};
