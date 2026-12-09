//! The template engine of the M84 drafting seam
//! (`docs/milestones/M84.md` T1): "Template engine with variables
//! (`{{branch}}`, `{{issue}}`, `{{stats}}`)".
//!
//! Split out of [`crate::draft`] for the M1 A3 source-file budget;
//! re-exported from [`crate::draft`]. Unknown placeholders stay verbatim
//! and are reported — never dropped, never guessed (INV-11: template text
//! is data).

use std::collections::BTreeMap;

use crate::draft::MAX_GROUPS;

/// The template variable map (T1).
#[derive(Debug, Clone, Default)]
pub struct TemplateVars(BTreeMap<String, String>);

impl TemplateVars {
    /// An empty map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets one variable (keys are matched verbatim after trimming).
    pub fn insert(&mut self, key: &str, value: &str) {
        self.0.insert(key.trim().to_string(), value.to_string());
    }

    fn get(&self, key: &str) -> Option<&String> {
        self.0.get(key.trim())
    }
}

/// One template render (T1): the substituted text plus the placeholder
/// names that had no variable (they stay verbatim — never dropped, never
/// guessed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateRender {
    /// The rendered text.
    pub text: String,
    /// Unknown placeholder names, first-appearance order (INV-13-capped).
    pub unresolved: Vec<String>,
}

/// Renders `template` (T1): every `{{name}}` with a matching variable is
/// substituted; unknown placeholders stay verbatim and are reported.
#[must_use]
pub fn render_template(template: &str, vars: &TemplateVars) -> TemplateRender {
    let mut text = String::with_capacity(template.len());
    let mut unresolved: Vec<String> = Vec::new();
    let bytes = template.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let opens = bytes[index] == b'{' && index + 1 < bytes.len() && bytes[index + 1] == b'{';
        if let Some(close) = opens.then(|| template[index + 2..].find("}}")).flatten() {
            let name = template[index + 2..index + 2 + close].trim();
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
                if let Some(value) = vars.get(name) {
                    text.push_str(value);
                } else {
                    // INV-13: the reported-placeholder list is capped; the
                    // placeholder itself stays verbatim (never dropped).
                    if unresolved.len() < MAX_GROUPS && !unresolved.iter().any(|seen| seen == name)
                    {
                        unresolved.push(name.to_string());
                    }
                    text.push_str(&template[index..index + 2 + close + 2]);
                }
                index += 2 + close + 2;
                continue;
            }
        }
        let ch = template[index..].chars().next();
        match ch {
            Some(ch) => {
                text.push(ch);
                index += ch.len_utf8();
            }
            None => break,
        }
    }
    TemplateRender { text, unresolved }
}
