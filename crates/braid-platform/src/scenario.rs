//! The scenario DSL for deterministic timelines (M24 T1,
//! `docs/milestones/M24.md`): script platform mutations against the fake
//! clock — steps run in time order with the clock advanced to the step time
//! first, so time-dependent logic is exercised synchronously (A2: no
//! sleeps) and bug timelines are reproducible in a few lines (A3).

use crate::fake::FakePlatform;

/// One scripted step: a clock position and the platform mutation to apply
/// there.
struct Step<'a> {
    at_ms: u64,
    action: Box<dyn FnOnce(&FakePlatform) + 'a>,
}

/// A scripted timeline over one [`FakePlatform`]. Build with
/// [`Scenario::on`] (script an existing platform, e.g. the one a daemon was
/// built from) or [`Scenario::new`] (a fresh platform), queue steps with
/// [`Scenario::with`], execute with [`Scenario::run`].
pub struct Scenario<'a> {
    platform: FakePlatform,
    steps: Vec<Step<'a>>,
}

impl<'a> Scenario<'a> {
    /// Scripts a fresh, quiescent platform.
    #[must_use]
    pub fn new() -> Scenario<'static> {
        Scenario::on(FakePlatform::new())
    }

    /// Scripts an existing platform — the daemon under test keeps the same
    /// fake clock and recorded fakes the steps drive.
    #[must_use]
    pub fn on(platform: FakePlatform) -> Self {
        Self {
            platform,
            steps: Vec::new(),
        }
    }

    /// Queues a platform mutation at wall-clock position `at_ms`. Steps run
    /// in ascending `at_ms` order (stable for equal times).
    #[must_use]
    pub fn with(mut self, at_ms: u64, action: impl FnOnce(&FakePlatform) + 'a) -> Self {
        self.steps.push(Step {
            at_ms,
            action: Box::new(action),
        });
        self
    }

    /// Executes the scripted timeline: the fake clock advances to each
    /// step's `at_ms` before the action runs, and `check` observes the
    /// platform after every step (same clock view).
    pub fn run(self, mut check: impl FnMut(&FakePlatform, u64)) {
        let platform = self.platform;
        let mut steps = self.steps;
        // Ascending time, stable for equal timestamps (insertion order).
        steps.sort_by_key(|step| step.at_ms);
        for step in steps {
            platform.clock.set_millis(step.at_ms);
            (step.action)(&platform);
            check(&platform, step.at_ms);
        }
    }
}

impl Default for Scenario<'_> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::Scenario;
    use crate::traits::Clock as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// The clock advances to each step time before the action runs, and the
    /// check sees the same clock view (M24 T1 contract).
    #[test]
    fn steps_run_in_time_order_with_the_clock_advanced() {
        let observed: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
        let order: Arc<std::sync::Mutex<Vec<u64>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_for_closure = Arc::clone(&observed);
        let late_order = Arc::clone(&order);
        let early_order = Arc::clone(&order);
        Scenario::new()
            .with(5_000, move |fake| {
                // The clock already reads the step time inside the action.
                observed_for_closure.store(fake.clock.now_millis(), Ordering::SeqCst);
                late_order.lock().map(|mut o| o.push(5_000)).ok();
            })
            .with(1_000, move |fake| {
                let _ = fake; // deliberately unused binding; nothing to handle.
                early_order.lock().map(|mut o| o.push(1_000)).ok();
            })
            .run(|_fake, at_ms| {
                let _ = at_ms; // deliberately unused binding; nothing to handle.
            });
        assert_eq!(observed.load(Ordering::SeqCst), 5_000, "clock set per step");
        let recorded = order.lock().map_or_else(|_| Vec::new(), |o| o.clone());
        assert_eq!(recorded, vec![1_000, 5_000], "ascending time order");
    }
}
