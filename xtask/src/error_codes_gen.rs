//! Error-code registry generation (M29 T1): `schema/error_codes.yaml` is the
//! single source of truth; `cargo run -p xtask -- codegen` emits the Rust
//! enum (`crates/braid-proto/src/error_codes.gen.rs`), the 7-locale catalogs
//! (`crates/braid-proto/locales/*.yml`), the TS constants
//! (`packages/client/src/generated/error-codes.ts`) and the Swift enum for
//! the future app shell (`schema/generated/ErrorCodes.swift`). The M5 §9
//! ranges and REQ-046 (codes come from the registry, new codes append) are
//! validated here so a bad registry cannot compile.

use anyhow::{Context, Result, bail};
use braid_model::datafile::{self, YamlNode};
use std::fmt::Write as _;
use std::path::Path;

/// The supported locales and the registry field suffixes carrying their
/// localized title/remedy (M29 T2: entries in all seven locales, INV-07).
pub const LOCALES: [(&str, &str, &str); 7] = [
    ("en", "title", "remedy"),
    ("fr", "title_fr", "remedy_fr"),
    ("de", "title_de", "remedy_de"),
    ("es", "title_es", "remedy_es"),
    ("ja", "title_ja", "remedy_ja"),
    ("ko", "title_ko", "remedy_ko"),
    ("zh-CN", "title_zh-CN", "remedy_zh-CN"),
];

/// One validated registry entry.
#[derive(Debug, Clone)]
pub struct RegistryEntry {
    /// Registry id as written (`E1001`).
    pub id: String,
    /// Numeric wire code (`1001`).
    pub code: u16,
    /// M5 §9 range class (`transport` … `platform`).
    pub range: String,
    /// Rust variant name derived from the code (`FrameLimitExceeded`).
    pub variant: String,
    /// Swift case name (`frameLimitExceeded`).
    pub swift_case: String,
    /// English registry fields.
    pub title: String,
    pub explanation: String,
    pub remedy: String,
    pub doc: String,
    /// Localized title/remedy per locale, in [`LOCALES`] order.
    pub localized: Vec<(String, String, String)>,
}

/// The parsed and validated registry.
#[derive(Debug, Clone)]
pub struct Registry {
    /// Entries in ascending code order.
    pub entries: Vec<RegistryEntry>,
}

impl Registry {
    /// Loads and validates `schema/error_codes.yaml` under `repo_root`.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read or any validation rule
    /// fails (duplicate codes, wrong range, missing fields, non-conforming
    /// locale coverage).
    pub fn load(repo_root: &Path) -> Result<Self> {
        let path = repo_root.join("schema/error_codes.yaml");
        let source = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let doc = datafile::parse(&source).map_err(|err| anyhow::anyhow!("{err}"))?;
        let items = doc
            .get("registry")
            .and_then(YamlNode::as_sequence)
            .ok_or_else(|| {
                anyhow::anyhow!("schema/error_codes.yaml: missing `registry:` sequence")
            })?;
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            entries.push(parse_entry(item)?);
        }
        entries.sort_by_key(|entry| entry.code);
        validate(&entries)?;
        Ok(Self { entries })
    }

    /// The English catalog row for one code (registry YAML remains the wire
    /// source for titles/remedies). Only the generator's own tests need the
    /// per-code lookup, so it ships under `#[cfg(test)]`.
    #[cfg(test)]
    #[must_use]
    pub fn entry(&self, code: u16) -> Option<&RegistryEntry> {
        self.entries.iter().find(|entry| entry.code == code)
    }
}

/// Derives the Rust variant name (`E1001` + title → `FrameLimitExceeded`
/// style `PascalCase` from the snake-ish field text is not used; the variant
/// comes from the explicit `variant` field).
fn parse_entry(item: &YamlNode) -> Result<RegistryEntry> {
    let field = |name: &str| -> Result<String> {
        item.get(name)
            .and_then(YamlNode::as_scalar)
            .map(str::to_string)
            .ok_or_else(|| anyhow::anyhow!("registry entry missing `{name}`"))
    };
    let id = field("code")?;
    let digits = id
        .strip_prefix('E')
        .ok_or_else(|| anyhow::anyhow!("registry code `{id}` must look like `Ennnn` (M5 §9)"))?;
    let code: u16 = digits
        .parse()
        .map_err(|_| anyhow::anyhow!("registry code `{id}` must be numeric after `E`"))?;
    if digits.len() != 4 {
        bail!("registry code `{id}` must be `Ennnn` (4 digits)");
    }
    let variant = field("variant")?;
    let swift_case = variant
        .chars()
        .enumerate()
        .map(|(index, c)| {
            if index == 0 {
                c.to_ascii_lowercase()
            } else {
                c
            }
        })
        .collect::<String>();
    let mut localized = Vec::with_capacity(LOCALES.len());
    for (locale, title_field, remedy_field) in LOCALES {
        localized.push((
            locale.to_string(),
            field(title_field)?,
            field(remedy_field)?,
        ));
    }
    Ok(RegistryEntry {
        id,
        code,
        range: field("range")?,
        variant,
        swift_case,
        title: field("title")?,
        explanation: field("explanation")?,
        remedy: field("remedy")?,
        doc: field("doc")?,
        localized,
    })
}

/// Validates the M5 §9 contracts over the whole registry.
fn validate_entry(entry: &RegistryEntry) -> Result<()> {
    const RANGES: [&str; 5] = ["transport", "auth", "validation", "state", "platform"];
    if !RANGES.contains(&entry.range.as_str()) {
        bail!(
            "E{}: range `{}` is not one of {RANGES:?}",
            entry.code,
            entry.range
        );
    }
    let class = entry.code / 1000;
    let expected = match entry.range.as_str() {
        "transport" => 1,
        "auth" => 2,
        "validation" => 3,
        "state" => 4,
        "platform" => 5,
        _ => 0,
    };
    if class != expected {
        bail!(
            "E{}: range `{}` must match the numeric class ({}xxx)",
            entry.code,
            entry.range,
            expected
        );
    }
    if !entry.doc.starts_with("docs/") {
        bail!("E{}: doc link must point into the repo docs", entry.code);
    }
    for (name, value) in [
        ("title", &entry.title),
        ("explanation", &entry.explanation),
        ("remedy", &entry.remedy),
    ] {
        if value.trim().is_empty() {
            bail!("E{}: empty {name}", entry.code);
        }
    }
    for (locale, title, remedy) in &entry.localized {
        if title.trim().is_empty() || remedy.trim().is_empty() {
            bail!("E{}: empty localized title/remedy for {locale}", entry.code);
        }
    }
    Ok(())
}

/// Validates the whole registry: duplicates, per-entry contracts, ordering and the M5 base coverage (REQ-046).
fn validate(entries: &[RegistryEntry]) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for entry in entries {
        if !seen.insert(entry.code) {
            bail!(
                "duplicate registry code E{} (codes are never reused, REQ-046)",
                entry.code
            );
        }
        validate_entry(entry)?;
    }
    // REQ-046: codes are never reused and new codes append within their
    // class — the registry must be strictly ascending across class bounds.
    for window in entries.windows(2) {
        if window[0].code >= window[1].code {
            bail!(
                "registry codes must be strictly ascending; E{} is not before E{}",
                window[0].code,
                window[1].code
            );
        }
    }
    if entries.len() < 22 {
        bail!(
            "the M5 §9 base registry defines 22 codes; found {} — entries are missing",
            entries.len()
        );
    }
    Ok(())
}

/// The generated Rust module: enum, const lookups and the localized
/// accessors backed by `rust-i18n` (M29 T1/T2).
pub fn rust_module(registry: &Registry) -> String {
    let mut out = String::with_capacity(16_000);
    out.push_str(
        "//! GENERATED by `cargo run -p xtask -- codegen` from `schema/error_codes.yaml`
",
    );
    out.push_str(
        "//! (M29 T1) — do not edit; regenerate instead. The registry mirrors
",
    );
    out.push_str(
        "//! `docs/protocol/v2.md` §9 (M5): codes are never reused, new codes append
//! within their class (REQ-046).

",
    );
    out.push_str(
        "/// The M5 §9 error range classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorRange {
",
    );
    for (name, _) in range_variants() {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "    {name},");
    }
    out.push_str(
        "}

impl ErrorRange {
    /// The wire/doc name of the range.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
",
    );
    for (name, wire) in range_variants() {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "            Self::{name} => \"{wire}\",");
    }
    out.push_str(
        "        }
    }
}

",
    );
    out.push_str(
        "/// The coded error taxonomy shared by every surface (M29 T1, generated
/// from `schema/error_codes.yaml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    /// {} — {} ({}): {}
    {},",
            entry.id, entry.title, entry.range, entry.explanation, entry.variant
        );
    }
    // String writes are infallible (std::fmt::Write on String).
    let _ = writeln!(
        out,
        "}}

impl ErrorCode {{
    /// Every registry code, in ascending order (M5 §9 + appends).
    pub const ALL: [ErrorCode; {}] = [
",
        registry.entries.len()
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "        Self::{},", entry.variant);
    }
    out.push_str(
        "    ];

    /// The numeric wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => {},",
            entry.variant, entry.code
        );
    }
    out.push_str(
        "        }
    }

    /// The M5 §9 range class.
    #[must_use]
    pub const fn range(self) -> ErrorRange {
        match self {
",
    );
    // Grouped arms keep clippy::match_same_arms quiet on uniform values.
    let mut grouped: Vec<(&str, Vec<&str>)> = Vec::new();
    for entry in &registry.entries {
        match grouped
            .iter_mut()
            .find(|(value, _)| *value == entry.range.as_str())
        {
            Some((_, variants)) => variants.push(entry.variant.as_str()),
            None => grouped.push((entry.range.as_str(), vec![entry.variant.as_str()])),
        }
    }
    for (range, variants) in &grouped {
        let joined = variants
            .iter()
            .map(|v| format!("Self::{v}"))
            .collect::<Vec<_>>()
            .join(" | ");
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            {joined} => ErrorRange::{},",
            pascal(range)
        );
    }
    out.push_str(
        "        }
    }

    /// The registry title (stable English).
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => {:?},",
            entry.variant, entry.title
        );
    }
    out.push_str(
        "        }
    }

    /// The registry explanation (stable English).
    #[must_use]
    pub const fn explanation(self) -> &'static str {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => {:?},",
            entry.variant, entry.explanation
        );
    }
    out.push_str(
        "        }
    }

    /// The registry remedy (stable English).
    #[must_use]
    pub const fn remedy(self) -> &'static str {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => {:?},",
            entry.variant, entry.remedy
        );
    }
    out.push_str(
        "        }
    }

    /// The documentation link for the code.
    #[must_use]
    pub const fn doc(self) -> &'static str {
        match self {
",
    );
    let mut docs: Vec<(&str, Vec<&str>)> = Vec::new();
    for entry in &registry.entries {
        match docs.iter_mut().find(|(value, _)| *value == entry.doc) {
            Some((_, variants)) => variants.push(entry.variant.as_str()),
            None => docs.push((&entry.doc, vec![entry.variant.as_str()])),
        }
    }
    for (value, variants) in &docs {
        let joined = variants
            .iter()
            .map(|v| format!("Self::{v}"))
            .collect::<Vec<_>>()
            .join(" | ");
        // Grouped arms keep clippy::match_same_arms quiet on uniform values.
        // String writes are infallible (std::fmt::Write on String). The
        // trailing comma is required once the registry carries more than one
        // distinct doc link (M54: `E4005` points at `docs/asp.md`).
        let _ = writeln!(out, "            {joined} => {value:?},");
    }
    out.push_str(
        "        }
    }

    /// Looks a numeric wire code up in the registry (REQ-046: unknown
    /// codes are a bug — callers fall back to the generic handler code).
    #[must_use]
    pub fn from_code(code: u16) -> Option<Self> {
        match code {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            {} => Some(Self::{}),",
            entry.code, entry.variant
        );
    }
    out.push_str(
        "            _ => None,
        }
    }

    /// The localized title in the process locale (INV-07).
    #[must_use]
    pub fn localized_title(self) -> String {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => rust_i18n::t!(\"errors.{}.title\").to_string(),",
            entry.variant, entry.id
        );
    }
    out.push_str(
        "        }
    }

    /// The localized title in `locale` (M29 T2).
    #[must_use]
    pub fn localized_title_in(self, locale: &str) -> String {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => crate::_rust_i18n_translate(locale, \"errors.{}.title\").to_string(),",
            entry.variant, entry.id
        );
    }
    out.push_str(
        "        }
    }

    /// The localized remedy in the process locale (INV-07).
    #[must_use]
    pub fn localized_remedy(self) -> String {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => rust_i18n::t!(\"errors.{}.remedy\").to_string(),",
            entry.variant, entry.id
        );
    }
    out.push_str(
        "        }
    }

    /// The localized remedy in `locale` (M29 T2).
    #[must_use]
    pub fn localized_remedy_in(self, locale: &str) -> String {
        match self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "            Self::{} => crate::_rust_i18n_translate(locale, \"errors.{}.remedy\").to_string(),",
            entry.variant, entry.id
        );
    }
    out.push_str(
        "        }
    }
}
",
    );
    out
}

/// The (variant, wire-name) pairs of the range enum.
const fn range_variants() -> [(&'static str, &'static str); 5] {
    [
        ("Transport", "transport"),
        ("Auth", "auth"),
        ("Validation", "validation"),
        ("State", "state"),
        ("Platform", "platform"),
    ]
}

/// `transport` → `Transport`.
fn pascal(range: &str) -> String {
    let mut out = String::with_capacity(range.len());
    let mut upper = true;
    for c in range.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// One locale catalog file (flat dot-keys with quoted values, the same
/// shape the daemon catalogs use — `_version: 1`).
pub fn locale_catalog(registry: &Registry, locale: &str) -> String {
    let mut out = String::with_capacity(8_000);
    out.push_str(
        "# GENERATED by `cargo run -p xtask -- codegen` from `schema/error_codes.yaml`
",
    );
    out.push_str(
        "# (M29 T2, INV-07) — do not edit; regenerate instead.
_version: 1
",
    );
    for entry in &registry.entries {
        let Some((_, title, remedy)) = entry
            .localized
            .iter()
            .find(|(entry_locale, _, _)| entry_locale == locale)
        else {
            continue;
        };
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "errors.{}.title: {}
errors.{}.remedy: {}",
            entry.id,
            js_string(title),
            entry.id,
            js_string(remedy)
        );
    }
    out
}

/// The generated TS constants module for `@context-braid/client`.
pub fn ts_module(registry: &Registry) -> String {
    let mut out = String::with_capacity(8_000);
    out.push_str(
        "// Generated by `cargo run -p xtask -- codegen` from schema/error_codes.yaml
// (M29 T1) — do not edit. Registry mirrors docs/protocol/v2.md §9.

",
    );
    out.push_str(
        "export interface ErrorCodeInfo {
  readonly id: string;
  readonly code: number;
  readonly range: string;
  readonly title: string;
  readonly explanation: string;
  readonly remedy: string;
  readonly doc: string;
}

",
    );
    out.push_str(
        "export const ERROR_CODES: readonly ErrorCodeInfo[] = [
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "  {{ id: \"{}\", code: {}, range: \"{}\", title: {}, explanation: {}, remedy: {}, doc: {} }},",
            entry.id,
            entry.code,
            entry.range,
            js_string(&entry.title),
            js_string(&entry.explanation),
            js_string(&entry.remedy),
            js_string(&entry.doc)
        );
    }
    out.push_str(
        "] as const;

export type ErrorCodeId = (typeof ERROR_CODES)[number][\"id\"];

",
    );
    out.push_str(
        "export function errorCodeByCode(code: number): ErrorCodeInfo | undefined {
  return ERROR_CODES.find((entry) => entry.code === code);
}
",
    );
    out
}

/// The generated Swift enum for the native app shell (M90 consumes it).
pub fn swift_module(registry: &Registry) -> String {
    let mut out = String::with_capacity(8_000);
    out.push_str(
        "// Generated by `cargo run -p xtask -- codegen` from schema/error_codes.yaml
// (M29 T1) — do not edit. Registry mirrors docs/protocol/v2.md §9.

",
    );
    out.push_str(
        "public enum ErrorCode: UInt16, CaseIterable, Sendable {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "  case {} = {}", entry.swift_case, entry.code);
    }
    out.push_str(
        "
  public var id: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return \"{}\"",
            entry.swift_case, entry.id
        );
    }
    out.push_str(
        "    }
  }

  public var range: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return \"{}\"",
            entry.swift_case, entry.range
        );
    }
    out.push_str(
        "    }
  }

  public var title: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return {}",
            entry.swift_case,
            js_string(&entry.title)
        );
    }
    out.push_str(
        "    }
  }

  public var explanation: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return {}",
            entry.swift_case,
            js_string(&entry.explanation)
        );
    }
    out.push_str(
        "    }
  }

  public var remedy: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return {}",
            entry.swift_case,
            js_string(&entry.remedy)
        );
    }
    out.push_str(
        "    }
  }

  public var doc: String {
    switch self {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(
            out,
            "    case .{}: return {}",
            entry.swift_case,
            js_string(&entry.doc)
        );
    }
    out.push_str(
        "    }
  }

  public static func from(code: UInt16) -> ErrorCode? {
    switch code {
",
    );
    for entry in &registry.entries {
        // String writes are infallible (std::fmt::Write on String).
        let _ = writeln!(out, "    case {}: return .{}", entry.code, entry.swift_case);
    }
    out.push_str(
        "    default: return nil
    }
  }
}
",
    );
    out
}

/// JSON/TS string literal with the escapes the registry texts need.
fn js_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::{LOCALES, Registry, RegistryEntry, parse_entry, validate, validate_entry};
    use braid_model::datafile::{self, YamlNode};

    /// The registry parses and validates (M29 T1 contract shared with the
    /// generator); every entry carries the full 7-locale coverage (M29 T2).
    #[test]
    fn committed_registry_loads_and_validates() {
        // xtask sits at <repo-root>/xtask, so the manifest's parent is the
        // repo root that holds `schema/error_codes.yaml`.
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map_or_else(
                || std::path::PathBuf::from("."),
                std::path::Path::to_path_buf,
            );
        match Registry::load(&repo_root) {
            Ok(registry) => {
                assert!(
                    registry.entries.len() >= 22,
                    "M5 §9 base registry must be present"
                );
                for entry in &registry.entries {
                    assert_eq!(entry.localized.len(), LOCALES.len());
                }
                assert!(registry.entry(1001).is_some());
                assert!(registry.entry(5003).is_some());
            }
            Err(err) => {
                assert!(err.to_string().is_empty(), "registry load failed: {err}");
            }
        }
    }

    /// REQ-046: duplicate codes are rejected.
    #[test]
    fn duplicate_codes_are_rejected() {
        let mut base = "code: E1001
range: transport
variant: FrameLimitExceeded
title: t
explanation: e
remedy: r
doc: docs/protocol/v2.md
"
        .to_string();
        let locale_rows: String = LOCALES
            .iter()
            .filter(|(locale, _, _)| locale != &"en")
            .map(|(locale, _, _)| {
                format!(
                    "title_{locale}: t
remedy_{locale}: r
"
                )
            })
            .collect();
        base.push_str(&locale_rows);
        let item = datafile::parse(&base).unwrap_or(YamlNode::Mapping(Vec::new()));
        let entry = match parse_entry(&item) {
            Ok(entry) => entry,
            Err(err) => {
                assert!(err.to_string().is_empty(), "entry parse failed: {err}");
                return;
            }
        };
        let report = match validate(&[entry.clone(), entry]) {
            Ok(()) => "duplicate codes were accepted".to_string(),
            Err(err) => err.to_string(),
        };
        assert!(report.contains("never reused"), "{report}");
    }

    /// M5 §9: a code outside its class range is rejected.
    #[test]
    fn range_class_mismatch_is_rejected() {
        let mut entry = RegistryEntry {
            id: "E1001".into(),
            code: 1001,
            range: "auth".into(),
            variant: "FrameLimitExceeded".into(),
            swift_case: "frameLimitExceeded".into(),
            title: "t".into(),
            explanation: "e".into(),
            remedy: "r".into(),
            doc: "docs/protocol/v2.md".into(),
            localized: LOCALES
                .iter()
                .map(|(locale, _, _)| (locale.to_string(), "t".into(), "r".into()))
                .collect(),
        };
        let report = match validate_entry(&entry) {
            Ok(()) => "auth range accepted 1xxx".to_string(),
            Err(err) => err.to_string(),
        };
        assert!(report.contains("numeric class"), "{report}");
        entry.range = "transport".into();
        assert!(validate_entry(&entry).is_ok(), "transport accepts 1xxx");
    }
}
