//! M44 example (`docs/milestones/M44.md`): locale-agnostic Google AI Mode
//! coverage. It walks the generated registry's `aiMode` rules — every
//! enumerated Google search ccTLD, the `udm=50` deep link and `/ai` path
//! markers, the per-ccTLD optional host permissions, and the look-alike
//! hosts that must never classify — printing exactly what the extension
//! consent seam (`optional_permissions` → options-page toggle) and the
//! notification detector see.
//!
//! Run with `cargo run -p braid-platform --example google_ai_mode_demo`.

use braid_platform::notify::detect_platform_label;
use braid_platform::platform_registry::PLATFORMS;

fn main() {
    let Some(ai_platform) = PLATFORMS.iter().find(|entry| entry.ai_mode.is_some()) else {
        println!("no aiMode platform in the registry");
        return;
    };
    let Some(ai) = ai_platform.ai_mode.as_ref() else {
        return;
    };

    println!(
        "platform {:?} — search path {:?}, deep link {:?}",
        ai_platform.id, ai.search_path, ai.deep_link_param
    );
    println!(
        "ccTLD enumeration ({} hosts, M44 T3 pins >= 15):",
        ai.additional_hosts.len()
    );
    for host in ai.additional_hosts {
        let deep_link = format!("https://www.{host}/search?q=news&udm=50");
        let plain = format!("https://www.{host}/search?q=news");
        println!(
            "  {host:<14} ai-mode={:>5}  plain-search={:>5}",
            detect_platform_label(&deep_link).unwrap_or("—"),
            detect_platform_label(&plain).unwrap_or("—"),
        );
    }

    println!(
        "\noptional host permissions (M44 T1: requested only through the\noptions-page consent, scoped to the AI surfaces):"
    );
    for pattern in ai.optional_permissions {
        println!("  {pattern}");
    }

    println!("\nlook-alike hosts that never classify (M0 H-044 semantics):");
    for url in [
        "https://google.evil.com/search?udm=50",
        "https://www.google.ca.evil.com/search?udm=50",
        "https://notgoogle.de/search?udm=50",
    ] {
        println!(
            "  {url:<45} {}",
            detect_platform_label(url).unwrap_or("— (no match)")
        );
    }
}
