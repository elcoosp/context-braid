//! Example: the M112 notification content pipeline — localized copy,
//! registry-driven suffix cleanup, per-session thread identity, interruption
//! levels and the stamped copy that rides both transports.
//!
//! Run with `cargo run -p braid-platform --example notification_copy`.

use braid_platform::{
    AlertKind, NotificationPayload, interruption_for, render_notification_copy_in,
    stamp_rendered_copy, thread_identifier,
};

fn main() {
    let payload = NotificationPayload {
        repo_name: "context-braid".to_string(),
        browser: "chromium".to_string(),
        window_id: 1,
        tab_id: 7,
        url: "https://chat.z.ai/c/abc123".to_string(),
        kind: AlertKind::NeedsAttention,
        raw_title: "Refactor the CLI roster - Z.ai".to_string(),
        session_id: Some("web:zai||conv-42".to_string()),
        ..NotificationPayload::default()
    };

    println!(
        "thread identity: {} | interruption: {:?}",
        thread_identifier(&payload),
        interruption_for(payload.kind)
    );
    for locale in ["en", "de", "ja", "ru"] {
        let (title, subtitle, body) = render_notification_copy_in(&payload, locale);
        println!("[{locale}] {title} | {subtitle} | {body}");
    }

    let stamped = stamp_rendered_copy(payload);
    println!(
        "stamped: {}",
        serde_json::to_string_pretty(&stamped.rendered).unwrap_or_default()
    );
}
