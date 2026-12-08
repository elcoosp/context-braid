//! M61 demo (`docs/milestones/M61.md`): verified browser activation — the
//! same `focus_tab` jump the daemon executes, run against the deterministic
//! fake platform in three honest states: verified on the first observation,
//! verified after retries, and a timed-out focus reported with the coded
//! `E5002` error (A2: never a silent no-op).
//!
//! Run with `cargo run -p braid-platform --example focus_verification_demo`.

use braid_platform::fake::FakePlatform;
use braid_platform::focus::{ActivationOutcome, FocusPolicy, run_verified_activation};

fn run(platform: &FakePlatform, browser: &str) -> ActivationOutcome {
    let mut settle = |_ms: u64| {};
    run_verified_activation(
        platform.windows.as_ref(),
        platform.activator.as_ref(),
        platform.clock.as_ref(),
        browser,
        &FocusPolicy::default(),
        &mut settle,
    )
}

fn report(label: &str, browser: &str, outcome: &ActivationOutcome) {
    println!(
        "  {label:<26} target={browser:<7} verified={:<5} note={:?} attempts={} frontmost={:?} code={:?}",
        outcome.verified, outcome.note, outcome.attempts, outcome.observed_frontmost, outcome.code,
    );
}

fn main() {
    println!("== M61 verified browser activation (fake platform) ==");

    // T2: the target comes forward before the first observation.
    let verified = FakePlatform::new();
    verified.windows.set_frontmost("Brave Browser", "chat");
    report("first-observe", "brave", &run(&verified, "brave"));

    // T2: the retry strategy — the activation lands between observations,
    // so the engine polls until the target is frontmost.
    let retried = FakePlatform::new();
    retried.windows.set_frontmost("Finder", "Downloads");
    {
        let flip = retried.windows.clone();
        let mut settle = move |_ms: u64| {
            flip.set_frontmost("Arc", "chat");
        };
        let outcome = run_verified_activation(
            retried.windows.as_ref(),
            retried.activator.as_ref(),
            retried.clock.as_ref(),
            "arc",
            &FocusPolicy::default(),
            &mut settle,
        );
        report("retry-then-verify", "arc", &outcome);
    }

    // A2: the budget runs out with Finder frontmost — the outcome carries
    // the coded error the daemon turns into a visible focus_report push.
    let failed = FakePlatform::new();
    failed.windows.set_frontmost("Finder", "Downloads");
    report("timed-out", "brave", &run(&failed, "brave"));

    // INV-15: an empty frontmost answer is "cannot observe" — unknown is
    // reported, never claimed as a failure.
    let blind = FakePlatform::new();
    blind.windows.set_frontmost("", "");
    report("unobservable", "brave", &run(&blind, "brave"));

    println!(
        "\nactivation asks recorded: {:?}",
        verified.activator.activated_browsers()
    );
}
