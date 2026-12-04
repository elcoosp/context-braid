//! System-locale detection feeding the rust-i18n catalogs (INV-07: user-facing
//! strings are localized).

use std::sync::OnceLock;

/// Initializes the localized-string locale from the operating system once per
/// process (falls back to `en` for unknown locales).
pub fn init_system_locale() {
    static LOCALE: OnceLock<&'static str> = OnceLock::new();
    let chosen = *LOCALE.get_or_init(|| {
        let raw = sys_locale::get_locale().unwrap_or_else(|| "en".to_string());
        let lower = raw.replace('_', "-").to_lowercase();
        if lower.starts_with("zh") {
            "zh-CN"
        } else if lower.starts_with("fr") {
            "fr"
        } else if lower.starts_with("de") {
            "de"
        } else if lower.starts_with("es") {
            "es"
        } else if lower.starts_with("ja") {
            "ja"
        } else if lower.starts_with("ko") {
            "ko"
        } else {
            "en"
        }
    });
    rust_i18n::set_locale(chosen);
}
