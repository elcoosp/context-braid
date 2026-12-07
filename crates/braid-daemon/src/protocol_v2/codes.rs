//! The M5 §9 error-code constants (`docs/protocol/v2.md` §9) — split from
//! `mod.rs` for the M1 A3 source budget; the path
//! `crate::protocol_v2::codes` is unchanged.

/// Error codes from the M5 registry (`docs/protocol/v2.md` §9). M29 T1: the constants derive from the generated `braid_proto::error_codes` taxonomy (`schema/error_codes.yaml` is the single source of truth); codes are never reused, new codes append within their class (REQ-046).
use braid_proto::error_codes::ErrorCode;

/// Line exceeds the 1 MiB frame limit.
pub const FRAME_LIMIT: u16 = ErrorCode::FrameLimitExceeded.code();
/// Malformed JSON.
pub const MALFORMED_JSON: u16 = ErrorCode::MalformedJson.code();
/// Native-messaging frame limit exceeded.
pub const NATIVE_FRAME_LIMIT: u16 = ErrorCode::NativeMessagingFrameLimitExceeded.code();
/// Unknown envelope kind.
pub const UNKNOWN_KIND: u16 = ErrorCode::UnknownEnvelopeKind.code();
/// Peer credential mismatch (M9 T2: foreign or unverifiable uid).
pub const PEER_CREDENTIAL: u16 = ErrorCode::PeerCredentialMismatch.code();
/// Handshake missing (`session.open` not first).
pub const HANDSHAKE_MISSING: u16 = ErrorCode::HandshakeMissing.code();
/// Method not allowed for the session role.
pub const ROLE_FORBIDDEN: u16 = ErrorCode::RoleForbidden.code();
/// Protocol version unsupported.
pub const VERSION_UNSUPPORTED: u16 = ErrorCode::VersionUnsupported.code();
/// Invalid or undiscovered repo path.
pub const REPO_PATH_INVALID: u16 = ErrorCode::InvalidRepoPath.code();
/// Unknown method or empty required field.
pub const UNKNOWN_METHOD: u16 = ErrorCode::UnknownMethod.code();
/// Invalid config value.
pub const CONFIG_INVALID: u16 = ErrorCode::InvalidConfigValue.code();
/// Params schema violation.
pub const PARAMS_INVALID: u16 = ErrorCode::ParamsInvalid.code();
/// Envelope field type mismatch.
pub const FIELD_MISMATCH: u16 = ErrorCode::FieldMismatch.code();
/// Handler failed (generic, M0 behavior).
pub const HANDLER_FAILED: u16 = ErrorCode::HandlerFailed.code();
/// Dashboard build failed.
pub const DASHBOARD_BUILD: u16 = ErrorCode::DashboardBuildFailed.code();
/// Singleton/state conflict.
pub const STATE_CONFLICT: u16 = ErrorCode::StateConflict.code();
/// Subscription unknown / not found.
pub const SUBSCRIPTION_UNKNOWN: u16 = ErrorCode::SubscriptionUnknown.code();
/// M18 T2: the daemon is in crash-loop safe mode (no sensors, minimal IPC) — only protocol-level, status-read and diagnostic methods are served.
pub const SAFE_MODE: u16 = ErrorCode::SafeMode.code();
