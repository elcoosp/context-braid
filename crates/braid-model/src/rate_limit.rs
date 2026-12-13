//! The M193 usage-limit and rate-limit awareness model
//! (`docs/milestones/M193.md` T1/T2/T3): the locale-aware limit-banner
//! parser, the per-platform reset schedule with once-semantics, and the
//! T2 hand-off suggestion shape.
//!
//! > **T1.** Adapter signals for limit banners with parsed reset
//! > time/timezone (locale-aware); needs_attention kind `rate_limit`.
//! > **T2.** Notification when limits reset; cockpit badge; suggest
//! > hand-off to another agent.
//! > **T3.** Persist per-platform reset schedule locally.
//!
//! > **A1.** Fixtures for each supported platform yield correct reset
//! > timestamps in multiple locales (pinned by
//! > `tests/rate_limit_vectors.rs`).
//! > **A2.** A reset notification fires once at the right time (pinned
//! > by `braid-daemon/tests/rate_limit.rs`).
//!
//! The banner detection runs over the adapter-visible text the daemon
//! already receives (title + snippet, the M41 adapter wave's status
//! surface) — untrusted content is data, never instructions (INV-11/
//! INV-12). Parsing is pure civil-day arithmetic over the caller's
//! `(observed_at_ms, utc_offset_seconds)`: no wall clock, no locale
//! database, deterministic everywhere (the M2 crate boundary). The
//! once-semantics is the INV-14 exactly-once rule carried to resets: a
//! reset fires one notification, and the fired marks survive a restart
//! through the T3 persistence document.

use crate::anomaly::Suggestion;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The locale tags the banner parser recognizes (the M15 i18n set).
pub const SUPPORTED_LOCALES: &[&str] = &["en", "fr", "de", "es", "ja", "ko", "zh-CN"];

/// One limit-banner detection rule: the locale tag plus the marker
/// phrases that identify a usage/rate-limit banner in that locale (the
/// M41/M42 adapter waves' surfaces, fixture-driven — A1).
const BANNER_MARKERS: &[(&str, &[&str])] = &[
    (
        "en",
        &["usage limit", "limit reached", "usage cap", "rate limit"],
    ),
    (
        "fr",
        &["limite d'utilisation", "limite atteinte", "quota atteint"],
    ),
    ("de", &["limit erreicht", "nutzungslimit", "dein limit"]),
    (
        "es",
        &[
            "has alcanzado el límite",
            "límite alcanzado",
            "se agotó el límite",
        ],
    ),
    ("ja", &["利用制限", "使用量制限", "レート制限"]),
    ("ko", &["사용량 한도", "사용량 제한", "한도에 도달"]),
    (
        "zh-CN",
        &["用量已达上限", "用量达到上限", "已达使用上限", "速率限制"],
    ),
];

/// One reset time-of-day parsed out of a banner (24-hour components).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResetTimeOfDay {
    /// Hour in local wall time (0–23).
    pub hour: u8,
    /// Minute (0–59).
    pub minute: u8,
}

/// One parsed limit notice (T1): the platform, the reset epoch-ms in
/// UTC (the *next* occurrence of the banner's time-of-day strictly after
/// the observation, in the given offset), the raw reset text and the
/// locale the banner was recognized in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RateLimitNotice {
    /// The agent platform the banner was observed on (the registry id).
    pub platform: String,
    /// The reset epoch-ms (UTC).
    pub reset_at_ms: u64,
    /// The raw time fragment the parser recognized (audit surface).
    pub raw_reset_text: String,
    /// The locale tag the banner was matched in.
    pub locale: String,
}

/// The outcome of one schedule observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObserveOutcome {
    /// The platform newly entered a limit state.
    New,
    /// The reset time moved (a new banner superseded the old one).
    Updated,
    /// The banner repeats the known reset time.
    Unchanged,
}

/// One due reset the guard surfaces (T2: "Notification when limits
/// reset").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResetDue {
    /// The platform whose limit reset.
    pub platform: String,
    /// The reset epoch-ms that came due.
    pub reset_at_ms: u64,
}

/// The per-platform reset schedule (T1/T3). `BTreeMap` keyed by the
/// platform id for a deterministic persistence document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RateLimitSchedule {
    /// Platform → the pending reset (absent when not limited).
    pub pending: BTreeMap<String, PendingReset>,
}

/// One platform's pending reset state (T3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PendingReset {
    /// The reset epoch-ms (UTC).
    pub reset_at_ms: u64,
    /// When the limit banner was observed (epoch-ms).
    pub noticed_at_ms: u64,
    /// The locale tag the banner was matched in.
    pub locale: String,
    /// Whether the reset notification already fired (T2 once-semantics,
    /// INV-14 — the mark survives the T3 persistence round trip).
    pub fired: bool,
}

/// Scans `text` for a usage/rate-limit banner and returns the locale tag
/// it matched (T1: "Adapter signals for limit banners"). Pure text scan;
/// untrusted content is data (INV-11).
#[must_use]
pub fn detect_limit_banner(text: &str) -> Option<&'static str> {
    let lowered = text.to_lowercase();
    for (locale, markers) in BANNER_MARKERS {
        if markers.iter().any(|marker| lowered.contains(marker)) {
            return Some(locale);
        }
    }
    None
}

/// Parses the reset time-of-day out of a banner in `locale` (T1:
/// "parsed reset time/timezone (locale-aware)"). Recognizes the locale's
/// common clock shapes:
/// - `en`: 12-hour `3:00 PM`, `3 PM`;
/// - `fr`: `15 h 30`, `15h30`, `15 h`;
/// - `de`: `15:00 Uhr`;
/// - `es`: `15:00` and `4:00 p. m.` / `4:00 pm`;
/// - `ja`/`ko`/`zh-CN`: `15:00`, `16時30分`, `16시 30분`.
#[must_use]
pub fn parse_reset_time(text: &str, locale: &str) -> Option<(ResetTimeOfDay, String)> {
    let lowered = text.to_lowercase();
    match locale {
        "en" => parse_12h(&lowered, &["pm", "a.m.", "am"], "pm").or_else(|| parse_hm(&lowered)),
        "fr" => parse_fr_h(&lowered),
        "de" => parse_de_uhr(&lowered),
        "es" => parse_12h(&lowered, &["p. m.", "pm", "a. m.", "am"], "pm")
            .or_else(|| parse_hm(&lowered)),
        "ja" => parse_ja_ji(&lowered).or_else(|| parse_hm(&lowered)),
        "ko" => parse_ko_si(&lowered).or_else(|| parse_hm(&lowered)),
        _ => parse_hm(&lowered),
    }
}

/// `H:MM PM` / `H PM` (12-hour; the suffix list carries both the
/// dotted (`p. m.`) and compact (`pm`) spellings).
fn parse_12h(text: &str, suffixes: &[&str], _afternoon: &str) -> Option<(ResetTimeOfDay, String)> {
    for suffix in suffixes {
        let afternoon = suffix.starts_with('p');
        if let Some(pos) = text.find(suffix) {
            let before = text[..pos].trim_end();
            let digits: String = before
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == ':' || *c == '.')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let digits = digits
                .trim_matches(|c: char| !c.is_ascii_digit())
                .to_string();
            if let Some(hour) = hour_of(&digits, afternoon) {
                let raw = format!("{digits} {suffix}");
                return Some((hour, raw));
            }
        }
    }
    None
}

/// Hour normalization for the 12-hour shapes (12 PM → 12, 12 AM → 0).
fn hour_of(digits: &str, afternoon: bool) -> Option<ResetTimeOfDay> {
    let (hour_raw, minute) = digits.split_once(':').unwrap_or((digits, "00"));
    let hour_raw: u32 = hour_raw.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    if hour_raw == 0 || hour_raw > 12 || minute > 59 {
        return None;
    }
    let hour = match (hour_raw, afternoon) {
        (12, true) => 12,
        (12, false) => 0,
        (h, true) => h + 12,
        (h, false) => h,
    };
    Some(ResetTimeOfDay {
        hour: u8::try_from(hour).ok()?,
        minute: u8::try_from(minute).ok()?,
    })
}

/// `HH:MM` (24-hour). Tokens that do not parse are skipped — the scan
/// walks the whole text looking for the first clock-shaped `HH:MM`.
fn parse_hm(text: &str) -> Option<(ResetTimeOfDay, String)> {
    for token in text.split(|c: char| !c.is_ascii_digit() && c != ':') {
        if token.is_empty() {
            continue;
        }
        let mut parts = token.split(':');
        let Ok(hour_raw) = parts.next().unwrap_or("").parse::<u32>() else {
            continue;
        };
        let Some(minute_raw) = parts.next() else {
            continue;
        };
        let Ok(minute) = minute_raw.parse::<u32>() else {
            continue;
        };
        if parts.next().is_some() || hour_raw > 23 || minute > 59 {
            continue;
        }
        return Some((
            ResetTimeOfDay {
                hour: u8::try_from(hour_raw).ok()?,
                minute: u8::try_from(minute).ok()?,
            },
            token.to_string(),
        ));
    }
    None
}

/// `15 h 30`, `15h30`, `15 h` (the French clock shape; 24-hour; the
/// space around the `h` is part of the locale's formatting).
fn parse_fr_h(text: &str) -> Option<(ResetTimeOfDay, String)> {
    let pos = text.find('h')?;
    let before: String = text[..pos]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == ' ')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let before = before.trim().to_string();
    let hour_raw: u32 = before.parse().ok()?;
    if hour_raw > 23 {
        return None;
    }
    let after = text[pos + 'h'.len_utf8()..]
        .trim_start()
        .trim_start_matches(['h', 'e', 'u', 'r', 'e', 's'])
        .trim_start();
    let minute_digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let minute: u32 = if minute_digits.is_empty() {
        0
    } else {
        minute_digits.parse().ok()?
    };
    if minute > 59 {
        return None;
    }
    Some((
        ResetTimeOfDay {
            hour: u8::try_from(hour_raw).ok()?,
            minute: u8::try_from(minute).ok()?,
        },
        format!("{before} h {minute_digits}"),
    ))
}

/// `15:00 Uhr` (the German shape).
fn parse_de_uhr(text: &str) -> Option<(ResetTimeOfDay, String)> {
    let pos = text.find("uhr")?;
    let before = text[..pos].trim_end();
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == ':')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let digits = digits
        .trim_matches(|c: char| !c.is_ascii_digit())
        .to_string();
    let (time, _) = parse_hm(&digits)?;
    Some((time, digits))
}

/// `15時30分` / `15時` (the Japanese shape).
fn parse_ja_ji(text: &str) -> Option<(ResetTimeOfDay, String)> {
    let pos = text.find('時')?;
    let before: String = text[..pos]
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let hour_raw: u32 = before.parse().ok()?;
    if hour_raw > 23 {
        return None;
    }
    let after = &text[pos + '時'.len_utf8()..];
    let minute_digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let minute: u32 = if minute_digits.is_empty() {
        0
    } else {
        minute_digits.parse().ok()?
    };
    if minute > 59 {
        return None;
    }
    Some((
        ResetTimeOfDay {
            hour: u8::try_from(hour_raw).ok()?,
            minute: u8::try_from(minute).ok()?,
        },
        format!("{before}時{minute_digits}"),
    ))
}

/// `16시 30분` / `16시` (the Korean shape).
fn parse_ko_si(text: &str) -> Option<(ResetTimeOfDay, String)> {
    let pos = text.find('시')?;
    let before: String = text[..pos]
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let hour_raw: u32 = before.trim().parse().ok()?;
    if hour_raw > 23 {
        return None;
    }
    let after = text[pos + '시'.len_utf8()..].trim_start();
    let minute_digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let minute: u32 = if minute_digits.is_empty() {
        0
    } else {
        minute_digits.parse().ok()?
    };
    if minute > 59 {
        return None;
    }
    Some((
        ResetTimeOfDay {
            hour: u8::try_from(hour_raw).ok()?,
            minute: u8::try_from(minute).ok()?,
        },
        format!("{before}시 {minute_digits}"),
    ))
}

/// The days-from-civil algorithm (Howard Hinnant's formulation) — the
/// deterministic civil-day arithmetic the reset epoch needs (no libc, no
/// locale database).
fn days_from_civil(days_since_epoch: i64) -> (i64, u32, u32) {
    // `days_since_epoch` counts days since 1970-01-01.
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 { y + 1 } else { y },
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// The UTC epoch-ms of the *next* occurrence of `time` (local wall time
/// at `utc_offset_seconds`) strictly after `observed_at_ms` (T1: the
/// banner names the reset wall time; "at 09:00" when it is already
/// 09:30 local means tomorrow 09:00).
#[must_use]
pub fn next_reset_epoch_ms(
    observed_at_ms: u64,
    utc_offset_seconds: i64,
    time: ResetTimeOfDay,
) -> u64 {
    let offset_ms = utc_offset_seconds * 1000;
    let local_ms = i128::from(observed_at_ms) + i128::from(offset_ms);
    let total_minutes = (local_ms.div_euclid(60_000)).rem_euclid(24 * 60);
    let day: i64 = (local_ms.div_euclid(86_400_000)).try_into().unwrap_or(0);
    let now_minutes = u32::try_from(total_minutes).unwrap_or(0);
    let target_minutes = u32::from(time.hour) * 60 + u32::from(time.minute);
    let day_offset: i64 = i64::from(target_minutes <= now_minutes);
    let (y, mo, d) = days_from_civil(day + day_offset);
    let days_to_epoch_ms = civil_to_epoch_ms(y, mo, d, time.hour, time.minute, offset_ms);
    u64::try_from(days_to_epoch_ms).unwrap_or(u64::MAX)
}

/// The UTC epoch-ms of a local civil date-time at `offset`.
fn civil_to_epoch_ms(
    year: i64,
    month: u32,
    day: u32,
    hour: u8,
    minute: u8,
    offset_ms: i64,
) -> i128 {
    // Inverse of `days_from_civil` (Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    i128::from(days) * 86_400_000
        + i128::from(u32::from(hour)) * 3_600_000
        + i128::from(u32::from(minute)) * 60_000
        - i128::from(offset_ms)
}

/// Parses a usage/rate-limit banner out of `text` (T1). Returns the
/// notice with the reset epoch when the text carries a recognizable
/// banner *and* a parseable reset time in the matched locale.
#[must_use]
pub fn parse_limit_banner(
    platform: &str,
    text: &str,
    observed_at_ms: u64,
    utc_offset_seconds: i64,
) -> Option<RateLimitNotice> {
    let locale = detect_limit_banner(text)?;
    let (time, raw) = parse_reset_time(text, locale)?;
    Some(RateLimitNotice {
        platform: platform.to_string(),
        reset_at_ms: next_reset_epoch_ms(observed_at_ms, utc_offset_seconds, time),
        raw_reset_text: raw,
        locale: locale.to_string(),
    })
}

impl RateLimitSchedule {
    /// Folds one parsed notice into the schedule (T1 → state).
    pub fn observe(&mut self, notice: &RateLimitNotice, now_ms: u64) -> ObserveOutcome {
        match self.pending.get(&notice.platform) {
            Some(existing) if existing.reset_at_ms == notice.reset_at_ms => {
                ObserveOutcome::Unchanged
            }
            Some(_) => {
                self.pending.insert(
                    notice.platform.clone(),
                    PendingReset {
                        reset_at_ms: notice.reset_at_ms,
                        noticed_at_ms: now_ms,
                        locale: notice.locale.clone(),
                        fired: false,
                    },
                );
                ObserveOutcome::Updated
            }
            None => {
                self.pending.insert(
                    notice.platform.clone(),
                    PendingReset {
                        reset_at_ms: notice.reset_at_ms,
                        noticed_at_ms: now_ms,
                        locale: notice.locale.clone(),
                        fired: false,
                    },
                );
                ObserveOutcome::New
            }
        }
    }

    /// The resets that came due at `now_ms`, marking each fired exactly
    /// once (T2/A2, INV-14). A later banner supersedes the mark (a new
    /// limit window may fire again).
    pub fn due(&mut self, now_ms: u64) -> Vec<ResetDue> {
        let mut due = Vec::new();
        let mut superseded = Vec::new();
        for (platform, state) in &self.pending {
            if !state.fired && now_ms >= state.reset_at_ms {
                due.push(ResetDue {
                    platform: platform.clone(),
                    reset_at_ms: state.reset_at_ms,
                });
            }
            // A stale window (a newer banner replaced it) leaves the
            // schedule — the limit state is honest, not historical
            // (INV-15).
            if state.fired && now_ms >= state.reset_at_ms {
                superseded.push(platform.clone());
            }
        }
        for platform in &superseded {
            self.pending.remove(platform);
        }
        for reset in &due {
            if let Some(state) = self.pending.get_mut(&reset.platform) {
                state.fired = true;
            }
        }
        due.sort_by(|a, b| a.platform.cmp(&b.platform));
        due
    }

    /// The count of platforms currently limited (T2 cockpit badge).
    #[must_use]
    pub fn limited_count(&self) -> usize {
        self.pending.len()
    }

    /// The T2 hand-off suggestion for a limited platform ("suggest
    /// hand-off to another agent") — the M191 suggestion vocabulary.
    #[must_use]
    pub fn handoff_suggestions() -> Vec<Suggestion> {
        vec![Suggestion::SwitchAgent, Suggestion::HandOff]
    }

    /// The T3 persistence document (one JSON settings value).
    #[must_use]
    pub fn persist_doc(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Restores the T3 persistence document (fired marks survive the
    /// restart, so a reset never re-notifies — INV-14).
    pub fn restore(&mut self, doc: &str) {
        if let Ok(schedule) = serde_json::from_str::<RateLimitSchedule>(doc) {
            self.pending = schedule.pending;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBSERVED: u64 = 1_797_157_800_000; // 2026-12-13T10:30:00Z

    #[test]
    fn t1_detects_banners_in_every_supported_locale() {
        // T1: the banner markers cover the supported locale set.
        assert_eq!(
            detect_limit_banner("You've hit your usage limit"),
            Some("en")
        );
        assert_eq!(
            detect_limit_banner("Limite d'utilisation atteinte"),
            Some("fr")
        );
        assert_eq!(detect_limit_banner("Limit erreicht"), Some("de"));
        assert_eq!(
            detect_limit_banner("Has alcanzado el límite diario"),
            Some("es")
        );
        assert_eq!(detect_limit_banner("利用制限に達しました"), Some("ja"));
        assert_eq!(
            detect_limit_banner("사용량 한도에 도달했습니다"),
            Some("ko")
        );
        assert_eq!(detect_limit_banner("本月用量已达上限"), Some("zh-CN"));
        assert_eq!(detect_limit_banner("the report is ready"), None);
    }

    #[test]
    fn t1_reset_is_the_next_occurrence_strictly_after_the_observation() {
        // The rollover rule: "try again at 09:15" observed 10:30 local
        // means *tomorrow* 09:15.
        let notice = parse_limit_banner(
            "claude",
            "Limit erreicht. Versuche es erneut um 09:15 Uhr.",
            OBSERVED,
            3_600,
        )
        .expect("parsable banner");
        assert_eq!(notice.locale, "de");
        assert_eq!(notice.reset_at_ms, 1_797_236_100_000); // 2026-12-14T08:15Z
    }

    #[test]
    fn t3_schedule_fires_once_and_supersedes_stale_windows() {
        // A2's once-semantics at the model layer + the INV-15 cleanup.
        let mut schedule = RateLimitSchedule::default();
        let notice = RateLimitNotice {
            platform: "claude".to_string(),
            reset_at_ms: 5_000,
            raw_reset_text: "15:00".to_string(),
            locale: "en".to_string(),
        };
        assert_eq!(schedule.observe(&notice, 0), ObserveOutcome::New);
        assert_eq!(schedule.observe(&notice, 1_000), ObserveOutcome::Unchanged);
        assert_eq!(schedule.limited_count(), 1);
        assert!(schedule.due(4_999).is_empty(), "not yet due");
        let due = schedule.due(5_000);
        assert_eq!(due.len(), 1, "fires at the reset time");
        assert!(schedule.due(6_000).is_empty(), "exactly once (INV-14)");
        // The stale window leaves the schedule after firing.
        assert_eq!(schedule.limited_count(), 0);
    }

    #[test]
    fn t3_persistence_round_trip_keeps_the_fired_mark() {
        // T3: the fired mark survives the restore — a reset never
        // re-notifies across a daemon restart (INV-14).
        let mut schedule = RateLimitSchedule::default();
        let notice = RateLimitNotice {
            platform: "chatgpt".to_string(),
            reset_at_ms: 5_000,
            raw_reset_text: "3:00 pm".to_string(),
            locale: "en".to_string(),
        };
        schedule.observe(&notice, 0);
        assert_eq!(schedule.due(5_000).len(), 1);
        let doc = schedule.persist_doc();
        let mut restored = RateLimitSchedule::default();
        restored.restore(&doc);
        assert!(restored.due(5_100).is_empty(), "already fired");
        // A garbage document restores to the empty schedule (honest
        // absence, INV-15).
        let mut empty = RateLimitSchedule::default();
        empty.restore("{not json");
        assert_eq!(empty.limited_count(), 0);
    }

    #[test]
    fn t2_handoff_suggestions_are_from_the_m191_vocabulary() {
        // T2: "suggest hand-off to another agent" — the M191 shapes.
        let suggestions = RateLimitSchedule::handoff_suggestions();
        assert!(suggestions.contains(&Suggestion::SwitchAgent));
        assert!(suggestions.contains(&Suggestion::HandOff));
    }
}
