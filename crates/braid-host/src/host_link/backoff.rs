//! M51 link primitives: the reconnect schedule and the bounded redelivery
//! queue (`docs/milestones/M51.md` T1, INV-13). The backoff mirrors the
//! extension `PortLink` schedule (M50 T3): exponential ceilings with full
//! jitter, injectable source so tests pin the schedule (M24 rule).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Reconnect backoff base (mirrors the extension `PortLink`, M50 T3).
pub const BACKOFF_BASE_MS: u64 = 500;
/// Reconnect backoff hard cap (mirrors the extension `PortLink`, M50 T3).
pub const BACKOFF_CAP_MS: u64 = 30_000;

/// Exponential backoff with full jitter (`delay = permille * min(cap, base
/// << attempt) / 1000`), the same schedule the extension `PortLink` uses
/// (M50 T3). The jitter source is an injectable permille draw in
/// `[0, 1000]` so tests pin the schedule without float math (M24 rule).
pub struct Backoff {
    base_ms: u64,
    cap_ms: u64,
    attempt: u32,
    /// Permille draw in `[0, 1000]`; 1000 pins the delay to the ceiling.
    jitter: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Backoff {
    /// A backoff with the system jitter source.
    #[must_use]
    pub fn new(base_ms: u64, cap_ms: u64) -> Self {
        Self::new_with_jitter(base_ms, cap_ms, Arc::new(system_jitter))
    }

    /// A backoff with an injected permille jitter source (tests).
    #[must_use]
    pub fn new_with_jitter(
        base_ms: u64,
        cap_ms: u64,
        jitter: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            base_ms,
            cap_ms,
            attempt: 0,
            jitter,
        }
    }

    /// The next delay: full jitter over a doubling ceiling, capped.
    #[must_use]
    pub fn next_delay_ms(&mut self) -> u64 {
        let shifted = 1u64.checked_shl(self.attempt.min(31)).unwrap_or(u64::MAX);
        let ceiling = self.base_ms.saturating_mul(shifted).min(self.cap_ms);
        self.attempt = self.attempt.saturating_add(1);
        // Full jitter over the ceiling, in permille integer math (no casts).
        let draw = (self.jitter)().min(1_000);
        ceiling.saturating_mul(draw) / 1_000
    }

    /// A successful (re)connection resets the schedule.
    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

/// The system jitter source: a permille draw without a rng dependency.
#[must_use]
pub fn system_jitter() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u64, |d| d.subsec_nanos().into());
    // A cheap mix of the pid and the sub-second clock; both change between
    // attempts, which is all full jitter needs.
    let mixed = u64::from(std::process::id()).rotate_left(17) ^ nanos.rotate_left(3);
    mixed % 1_001
}

/// A drop-oldest queue with a hard cap (INV-13): the redelivery buffer for
/// idempotent snapshots across a daemon outage.
#[derive(Debug)]
pub struct BoundedQueue {
    cap: usize,
    items: VecDeque<String>,
    drops: usize,
}

impl BoundedQueue {
    /// An empty queue with the given hard cap.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            items: VecDeque::new(),
            drops: 0,
        }
    }

    /// Enqueues one payload; the oldest is evicted beyond the cap.
    pub fn push(&mut self, payload: &str) {
        while self.items.len() >= self.cap {
            self.items.pop_front();
            self.drops += 1;
        }
        self.items.push_back(payload.to_string());
    }

    /// Takes every queued payload in order (drain on reconnect).
    pub fn drain(&mut self) -> impl Iterator<Item = String> + '_ {
        std::mem::take(&mut self.items).into_iter()
    }

    /// Payloads waiting for redelivery.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether nothing is queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Payloads evicted by the drop-oldest policy.
    #[must_use]
    pub fn dropped_count(&self) -> usize {
        self.drops
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_to_the_cap_and_resets() {
        let mut backoff = Backoff::new_with_jitter(500, 30_000, Arc::new(|| 1_000));
        // Full jitter with a constant permille draw of 1000 pins every delay
        // to its ceiling: 500, 1000, 2000 … capped at 30_000.
        assert_eq!(
            backoff.next_delay_ms(),
            500,
            "the first ceiling is the base"
        );
        for expected in [1_000u64, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000] {
            assert_eq!(backoff.next_delay_ms(), expected, "the ceiling doubles");
        }
        backoff.reset();
        assert_eq!(backoff.next_delay_ms(), 500, "a reconnect success resets");
    }

    #[test]
    fn backoff_zero_jitter_pins_the_floor_and_stays_bounded() {
        let mut deterministic = Backoff::new_with_jitter(500, 30_000, Arc::new(|| 0));
        assert_eq!(deterministic.next_delay_ms(), 0, "full jitter may be zero");
        let mut bounded = Backoff::new_with_jitter(500, 30_000, Arc::new(|| 999));
        for _ in 0..10 {
            assert!(bounded.next_delay_ms() <= 30_000, "the cap holds");
        }
    }

    #[test]
    fn bounded_queue_evicts_the_oldest_beyond_the_cap() {
        let mut queue = BoundedQueue::new(2);
        queue.push("a");
        queue.push("b");
        queue.push("c");
        assert_eq!(queue.dropped_count(), 1, "drop-oldest beyond the cap");
        let drained: VecDeque<String> = queue.drain().collect();
        let items: Vec<&str> = drained.iter().map(String::as_str).collect();
        assert_eq!(items, vec!["b", "c"], "order is preserved after eviction");
    }
}
