//! The lock-free fixed-bucket histogram behind the M17 registry (M17 T1,
//! `docs/milestones/M17.md`): log₂-spaced millisecond buckets, integer math
//! throughout (µs resolution, exact max, interpolated quantiles) — the
//! codebase forbids lossy numeric casts, so every conversion below is exact
//! below 2^53 µs and saturating above.

use std::sync::atomic::Ordering;

/// Number of log₂-spaced millisecond buckets: bucket `i` covers
/// `[2^(i-10), 2^(i-9))` ms — from ≈1 µs up to 2^37 ms.
pub(crate) const BUCKETS: usize = 48;

/// A lock-free fixed-bucket histogram (microsecond resolution internally,
/// integer math throughout — the codebase forbids lossy numeric casts, so
/// percentiles interpolate in µs with `u128` intermediates and convert to
/// milliseconds once at the boundary, exactly below 2^53 µs).
pub(crate) struct Histogram {
    buckets: [AtomicCount; BUCKETS],
    count: AtomicCount,
    sum_um: AtomicCount,
    max_um: AtomicCount,
}

pub(crate) type AtomicCount = std::sync::atomic::AtomicU64;

impl Histogram {
    pub(crate) fn new() -> Self {
        Self {
            buckets: std::array::from_fn(|_| AtomicCount::new(0)),
            count: AtomicCount::new(0),
            sum_um: AtomicCount::new(0),
            max_um: AtomicCount::new(0),
        }
    }

    pub(crate) fn record_um(&self, um: u64) {
        let index = bucket_index_um(um);
        self.buckets[index].fetch_add(1, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_um.fetch_add(um, Ordering::Relaxed);
        self.max_um.fetch_max(um, Ordering::Relaxed);
    }

    /// Approximate `numerator/denominator` quantile in milliseconds; `None`
    /// when empty. Nearest-rank target (ceil), linear interpolation inside
    /// the hit bucket, all in integer µs.
    pub(crate) fn quantile_ms(&self, numerator: u64, denominator: u64) -> Option<f64> {
        let total = self.count.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        // ceil(total × num / den) with a saturating u128 product.
        let target = u64::try_from(
            (u128::from(total) * u128::from(numerator) + u128::from(denominator) - 1)
                / u128::from(denominator),
        )
        .unwrap_or(1);
        let mut cumulative = 0_u64;
        for (index, bucket) in self.buckets.iter().enumerate() {
            let in_bucket = bucket.load(Ordering::Relaxed);
            cumulative = cumulative.saturating_add(in_bucket);
            if cumulative >= target {
                let lo_um = bucket_lo_um(index);
                let hi_um = lo_um.saturating_mul(2).max(lo_um + 1);
                let into = target.saturating_sub(cumulative - in_bucket).max(1);
                let value_um = u64::try_from(
                    u128::from(lo_um)
                        + (u128::from(hi_um - lo_um) * u128::from(into))
                            / u128::from(in_bucket.max(1)),
                )
                .unwrap_or(lo_um);
                return Some(micros_to_ms(value_um));
            }
        }
        None
    }

    pub(crate) fn sum_ms(&self) -> f64 {
        micros_to_ms(self.sum_um.load(Ordering::Relaxed))
    }

    pub(crate) fn max_ms(&self) -> f64 {
        micros_to_ms(self.max_um.load(Ordering::Relaxed))
    }

    pub(crate) fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }
}

/// Exact µs → ms conversion for histogram outputs. Bucket tops stay below
/// 2^53 µs, where `f64` represents integers exactly; the split halves keep
/// the conversion exact below that bound (documented rounding above).
pub(crate) fn micros_to_ms(micros: u64) -> f64 {
    let high = f64::from(u32::try_from(micros >> 32).unwrap_or(u32::MAX));
    let low = f64::from(u32::try_from(micros & 0xFFFF_FFFF).unwrap_or(u32::MAX));
    (high * 4_294_967_296.0 + low) / 1_000.0
}

/// Bucket index for a microsecond value: bucket `i` covers
/// `[1000·2^(i-10), 1000·2^(i-9))` µs. Integer log₂ via `leading_zeros`,
/// no float rounding on the hot path.
pub(crate) fn bucket_index_um(um: u64) -> usize {
    if um == 0 {
        return 0;
    }
    let exponent = usize::try_from(um.ilog2()).unwrap_or(BUCKETS - 1);
    if exponent >= BUCKETS {
        return BUCKETS - 1;
    }
    // floor(log2(ms)) = floor(log2(um / 1000)) is `exponent - 9` when
    // `um >= 1000·2^(exponent-9)`, else `exponent - 10` (1000 ∈ [2^9, 2^10)).
    let on_high_side = if exponent >= 9 {
        um >= 1_000_u64 << (exponent - 9)
    } else {
        // `exponent < 9`: shift `um` up instead (um < 2^9 keeps the product
        // far below overflow).
        um << (9 - exponent) >= 1_000
    };
    let index = if on_high_side { exponent + 1 } else { exponent };
    index.min(BUCKETS - 1)
}

/// Lower bound of bucket `index` in microseconds (integer shift table).
pub(crate) fn bucket_lo_um(index: usize) -> u64 {
    if index >= 10 {
        1_000_u64 << (index - 10).min(37)
    } else {
        1_000_u64 >> (10 - index)
    }
}

#[cfg(test)]
mod tests {
    use super::{BUCKETS, bucket_index_um, bucket_lo_um, micros_to_ms};

    /// Bucketing sanity: the mapping is monotone and stays in range.
    #[test]
    fn bucketing_is_monotone_and_stays_in_range() {
        let mut last = 0_usize;
        for exponent in 0..40 {
            let um = 1_u64 << exponent;
            let index = bucket_index_um(um);
            assert!(index < BUCKETS);
            assert!(index >= last, "bucket index must be monotone in µs");
            last = index;
        }
        assert_eq!(bucket_index_um(0), 0, "zero rides in the first bucket");
        assert_eq!(bucket_index_um(u64::MAX), BUCKETS - 1, "top clamp");
    }

    /// Bucket boundaries are exact integer tables and the µs→ms conversion is
    /// exact below 2^53 µs (the histogram's documented range).
    #[test]
    fn bucket_boundaries_and_conversions_are_exact() {
        assert_eq!(bucket_lo_um(10), 1_000, "bucket 10 starts at 1 ms");
        assert_eq!(bucket_lo_um(9), 500, "bucket 9 starts at 0.5 ms");
        assert_eq!(bucket_lo_um(0), 0, "bucket 0 starts at zero");
        assert_eq!(bucket_lo_um(11), 2_000, "buckets double each step");
        assert_eq!(micros_to_ms(1_000), 1.0);
        assert_eq!(micros_to_ms(2_500), 2.5);
        assert_eq!(micros_to_ms(0), 0.0);
        let large = 1_000_u64 << 37; // top-bucket lower bound, below 2^53
        assert_eq!(
            micros_to_ms(large),
            137_438_953_472.0,
            "exact below 2^53 µs"
        );
    }
}
