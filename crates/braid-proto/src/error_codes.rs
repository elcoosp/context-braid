//! The error-code taxonomy glue (`docs/milestones/M29.md` T1): the
//! hand-written companion of the generated registry
//! ([`error_codes.gen.rs`], produced by `cargo run -p xtask -- codegen`
//! from `schema/error_codes.yaml`).
//!
//! The taxonomy is the shared error contract of every surface (M29 goal):
//! daemon error envelopes, CLI output and the TS/Swift clients all speak the
//! same coded, actionable errors — every user-visible failure carries its
//! registry code, title, explanation, remedy and doc link (M29 A1), with
//! localized titles/remedies for all seven supported locales (M29 T2,
//! INV-07).
//!
//! REQ-046 (`docs/protocol/v2.md` §10): all error codes come from the §9
//! registry; codes are never reused, new codes append within their class.

// The generated module is compared byte-for-byte by `codegen --check`
// (M6 A1); rustfmt must never reflow it.
#[rustfmt::skip]
#[path = "error_codes.gen.rs"]
mod generated;

pub use generated::{ErrorCode, ErrorRange};

use crate::v2::ProtocolError;

/// Builds a [`ProtocolError`] from the registry: the wire error carries the
/// registry code plus its title, remedy and doc link (M29 A1: every
/// user-visible error shows code + remedy).
#[must_use]
pub fn protocol_error(code: ErrorCode, message: impl Into<String>) -> ProtocolError {
    ProtocolError {
        code: code.code(),
        message: message.into(),
        data: None,
        title: Some(code.title().to_string()),
        remedy: Some(code.remedy().to_string()),
        doc: Some(code.doc().to_string()),
    }
}

/// Builds a [`ProtocolError`] from a numeric code via the registry lookup
/// (the shape legacy string-typed paths produce). Registry codes carry
/// title, remedy and doc; an unknown numeric code keeps its identity
/// without registry fields (REQ-046 makes unknown codes a bug — the missing
/// fields make the gap visible on the wire).
#[must_use]
pub fn protocol_error_from_code(code: u16, message: impl Into<String>) -> ProtocolError {
    match ErrorCode::from_code(code) {
        Some(known) => protocol_error(known, message),
        None => ProtocolError {
            code,
            message: message.into(),
            data: None,
            title: None,
            remedy: None,
            doc: None,
        },
    }
}

/// A coded, user-facing error: any surface printing this shows the registry
/// code, the localized title and the localized remedy (M29 A1). Implements
/// [`std::error::Error`] so `anyhow` preserves it; the daemon downcasts it
/// to recover the typed code (REQ-046: no unknown codes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodedError {
    /// Registry code of the failure.
    pub code: ErrorCode,
    /// Technical context message (stable English, REQ-047).
    pub message: String,
}

impl CodedError {
    /// Creates a coded error for `code` with contextual `message`.
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CodedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (E{} {} — remedy: {})",
            self.message,
            self.code.code(),
            self.code.title(),
            self.code.localized_remedy()
        )
    }
}

impl std::error::Error for CodedError {}

#[cfg(test)]
mod tests {
    use super::{CodedError, ErrorCode, ErrorRange, protocol_error};

    // The tests below pin this acceptance criterion from
    // `docs/milestones/M29.md` (Error taxonomy and user-facing error
    // catalogue, ROADMAP.md §7 Phase A — M29, `UX`, S):
    //
    // > **A1.** Every user-visible error shows code + remedy; no raw
    // > `Error: …` strings reach UI.
    //
    // and task T1 ("Define `ErrorCode` registry (matching M5 ranges) with
    // title, explanation, remedy, doc link").

    /// M29 T1/A1: every registry entry carries non-empty title, explanation,
    /// remedy and doc link, and every code sits inside its M5 §9 range
    /// (E1xxx transport … E5xxx platform, REQ-046).
    #[test]
    fn m29_a1_every_registry_entry_is_complete() {
        for code in ErrorCode::ALL {
            assert!(!code.title().is_empty(), "{}: empty title", code.code());
            assert!(
                !code.explanation().is_empty(),
                "E{}: empty explanation",
                code.code()
            );
            assert!(!code.remedy().is_empty(), "E{}: empty remedy", code.code());
            assert!(
                code.doc().starts_with("docs/"),
                "E{}: doc link must point into the repo docs",
                code.code()
            );
            let expected_range = match code.code() / 1000 {
                1 => ErrorRange::Transport,
                2 => ErrorRange::Auth,
                3 => ErrorRange::Validation,
                4 => ErrorRange::State,
                5 => ErrorRange::Platform,
                // Every registry code is generated inside the M5 §9 ranges;
                // an unexpected class means the generator drifted, so the
                // property fails instead of silently passing.
                other => unreachable!("E{} outside the M5 §9 ranges ({other}xxx)", code.code()),
            };
            assert_eq!(
                code.range(),
                expected_range,
                "E{} range must match its numeric class",
                code.code()
            );
        }
        assert_eq!(
            ErrorCode::ALL.len(),
            25,
            "M5 §9 base 22 codes + the E1005, E4005 and E4006 appends"
        );
    }

    /// M29 T1: the registry is the only code source — lookup round-trips and
    /// unknown codes are rejected (`from_code`).
    #[test]
    fn m29_t1_registry_lookup_round_trips() {
        for code in ErrorCode::ALL {
            assert_eq!(ErrorCode::from_code(code.code()), Some(code));
        }
        assert_eq!(ErrorCode::from_code(9999), None);
    }

    /// M29 A1: a protocol error built from the registry carries code, title,
    /// remedy and doc link on the wire object.
    #[test]
    fn m29_a1_protocol_error_carries_code_and_remedy() {
        let err = protocol_error(ErrorCode::FrameLimitExceeded, "line too large");
        assert_eq!(err.code, 1001);
        assert_eq!(err.title.as_deref(), Some("Frame limit exceeded"));
        assert!(
            err.remedy.as_deref().is_some_and(|r| !r.is_empty()),
            "remedy required"
        );
        assert!(
            err.doc.as_deref().is_some_and(|d| d.starts_with("docs/")),
            "doc required"
        );
        let json = serde_json::to_value(&err).unwrap_or_default();
        assert_eq!(json["code"], 1001);
        assert!(
            json["remedy"].as_str().is_some_and(|r| !r.is_empty()),
            "the wire error must carry the remedy"
        );
    }

    /// M29 A1: the user-facing [`CodedError`] display shows the code and the
    /// remedy (no raw `Error: …` strings reach the UI).
    #[test]
    fn m29_a1_coded_error_display_shows_code_and_remedy() {
        let err = CodedError::new(
            ErrorCode::InvalidRepoPath,
            "'demo' is neither a directory nor a discovered repository",
        );
        let rendered = err.to_string();
        assert!(rendered.contains("E3001"), "code shown: {rendered}");
        assert!(
            rendered.contains("Invalid or undiscovered repository path"),
            "registry title shown: {rendered}"
        );
        assert!(
            rendered.to_lowercase().contains("remedy"),
            "remedy shown: {rendered}"
        );
    }

    /// M29 T2 (INV-07): every code has localized title + remedy in all seven
    /// supported locales; a missing translation falls back to the key, which
    /// this test rejects.
    #[test]
    fn m29_t2_every_code_is_localized_in_seven_locales() {
        const LOCALES: [&str; 7] = ["en", "fr", "de", "es", "ja", "ko", "zh-CN"];
        for code in ErrorCode::ALL {
            for locale in LOCALES {
                let title = code.localized_title_in(locale);
                let remedy = code.localized_remedy_in(locale);
                assert!(
                    !title.contains("errors.") && !title.is_empty(),
                    "E{} missing {locale} title: {title}",
                    code.code()
                );
                assert!(
                    !remedy.contains("errors.") && !remedy.is_empty(),
                    "E{} missing {locale} remedy: {remedy}",
                    code.code()
                );
            }
        }
    }
}
