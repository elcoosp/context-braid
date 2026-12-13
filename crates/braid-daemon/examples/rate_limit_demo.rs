//! M193 demo (`docs/milestones/M193.md`): scans adapter banner text in
//! the seven supported locales, folds the parsed reset times into the
//! per-platform schedule, shows the once-per-reset notification decision
//! (T2/A2) and the T3 persistence document.
//!
//! ```sh
//! cargo run -p braid-daemon --example rate_limit_demo
//! ```

use braid_daemon::rate_limit::RateLimitGuard;

const T0: u64 = 1_797_157_800_000; // 2026-12-13T10:30:00Z

fn main() {
    let guard = RateLimitGuard::new();
    println!("M193 usage-limit and rate-limit awareness\n");

    // T1: adapter signals for limit banners with parsed reset times
    // (locale-aware).
    let banners = [
        (
            "claude",
            "You've hit your usage limit. Try again at 3:00 PM.",
            0_i64,
        ),
        (
            "chatgpt",
            "Limite d\'utilisation atteinte. Réessayez à 15 h 30 (heure de Paris).",
            3_600,
        ),
        (
            "gemini",
            "Limit erreicht. Versuche es erneut um 09:15 Uhr.",
            3_600,
        ),
        (
            "copilot",
            "利用制限に達しました。15:00 以降に再試行してください。",
            32_400,
        ),
    ];
    for (platform, banner, offset) in banners {
        if let Some(notice) = guard.observe_text(platform, banner, T0, offset) {
            println!(
                "{platform:>9} ({}) → resets at {} (parsed \"{}\")",
                notice.locale, notice.reset_at_ms, notice.raw_reset_text
            );
        }
    }
    println!(
        "\ncockpit badge: {} platform(s) limited (T2)",
        guard.limited_count()
    );

    // T2/A2: the notification fires once at the reset time.
    let before = guard.due_resets(T0 + 3_500_000).len();
    let at = guard.due_resets(T0 + 3_600_000).len();
    let after = guard.due_resets(T0 + 3_700_000).len();
    println!("due before/at/after the reset: {before}/{at}/{after} (exactly once, INV-14)");

    // T2: the hand-off suggestion vocabulary (the M191 shapes).
    let suggestions = braid_model::rate_limit::RateLimitSchedule::handoff_suggestions();
    println!(
        "hand-off suggestions: {}",
        suggestions
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );

    // T3: the persistence document.
    println!("\npersistence doc (T3): {}", guard.persist_doc());
}
