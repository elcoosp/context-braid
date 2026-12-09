//! The conventions half of the M84 drafting seam
//! (`docs/milestones/M84.md` T1): "repo-specific conventions detected from
//! history and `commitlint` config."
//!
//! Split out of [`crate::draft`] for the M1 A3 source-file budget. The
//! detection reads the bounded commit history (INV-13) and every parseable
//! `commitlint` configuration shape (JSON, YAML, `package.json`, plus a
//! bounded textual scan of the JS config — the file is read as data, never
//! executed, INV-11); the config's `type-enum` wins, history decides
//! everything the config does not say. The public surface re-exports from
//! [`crate::draft`].

use std::collections::BTreeMap;
use std::path::Path;

use crate::draft::{CaseRule, DraftConventions, MAX_GROUPS, ScopeUsage};

/// The history-walk cap (INV-13): conventions read at most this many
/// commit subjects.
pub(crate) const HISTORY_CAP: usize = 200;

/// The default Conventional Commits type set (T1 fallback when neither the
/// commitlint config nor the history pins an enum).
pub(crate) const DEFAULT_TYPE_ENUM: [&str; 10] = [
    "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "test", "revert",
];

/// Detects the repo's drafting conventions (T1): commitlint config first,
/// bounded history second.
///
/// # Errors
///
/// [`anyhow::Error`] when the path is not a usable repository.
pub fn detect_conventions(repo_path: &Path) -> anyhow::Result<DraftConventions> {
    let repo = gix::discover(repo_path)?;
    let subjects = history_subjects(&repo)?;
    let config_types = commitlint_type_enum(repo_path);
    let parsed: Vec<(String, Option<String>, String)> = subjects
        .iter()
        .filter_map(|subject| parse_subject(subject))
        .collect();
    let conventional = parsed.len();
    let ratio = f64::from(u32::try_from(conventional).unwrap_or(0))
        / f64::from(u32::try_from(subjects.len().max(1)).unwrap_or(1));

    // T1: the config's type-enum wins; else observed types (when history
    // is mostly conventional); else the standard set.
    let type_enum = config_types.unwrap_or_else(|| {
        if ratio >= 0.6 {
            observed_types(&parsed)
        } else {
            DEFAULT_TYPE_ENUM.iter().map(|t| (*t).to_string()).collect()
        }
    });
    let mut type_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (kind, _, _) in &parsed {
        *type_counts.entry(kind.as_str()).or_insert(0) += 1;
    }
    let default_type = type_counts
        .iter()
        .max_by_key(|(_, count)| **count)
        .map_or("feat", |(kind, _)| *kind)
        .to_string();

    // Scope usage (T1): the conventional subjects decide.
    let scoped = parsed
        .iter()
        .filter(|(_, scope, _)| scope.is_some())
        .count();
    let usage_ratio = f64::from(u32::try_from(scoped).unwrap_or(0))
        / f64::from(u32::try_from(conventional.max(1)).unwrap_or(1));
    let scope_usage = if conventional == 0 {
        ScopeUsage::Never
    } else if usage_ratio >= 0.8 {
        ScopeUsage::Always
    } else if usage_ratio < 0.2 {
        ScopeUsage::Never
    } else {
        ScopeUsage::Optional
    };
    let mut scope_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, scope, _) in &parsed {
        if let Some(scope) = scope {
            *scope_counts.entry(scope.as_str()).or_insert(0) += 1;
        }
    }
    let mut scope_hints: Vec<(usize, &str)> =
        scope_counts.into_iter().map(|(s, c)| (c, s)).collect();
    scope_hints.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let scope_hints: Vec<String> = scope_hints
        .into_iter()
        .take(MAX_GROUPS)
        .map(|(_, scope)| scope.to_string())
        .collect();

    // Subject case + period (T1): dominant style wins, near-ties keep the
    // summarizer's phrasing (Preserve).
    let lower = parsed.iter().filter(|(_, _, d)| starts_lower(d)).count();
    let upper = parsed.iter().filter(|(_, _, d)| starts_upper(d)).count();
    let subject_case = if conventional == 0 {
        CaseRule::Preserve
    } else if f64::from(u32::try_from(lower).unwrap_or(0))
        / f64::from(u32::try_from(conventional).unwrap_or(1))
        >= 0.8
    {
        CaseRule::Lower
    } else if f64::from(u32::try_from(upper).unwrap_or(0))
        / f64::from(u32::try_from(conventional).unwrap_or(1))
        >= 0.8
    {
        CaseRule::Upper
    } else {
        CaseRule::Preserve
    };
    let period = parsed.iter().filter(|(_, _, d)| d.ends_with('.')).count();
    let subject_period = conventional > 0
        && f64::from(u32::try_from(period).unwrap_or(0))
            / f64::from(u32::try_from(conventional).unwrap_or(1))
            >= 0.8;

    // T1: the 90th-percentile subject length, clamped to [40, 72].
    let mut lengths: Vec<usize> = subjects.iter().map(|s| s.chars().count()).collect();
    lengths.sort_unstable();
    let p90 = lengths
        .get(lengths.len() * 9 / 10)
        .copied()
        .unwrap_or(72)
        .clamp(40, 72);

    Ok(DraftConventions {
        type_enum,
        default_type,
        scope_usage,
        subject_case,
        subject_period,
        max_subject_len: p90,
        scope_hints,
    })
}

/// Reads up to [`HISTORY_CAP`] commit subjects from `HEAD` (INV-13).
fn history_subjects(repo: &gix::Repository) -> anyhow::Result<Vec<String>> {
    // An empty repository has no history — the conventions fall back to
    // their defaults.
    let Ok(head) = repo.head_id() else {
        return Ok(Vec::new());
    };
    let walk = repo.rev_walk([head]).all()?;
    let mut subjects = Vec::new();
    for info in walk.flatten().take(HISTORY_CAP) {
        if let Ok(commit) = repo
            .find_object(info.id)
            .and_then(gix::Object::try_into_commit)
            && let Ok(message) = commit.message()
        {
            let summary = message.summary().to_string();
            if !summary.is_empty() {
                subjects.push(summary);
            }
        }
    }
    Ok(subjects)
}

/// Splits one subject into `(type, scope, description)` when it is
/// conventional; types normalize lowercase (history may shout them).
fn parse_subject(subject: &str) -> Option<(String, Option<String>, String)> {
    let (head, description) = subject.split_once(": ")?;
    let head = head.trim_end_matches('!');
    let (kind, scope) = if let Some(open) = head.find('(')
        && head.ends_with(')')
        && open > 0
    {
        let scope = &head[open + 1..head.len() - 1];
        (head[..open].to_string(), Some(scope.to_string()))
    } else {
        (head.to_string(), None)
    };
    let kind_lower = kind.to_lowercase();
    // The type token must look like a type word (letters/hyphens only) so
    // prose before a colon never parses as a type.
    if kind_lower.is_empty()
        || !kind_lower
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit())
        || !kind_lower.bytes().any(|b| b.is_ascii_lowercase())
    {
        return None;
    }
    if description.is_empty() {
        return None;
    }
    Some((kind_lower, scope, description.to_string()))
}

/// The observed types, heaviest first (T1 fallback), capped like the enum.
fn observed_types(parsed: &[(String, Option<String>, String)]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (kind, _, _) in parsed {
        *counts.entry(kind.as_str()).or_insert(0) += 1;
    }
    let mut ranked: Vec<(usize, &str)> = counts.into_iter().map(|(k, c)| (c, k)).collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    ranked
        .into_iter()
        .take(DEFAULT_TYPE_ENUM.len())
        .map(|(_, kind)| kind.to_string())
        .collect()
}

fn starts_lower(description: &str) -> bool {
    description.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
}

fn starts_upper(description: &str) -> bool {
    description.starts_with(|c: char| c.is_ascii_uppercase())
}

/// Extracts the `type-enum` list from every parseable commitlint config
/// shape (T1): JSON/YAML files and `package.json`'s `commitlint` key are
/// parsed as data; the JS config is scanned textually (bounded, total) —
/// the file is never executed (INV-11). `None` when no config pins an
/// enum.
fn commitlint_type_enum(repo_path: &Path) -> Option<Vec<String>> {
    const JSON_SHAPES: [&str; 2] = [".commitlintrc.json", "commitlint.config.json"];
    const YAML_SHAPES: [&str; 3] = [".commitlintrc", ".commitlintrc.yaml", ".commitlintrc.yml"];
    const JS_SHAPES: [&str; 5] = [
        "commitlint.config.js",
        "commitlint.config.mjs",
        "commitlint.config.cjs",
        "commitlint.config.ts",
        ".commitlintrc.js",
    ];
    for name in JSON_SHAPES {
        let path = repo_path.join(name);
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(types) = type_enum_from_value(&value)
        {
            return Some(types);
        }
    }
    for name in YAML_SHAPES {
        let path = repo_path.join(name);
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(value) = serde_yaml_ng::from_str::<serde_json::Value>(&text)
            && let Some(types) = type_enum_from_value(&value)
        {
            return Some(types);
        }
    }
    if let Ok(text) = std::fs::read_to_string(repo_path.join("package.json"))
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(commitlint) = value.get("commitlint")
        && let Some(types) = type_enum_from_value(commitlint)
    {
        return Some(types);
    }
    for name in JS_SHAPES {
        let path = repo_path.join(name);
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Some(types) = type_enum_from_js(&text)
        {
            return Some(types);
        }
    }
    None
}

/// Pulls the `type-enum` string list out of a parsed JSON/YAML config
/// document (`rules.type-enum = [severity, "always", [types…]]`).
fn type_enum_from_value(value: &serde_json::Value) -> Option<Vec<String>> {
    let rules = value.get("rules")?;
    let rule = rules.get("type-enum")?;
    let parts = rule.as_array()?;
    let types = parts.iter().find_map(|part| {
        let items = part.as_array()?;
        let strings: Vec<String> = items
            .iter()
            .filter_map(|item| item.as_str().map(String::from))
            .collect();
        (!strings.is_empty()).then_some(strings)
    })?;
    normalized_type_list(&types)
}

/// Bounded textual `type-enum` extraction from a JS config (T1): the file
/// is data, never executed (INV-11); the scan is total and capped.
fn type_enum_from_js(text: &str) -> Option<Vec<String>> {
    let marker = text.find("type-enum")?;
    let window = &text[marker..(marker + 4096).min(text.len())];
    let always = window.find("always")?;
    let rest = &window[always..];
    let open = rest.find('[')?;
    let mut types: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut escape = false;
    for ch in rest[open..].chars().skip(1) {
        if types.len() > DEFAULT_TYPE_ENUM.len() || current.len() > 64 {
            break; // INV-13: bounded scan
        }
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '\'' || ch == '"' {
                types.push(std::mem::take(&mut current));
                in_string = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => in_string = true,
            ']' => break,
            _ => {}
        }
    }
    normalized_type_list(&types)
}

/// Trims and dedups a candidate type list (T1): empty or over-long tokens
/// drop, order is preserved, the list is INV-13-capped.
fn normalized_type_list(types: &[String]) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for kind in types {
        let kind = kind.trim().to_lowercase();
        if kind.is_empty()
            || kind.len() > 24
            || out.contains(&kind)
            || !kind
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit())
        {
            continue;
        }
        out.push(kind);
        if out.len() >= DEFAULT_TYPE_ENUM.len() {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}
