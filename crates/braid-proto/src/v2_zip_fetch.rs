//! The `artifact.zip_fetch` methods (M48, `docs/milestones/M48.md`): the
//! daemon-assisted artifact fetch the Safari capability profile degrades
//! to. Split out of `v2.rs` for the M1 A3 source budget; re-exported
//! through `v2` so the schema projection and the wire stay in one
//! namespace.
//!
//! INV-08 (zero egress beyond user-configured destinations): the request
//! carries a platform id and the daemon validates the URL against that
//! platform's registry hosts (H-044 suffix semantics) plus the user's
//! auto-download consent before anything leaves the machine. INV-10: the
//! untrusted peer fields are size-bounded and rejected wholesale.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Field-length budget for one request (INV-10): the URL, the platform id
/// and the conversation/artifact ids are untrusted peer input; anything
/// longer is rejected with the coded validation error.
pub const MAX_ZIP_FETCH_FIELD_LEN: usize = 2048;

/// `artifact.zip_fetch` params (M48 T3): one artifact the extension saw on
/// a platform page but cannot download itself (no `downloads` API). The
/// daemon re-validates everything peer-side — the extension's gates are
/// convenience, never the security boundary.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ZipFetchParams {
    /// The direct artifact URL (https only; registry-host-validated).
    pub url: String,
    /// The adapter/platform id the artifact belongs to (`zai`, `qwen`, …).
    pub platform_id: String,
    /// The stable conversation the artifact belongs to (M39/M72).
    #[serde(default)]
    pub conversation_id: String,
    /// The extension's artifact identity (the capture idempotency key).
    #[serde(default)]
    pub artifact_id: String,
    /// The requesting browser (the M46 identity, for the ledger).
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
}

impl ZipFetchParams {
    /// Whether every untrusted field respects the string budgets (INV-10);
    /// the handler rejects the whole request otherwise.
    #[must_use]
    pub fn fields_bounded(&self) -> bool {
        [
            self.url.as_str(),
            self.platform_id.as_str(),
            self.conversation_id.as_str(),
            self.artifact_id.as_str(),
            self.profile_id.as_str(),
        ]
        .into_iter()
        .all(|field| field.len() <= MAX_ZIP_FETCH_FIELD_LEN)
    }
}

/// Why a fetch was declined (M48 T3: honest degraded state, INV-15 — a
/// decline is a result, not a fabricated success or a bare error).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ZipFetchDecline {
    /// The daemon's auto-download consent flag is off (M108 config).
    ConsentDisabled,
    /// The platform id has no registry entry.
    UnknownPlatform,
    /// The URL host is not one of the platform's registry hosts (H-044).
    HostNotAllowed,
    /// The identical artifact already landed; no re-fetch (INV-14).
    AlreadyFetched,
}

/// The landed receipt (the M133 `DownloadReceipt` wire projection).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ZipFetchReceipt {
    /// The final file path (already renamed into the downloads directory).
    pub path: String,
    /// The streamed SHA-256, hex (T1: ingest by hash).
    pub sha256: String,
    /// Total bytes in the final file.
    pub bytes: u64,
    /// True when the identical content-addressed target already existed.
    pub already_present: bool,
}

/// `artifact.zip_fetch` result (M48 T3): the honest outcome of one fetch
/// request — declined with its reason, or landed with the receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ZipFetchResult {
    /// `true` exactly when the archive landed (or was already present).
    pub accepted: bool,
    /// Present exactly when `accepted` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declined: Option<ZipFetchDecline>,
    /// Present exactly when `accepted` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ZipFetchReceipt>,
}

#[cfg(test)]
mod tests {
    use super::{MAX_ZIP_FETCH_FIELD_LEN, ZipFetchDecline, ZipFetchParams};

    /// INV-10: the untrusted peer fields are size-bounded; the handler
    /// rejects the whole request when any field exceeds the budget.
    #[test]
    fn field_bounds_reject_oversized_requests() {
        let ok = ZipFetchParams {
            url: "https://chat.z.ai/api/v1/files/report.zip".into(),
            platform_id: "zai".into(),
            conversation_id: "c7f3b2a9d8e4".into(),
            artifact_id: "https://chat.z.ai/api/v1/files/report.zip".into(),
            profile_id: crate::DEFAULT_PROFILE_ID.into(),
        };
        assert!(ok.fields_bounded());

        let oversized_url = ZipFetchParams {
            url: format!("https://chat.z.ai/{}", "a".repeat(MAX_ZIP_FETCH_FIELD_LEN)),
            ..ok.clone()
        };
        assert!(!oversized_url.fields_bounded());

        let oversized_platform = ZipFetchParams {
            platform_id: "p".repeat(MAX_ZIP_FETCH_FIELD_LEN + 1),
            ..ok
        };
        assert!(!oversized_platform.fields_bounded());
    }

    /// The decline vocabulary is honest data on the wire (INV-15): the
    /// extension can surface exactly why nothing was fetched.
    #[test]
    fn declines_serialize_snake_case() {
        let declined = ZipFetchDecline::HostNotAllowed;
        let json = serde_json::to_string(&declined).expect("decline serializes");
        assert_eq!(json, "\"host_not_allowed\"");
    }
}
