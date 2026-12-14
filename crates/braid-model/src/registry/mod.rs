//! The M204 signed adapter and plugin registry
//! (`docs/milestones/M204.md` T1/T2/T3): the static, signed index the
//! registry host serves, the fail-closed verifier the CLI and daemon call
//! before any pack decision, and the update planner
//! ([`plan::plan_updates`]) that keeps adapter packs auto-updatable while
//! code-carrying plugins stay approval-gated.
//!
//! > **T1.** Static, signed index hosted on GitHub Pages/CDN (no
//! > tracking, no per-user requests beyond file fetches), Ed25519
//! > signatures, transparency log, rollback protection, kill-switch
//! > list.
//! > **T2.** Adapter packs are data-only by default and auto-updatable;
//! > plugins with code require explicit user approval per version.
//! > **T3.** In-app browse/install/update/remove with permission diff;
//! > offline-safe.
//!
//! This module is pure domain (the crate boundary from
//! `docs/milestones/M1.md`): it never opens a socket, so verification
//! and planning work fully offline and the INV-08 egress posture holds —
//! the T1 fetch is a static https file the caller downloads, the T3
//! in-app browse/install UI decides what to do with the plan. The
//! signature semantics follow the M202 plugin manifest exactly: the
//! Ed25519 signature covers the canonical bytes (everything but the
//! signature field), so any tamper — re-ordering, whitespace, field
//! edits — fails closed (A1, the M22 convention).
//!
//! ## Rollback protection and the transparency chain (T1)
//!
//! The index carries a monotonically increasing `epoch`. A verifier
//! only accepts an index whose epoch is **strictly greater** than the
//! epoch it last accepted, so a compromised registry operator cannot
//! roll clients back to a stale, vulnerable pack set (A1: "downgraded
//! packs are rejected"). Each index also names the SHA-256 digest of the
//! index the client accepted before it (`prev_index_sha256`) — the
//! transparency log: a forked, second trail of indexes is refused with
//! [`RegistryError::ChainBroken`]. The caller persists the
//! [`VerifiedIndex::state`] it got from the last accepted index and
//! presents it as the trusted [`RegistryState`] next time.
//!
//! ## The kill switch (T1)
//!
//! `revoked` names packs that must never be installed again, with the
//! reason shown to the user. A registry that re-lists a revoked id is
//! rejected outright ([`RegistryError::Revoked`]), and
//! [`plan_updates`] plans a [`UpdateActionKind::Kill`] for any installed
//! pack the kill switch names (T3 "remove") — the client removes it
//! without waiting for the next app update.
//!
//! ## Update semantics (T2)
//!
//! Adapter packs are data-only by definition: an adapter entry that
//! ships code (`data_only: false`) is rejected at validation, and a
//! newer adapter version plans [`UpdateActionKind::Apply`] with no
//! approval ceremony. Plugins carry code: a newer version plans
//! [`UpdateActionKind::NeedsApproval`] carrying the T3 permission diff
//! until that exact version (`id@version`) is in the approval set, and
//! a fresh plugin install always surfaces as `NeedsApproval` so the UI
//! can show what it asks for before the first run. The registry never
//! plans a downgrade, never fetches a pack the client does not run, and
//! stays silent when the installed version already matches.

mod plan;

pub use plan::{
    InstalledPack, PermissionDiff, UpdateAction, UpdateActionKind, compare_versions, plan_updates,
};

use ed25519_dalek::{Signature, Signer, Verifier, VerifyingKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;

/// The registry index format this verifier speaks. A document with any
/// other `format_version` is refused before the signature check (the
/// honest-state posture: unknown formats fail loudly, not silently).
pub const REGISTRY_FORMAT_VERSION: u32 = 1;

/// Maximum published-index size (INV-13: bounded input). A larger
/// document is rejected before parsing.
pub const MAX_INDEX_BYTES: usize = 256 * 1024;

/// Maximum entries per index (INV-13: bounded).
pub const MAX_ENTRIES: usize = 256;

/// Maximum revocations per index (INV-13: bounded).
pub const MAX_REVOCATIONS: usize = 128;

/// Maximum pack id length (the `[a-z0-9-]` convention shared with the
/// M202 plugin ids).
pub const MAX_ID_BYTES: usize = 64;

/// Maximum version string length.
pub const MAX_VERSION_BYTES: usize = 32;

/// Maximum artifact URL length.
pub const MAX_URL_BYTES: usize = 512;

/// Maximum declared permissions per entry (INV-13: bounded; the T3
/// permission diff renders these).
pub const MAX_PERMISSIONS_PER_ENTRY: usize = 32;

/// The lowercase-hex SHA-256 digest length every `artifact_sha256` and
/// `prev_index_sha256` must carry.
pub const SHA256_HEX_LEN: usize = 64;

/// The kind of distributable a registry entry names (T1: adapter packs
/// and plugins share the index).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// A data-only adapter pack (declarative selectors and hosts).
    Adapter,
    /// A plugin archive that may carry code (the M202 `.cbplugin`).
    Plugin,
}

impl fmt::Display for EntryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adapter => f.write_str("adapter"),
            Self::Plugin => f.write_str("plugin"),
        }
    }
}

/// One distributable the index offers (T1). Every field the client
/// gates on is declared here — nothing is discovered at download time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegistryEntry {
    /// The stable pack id (`[a-z0-9-]+`).
    pub id: String,
    /// What kind of artifact this is (T2 gating).
    pub kind: EntryKind,
    /// The pack's own semantic version.
    pub version: String,
    /// The lowercase hex SHA-256 of the artifact (verified after
    /// download, the M22 convention).
    pub artifact_sha256: String,
    /// The static https URL the artifact downloads from (INV-08: a
    /// user-visible file fetch; plain `http://` is rejected).
    pub url: String,
    /// Whether the pack is pure data. Adapter packs must be `true` (T2).
    pub data_only: bool,
    /// The permissions the pack declares (the T3 permission diff
    /// source).
    #[serde(default)]
    pub permissions: Vec<String>,
}

/// One kill-switch entry (T1): a pack that must never be installed or
/// updated again, with the reason the UI shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Revocation {
    /// The revoked pack id.
    pub id: String,
    /// The human-readable reason (shown at removal time).
    pub reason: String,
}

/// The signed registry index (T1). The signature covers the canonical
/// bytes (everything but [`RegistryIndex::signature`]) — the exact
/// published bytes are what the client verifies, so any tamper fails
/// closed (A1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegistryIndex {
    /// The format version this document speaks.
    pub format_version: u32,
    /// The monotonically increasing epoch (rollback protection, T1).
    pub epoch: u64,
    /// When the operator generated the index (unix ms, informational).
    pub generated_at_ms: i64,
    /// The SHA-256 of the index the client accepted immediately before
    /// this one — the transparency-log chain (T1). Absent on genesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_index_sha256: Option<String>,
    /// The offered entries (bounded by [`MAX_ENTRIES`]).
    pub entries: Vec<RegistryEntry>,
    /// The kill-switch list (bounded by [`MAX_REVOCATIONS`]).
    #[serde(default)]
    pub revoked: Vec<Revocation>,
    /// The hex Ed25519 signature over the canonical bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl RegistryIndex {
    /// The canonical bytes the signature covers: the index serialized
    /// with the signature cleared (fixed field order keeps the encoding
    /// stable — the plugins.rs convention).
    #[must_use]
    pub fn canonical_bytes(&self) -> String {
        let mut cleared = self.clone();
        cleared.signature = None;
        serde_json::to_string(&cleared).unwrap_or_default()
    }

    /// Signs the canonical bytes with `key`, returning the hex
    /// signature to store in [`RegistryIndex::signature`] (T1).
    #[must_use]
    pub fn signed_with(&self, key: &ed25519_dalek::SigningKey) -> String {
        crate::plugins::hex_encode(&key.sign(self.canonical_bytes().as_bytes()).to_bytes())
    }

    /// Verifies the index signature against `public` (T1). Fails closed
    /// on a missing signature, a malformed hex payload or a mismatch.
    ///
    /// # Errors
    ///
    /// [`RegistryError::Unsigned`] when the index carries no signature,
    /// [`RegistryError::BadSignature`] when it is malformed or does not
    /// verify.
    pub fn verify_signature(&self, public: &VerifyingKey) -> Result<(), RegistryError> {
        let Some(hex) = &self.signature else {
            return Err(RegistryError::Unsigned);
        };
        let raw = crate::plugins::hex_decode(hex).ok_or(RegistryError::BadSignature)?;
        let bytes: [u8; 64] = raw.try_into().map_err(|_| RegistryError::BadSignature)?;
        let signature = Signature::from_bytes(&bytes);
        public
            .verify(self.canonical_bytes().as_bytes(), &signature)
            .map_err(|_| RegistryError::BadSignature)
    }

    /// Serialises the published document (the exact bytes the static
    /// host serves; the verifier digests the same bytes).
    ///
    /// # Errors
    ///
    /// [`RegistryError::Encode`] when the index cannot be serialised
    /// (a `serde_json` failure — practically unreachable for this
    /// plain-data shape).
    pub fn to_json(&self) -> Result<String, RegistryError> {
        serde_json::to_string(self).map_err(|err| RegistryError::Encode(err.to_string()))
    }

    /// Parses a published index document.
    ///
    /// # Errors
    ///
    /// [`RegistryError::MalformedJson`] when the bytes are not a valid
    /// index document.
    pub fn from_json(raw: &str) -> Result<Self, RegistryError> {
        serde_json::from_str(raw).map_err(|err| RegistryError::MalformedJson(err.to_string()))
    }
}

/// The verifier's trusted state: the epoch and index digest of the last
/// accepted index (T1 rollback protection + transparency chain). A fresh
/// client starts at [`RegistryState::default`] (epoch 0, no chain
/// constraint) and persists the state of every index it accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryState {
    /// The epoch of the last accepted index (0 = none yet).
    pub epoch: u64,
    /// The digest of the last accepted index (the chain head).
    pub last_index_sha256: Option<String>,
}

/// A verified index plus the digest of its exact published bytes and the
/// trusted state the caller persists after accepting it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIndex {
    /// The parsed, signature-checked index.
    pub index: RegistryIndex,
    /// The lowercase hex SHA-256 of the exact published bytes.
    pub digest: String,
    /// The state to persist once this index is accepted.
    pub state: RegistryState,
}

/// The registry verification error taxonomy (the M29 convention: typed,
/// user-presentable, no `unwrap`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// The published document exceeded [`MAX_INDEX_BYTES`].
    IndexTooLarge,
    /// The document is not a valid index (JSON parse failure).
    MalformedJson(String),
    /// The document declares an unknown `format_version`.
    UnsupportedFormat { found: u32 },
    /// The index carries no signature (fail closed).
    Unsigned,
    /// The signature is malformed or does not verify.
    BadSignature,
    /// The presented epoch is not strictly newer than the accepted one
    /// (rollback protection, A1).
    EpochRegressed { accepted: u64, presented: u64 },
    /// The index does not name the digest of the last accepted index
    /// (transparency chain, T1).
    ChainBroken {
        expected: Option<String>,
        found: Option<String>,
    },
    /// The index lists a pack the kill switch names (T1).
    Revoked { id: String, reason: String },
    /// An entry or revocation failed validation.
    EntryInvalid { id: String, reason: String },
    /// The index carries more entries than [`MAX_ENTRIES`].
    TooManyEntries,
    /// The index carries more revocations than [`MAX_REVOCATIONS`].
    TooManyRevocations,
    /// The index could not be serialised for publication.
    Encode(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IndexTooLarge => {
                write!(
                    f,
                    "the registry index exceeds the {MAX_INDEX_BYTES}-byte bound"
                )
            }
            Self::MalformedJson(detail) => {
                write!(f, "the registry index is not valid JSON: {detail}")
            }
            Self::UnsupportedFormat { found } => write!(
                f,
                "unsupported registry format version {found} (this build speaks {REGISTRY_FORMAT_VERSION})"
            ),
            Self::Unsigned => write!(f, "the registry index carries no signature"),
            Self::BadSignature => {
                write!(
                    f,
                    "the registry index signature is malformed or does not verify"
                )
            }
            Self::EpochRegressed {
                accepted,
                presented,
            } => write!(
                f,
                "the registry index epoch {presented} is not newer than the accepted epoch {accepted} (rollback refused)"
            ),
            Self::ChainBroken { expected, found } => write!(
                f,
                "the registry index breaks the transparency chain (expected prev {expected:?}, found {found:?})"
            ),
            Self::Revoked { id, reason } => {
                write!(f, "pack {id} is revoked by the kill switch: {reason}")
            }
            Self::EntryInvalid { id, reason } => {
                write!(f, "registry entry {id} is invalid: {reason}")
            }
            Self::TooManyEntries => {
                write!(
                    f,
                    "the registry index carries more than {MAX_ENTRIES} entries"
                )
            }
            Self::TooManyRevocations => write!(
                f,
                "the registry index carries more than {MAX_REVOCATIONS} revocations"
            ),
            Self::Encode(detail) => {
                write!(f, "the registry index could not be serialised: {detail}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// The lowercase hex SHA-256 digest of the exact published bytes (the
/// transparency-log chain link and the install-time artifact binding).
#[must_use]
pub fn index_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    crate::plugins::hex_encode(&digest)
}

/// The pack id rule (the M202 plugin id convention): 1..=`MAX_ID_BYTES`
/// bytes over `[a-z0-9-]`, starting alphanumeric.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A lowercase-hex SHA-256 digest of the pinned length.
fn valid_sha256(text: &str) -> bool {
    text.len() == SHA256_HEX_LEN
        && text
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Validates one entry at the model boundary (INV-13 bounds + the T2
/// data-only rule + the INV-08 https-only rule).
fn validate_entry(entry: &RegistryEntry) -> Result<(), (String, String)> {
    if !valid_id(&entry.id) {
        return Err((
            entry.id.clone(),
            "the id must be 1-64 bytes of [a-z0-9-]".to_string(),
        ));
    }
    if entry.version.is_empty() || entry.version.len() > MAX_VERSION_BYTES {
        return Err((
            entry.id.clone(),
            format!("the version must be 1-{MAX_VERSION_BYTES} bytes"),
        ));
    }
    if !valid_sha256(&entry.artifact_sha256) {
        return Err((
            entry.id.clone(),
            "the artifact_sha256 must be a 64-char lowercase hex digest".to_string(),
        ));
    }
    if !entry.url.starts_with("https://") || entry.url.len() > MAX_URL_BYTES {
        return Err((
            entry.id.clone(),
            "the url must be a user-visible https fetch of at most 512 bytes".to_string(),
        ));
    }
    if entry.permissions.len() > MAX_PERMISSIONS_PER_ENTRY {
        return Err((
            entry.id.clone(),
            format!("at most {MAX_PERMISSIONS_PER_ENTRY} permissions may be declared"),
        ));
    }
    if entry.permissions.iter().any(String::is_empty) {
        return Err((
            entry.id.clone(),
            "declared permissions must be non-empty".to_string(),
        ));
    }
    if entry.kind == EntryKind::Adapter && !entry.data_only {
        return Err((
            entry.id.clone(),
            "adapter packs are data-only by definition (T2); a code-carrying adapter is rejected"
                .to_string(),
        ));
    }
    Ok(())
}

/// Verifies a published index against the trusted publisher key and the
/// client's accepted state (T1). Fails closed at every step: size
/// bound, parse, format version, signature, epoch monotonicity,
/// transparency chain, kill switch and per-entry validation.
///
/// # Errors
///
/// The matching [`RegistryError`] for the first failed check.
pub fn verify_index(
    bytes: &str,
    public: &VerifyingKey,
    trusted: &RegistryState,
) -> Result<VerifiedIndex, RegistryError> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(RegistryError::IndexTooLarge);
    }
    let index = RegistryIndex::from_json(bytes)?;
    if index.format_version != REGISTRY_FORMAT_VERSION {
        return Err(RegistryError::UnsupportedFormat {
            found: index.format_version,
        });
    }
    index.verify_signature(public)?;

    // Rollback protection (A1): the epoch must be strictly newer than
    // the accepted one — a same-epoch republication is a replay.
    if index.epoch == 0 || index.epoch <= trusted.epoch {
        return Err(RegistryError::EpochRegressed {
            accepted: trusted.epoch,
            presented: index.epoch,
        });
    }

    // Transparency chain (T1): a client with a chain head only accepts
    // an index that continues it. A fresh client (no head) may join at
    // any epoch.
    if let Some(expected) = &trusted.last_index_sha256
        && index.prev_index_sha256.as_ref() != Some(expected)
    {
        return Err(RegistryError::ChainBroken {
            expected: Some(expected.clone()),
            found: index.prev_index_sha256.clone(),
        });
    }

    if index.entries.len() > MAX_ENTRIES {
        return Err(RegistryError::TooManyEntries);
    }
    if index.revoked.len() > MAX_REVOCATIONS {
        return Err(RegistryError::TooManyRevocations);
    }

    let mut seen_ids = BTreeSet::new();
    for entry in &index.entries {
        validate_entry(entry).map_err(|(id, reason)| RegistryError::EntryInvalid { id, reason })?;
        if !seen_ids.insert(entry.id.as_str()) {
            return Err(RegistryError::EntryInvalid {
                id: entry.id.clone(),
                reason: "duplicate entry id".to_string(),
            });
        }
    }

    let mut seen_revocations = BTreeSet::new();
    for revocation in &index.revoked {
        if !valid_id(&revocation.id) {
            return Err(RegistryError::EntryInvalid {
                id: revocation.id.clone(),
                reason: "the revocation id must be 1-64 bytes of [a-z0-9-]".to_string(),
            });
        }
        if !seen_revocations.insert(revocation.id.as_str()) {
            return Err(RegistryError::EntryInvalid {
                id: revocation.id.clone(),
                reason: "duplicate revocation".to_string(),
            });
        }
        if seen_ids.contains(revocation.id.as_str()) {
            return Err(RegistryError::Revoked {
                id: revocation.id.clone(),
                reason: revocation.reason.clone(),
            });
        }
    }

    let digest = index_digest(bytes.as_bytes());
    let state = RegistryState {
        epoch: index.epoch,
        last_index_sha256: Some(digest.clone()),
    };
    Ok(VerifiedIndex {
        index,
        digest,
        state,
    })
}
