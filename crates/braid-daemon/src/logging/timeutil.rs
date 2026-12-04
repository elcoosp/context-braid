//! Time helpers for the M15 logging subsystem: epoch millis, RFC3339
//! rendering and parsing with no external time dependency (INV-08: the log
//! stack adds no network or crate surface beyond `tracing-appender`).
//!
//! The civil-date conversion is Howard Hinnant's `civil_from_days` /
//! `days_from_civil` algorithm (public domain), valid for the full POSIX
//! range — it keeps timestamps deterministic and leap-year correct.

/// Milliseconds since the Unix epoch, saturating on clocks set before 1970.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_i64, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Whole UTC days since the epoch (the daily age-rotation index).
#[must_use]
pub fn day_index(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}

/// Seconds-within-day remainder of an epoch-millis instant (UTC).
#[must_use]
pub fn seconds_of_day(ms: i64) -> i64 {
    ms.rem_euclid(86_400_000) / 1000
}

/// Civil date (year, month, day) for a count of days since 1970-01-01.
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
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

/// Days since the epoch for a civil date (inverse of [`civil_from_days`]).
#[must_use]
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(m);
    let mp = if mp > 2 { mp - 3 } else { mp + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Renders epoch millis as `YYYY-MM-DDTHH:MM:SS.mmmZ` (RFC3339, UTC).
#[must_use]
pub fn rfc3339(ms: i64) -> String {
    let days = day_index(ms);
    let (year, month, day) = civil_from_days(days);
    let secs = seconds_of_day(ms);
    let (hour, minute, second) = (secs / 3600, (secs / 60) % 60, secs % 60);
    let millis = ms.rem_euclid(1000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Parses an RFC3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS[.frac][Z]`) into
/// epoch millis; accepts the shapes this subsystem writes. Returns `None`
/// for anything else (`braid logs --since` reports the failure upstream).
#[must_use]
pub fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let raw = raw.strip_suffix('Z').unwrap_or(raw);
    let raw = raw.strip_suffix("+00:00").unwrap_or(raw);
    let (date, time) = raw.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() {
        return None;
    }
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let secs_raw = time_parts.next()?;
    if time_parts.next().is_some() {
        return None;
    }
    // Seconds with an optional fractional part (`.123`, `.123456`, …).
    let (s_raw, frac_raw) = match secs_raw.split_once('.') {
        Some((s, frac)) if frac.chars().all(|c| c.is_ascii_digit()) => (s, frac),
        None if secs_raw.chars().all(|c| c.is_ascii_digit()) => (secs_raw, ""),
        _ => return None,
    };
    let s_val: i64 = s_raw.parse().ok()?;
    let frac_ms: i64 = if frac_raw.is_empty() {
        0
    } else {
        let scaled = format!("{frac_raw:0<3}");
        scaled.parse().ok()?
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || s_val > 60
    {
        return None;
    }
    Some(
        days_from_civil(year, month, day) * 86_400_000
            + hour * 3_600_000
            + minute * 60_000
            + s_val * 1000
            + frac_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::{civil_from_days, days_from_civil, parse_rfc3339_ms, rfc3339};

    #[test]
    fn round_trip_known_instants() {
        // 2026-12-04T08:00:00Z == 1_764_844_800_000 ms.
        assert_eq!(
            parse_rfc3339_ms("2026-12-04T08:00:00Z"),
            Some(1_796_371_200_000)
        );
        assert_eq!(rfc3339(1_796_371_200_000), "2026-12-04T08:00:00.000Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.500Z"), Some(500));
        assert_eq!(
            parse_rfc3339_ms("2000-02-29T12:00:00Z"),
            Some(951_825_600_000)
        );
        assert_eq!(parse_rfc3339_ms("not a time"), None);
        assert_eq!(parse_rfc3339_ms("2026-13-01T00:00:00Z"), None);
    }

    #[test]
    fn civil_inverse_holds_over_a_leap_century() {
        for days in [-1, 0, 1, 1_000, 10_000, 20_000, 30_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "inverse failed at {days}");
        }
    }
}
