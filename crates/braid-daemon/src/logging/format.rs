//! The M15 formatting layer: renders every event into exactly one redacted
//! line (text or JSON) and writes it through the rotating writer. Because
//! this layer is the *only* thing between recorded fields and the file, the
//! redaction contract (M15 A1) is airtight: no raw field value ever reaches
//! disk in default mode.
//!
//! Span context (M15 T2 "span ids per request"): the layer tracks span
//! registration/enter/exit per thread and appends the innermost span as
//! `span=name#id`, so every log line of a request is attributable to it.

use super::redact::Redactor;
use super::timeutil::{now_ms, rfc3339};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fmt::Write as _;
use std::sync::Mutex;
use tracing_core::field::{Field, Visit};
use tracing_core::span::{Attributes, Id, Record};
use tracing_core::{Event, Level, Subscriber};
use tracing_subscriber::fmt::writer::MakeWriter;
use tracing_subscriber::layer::{Context, Layer};

/// Maximum stack depth kept per thread (safety bound).
const SPAN_STACK_CAP: usize = 64;

thread_local! {
    /// (span id, span name) stack of the spans entered on this thread.
    static SPAN_STACK: std::cell::RefCell<Vec<(u64, String)>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

static SPAN_NAMES: std::sync::OnceLock<Mutex<HashMap<u64, String>>> = std::sync::OnceLock::new();

fn span_names() -> &'static Mutex<HashMap<u64, String>> {
    SPAN_NAMES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Pushes a span onto this thread's stack (called from `on_enter`).
fn push_span(id: u64, name: &str) {
    SPAN_STACK.with_borrow_mut(|stack| {
        if stack.len() < SPAN_STACK_CAP {
            stack.push((id, name.to_string()));
        }
    });
}

/// Pops the innermost matching span (called from `on_exit`/`on_close`).
fn pop_span(id: u64) {
    SPAN_STACK.with_borrow_mut(|stack| {
        if stack.last().is_some_and(|(top, _)| *top == id) {
            stack.pop();
        } else {
            stack.retain(|(candidate, _)| *candidate != id);
        }
    });
}

/// The innermost entered span, if any.
fn current_span() -> Option<(u64, String)> {
    SPAN_STACK.with_borrow(|stack| stack.last().cloned())
}

/// Collects `(name, value)` pairs for one event; values are redacted by the
/// layer before formatting.
#[derive(Default)]
struct FieldCollector {
    fields: BTreeMap<String, String>,
}

impl Visit for FieldCollector {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.fields
            .insert(field.name().to_string(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.fields
            .insert(field.name().to_string(), value.to_string());
    }
}

/// The redacting, single-line formatting layer (M15 A1/T2).
pub struct FormatLayer<W> {
    writer: W,
    json: bool,
    redactor: Redactor,
}

impl<W> FormatLayer<W> {
    pub fn new(writer: W, json: bool, redactor: Redactor) -> Self {
        Self {
            writer,
            json,
            redactor,
        }
    }

    fn level_label(level: Level) -> &'static str {
        match level {
            Level::ERROR => "error",
            Level::WARN => "warn",
            Level::INFO => "info",
            Level::DEBUG => "debug",
            Level::TRACE => "trace",
        }
    }

    fn redacted_fields(&self, event: &Event<'_>) -> BTreeMap<String, String> {
        let mut collector = FieldCollector::default();
        event.record(&mut collector);
        collector
            .fields
            .into_iter()
            .map(|(name, value)| {
                let value = if name == "message" {
                    self.redactor.redact_str(&value)
                } else {
                    self.redactor.redact_field(&name, &value)
                };
                (name, value)
            })
            .collect()
    }

    fn format_text(event: &Event<'_>, fields: &BTreeMap<String, String>) -> String {
        let meta = event.metadata();
        let mut line = format!(
            "[{}] {} {}: ",
            rfc3339(now_ms()),
            meta.level(),
            meta.target()
        );
        if let Some(message) = fields.get("message") {
            line.push_str(message);
        }
        for (name, value) in fields {
            if name == "message" {
                continue;
            }
            let rendered = if value.chars().any(char::is_whitespace) {
                format!("{name}={value:?}")
            } else {
                format!("{name}={value}")
            };
            line.push(' ');
            line.push_str(&rendered);
        }
        if let Some((id, name)) = current_span() {
            let _ = writeln!(line, " span={name}#{id}");
        }
        line.push('\n');
        line
    }

    fn format_json(event: &Event<'_>, fields: &BTreeMap<String, String>) -> String {
        let meta = event.metadata();
        let millis = now_ms();
        let mut object = serde_json::Map::new();
        object.insert("timestamp".into(), serde_json::Value::from(rfc3339(millis)));
        object.insert("ts_ms".into(), serde_json::Value::from(millis));
        object.insert(
            "level".into(),
            serde_json::Value::from(Self::level_label(*meta.level())),
        );
        object.insert("target".into(), serde_json::Value::from(meta.target()));
        if let Some((id, name)) = current_span() {
            object.insert(
                "span".into(),
                serde_json::Value::from(format!("{name}#{id}")),
            );
        }
        let mut field_object = serde_json::Map::new();
        for (name, value) in fields {
            field_object.insert(name.clone(), serde_json::Value::from(value.clone()));
        }
        object.insert("fields".into(), serde_json::Value::Object(field_object));
        format!("{}\n", serde_json::Value::Object(object))
    }
}

impl<S, W> Layer<S> for FormatLayer<W>
where
    S: Subscriber,
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, _ctx: Context<'_, S>) {
        let mut names = span_names()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        names.insert(id.into_u64(), attrs.metadata().name().to_string());
    }

    fn on_enter(&self, id: &Id, _ctx: Context<'_, S>) {
        let name = {
            let names = span_names()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            names.get(&id.into_u64()).cloned()
        };
        if let Some(name) = name {
            push_span(id.into_u64(), &name);
        }
    }

    fn on_exit(&self, id: &Id, _ctx: Context<'_, S>) {
        pop_span(id.into_u64());
    }

    fn on_close(&self, id: Id, _ctx: Context<'_, S>) {
        pop_span(id.into_u64());
        span_names()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id.into_u64());
    }

    fn on_record(&self, _id: &Id, _values: &Record<'_>, _ctx: Context<'_, S>) {
        // Span fields are not re-rendered onto events; the request span id
        // in `span=` is the attribution contract (M15 T2).
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let fields = self.redacted_fields(event);
        let line = if self.json {
            Self::format_json(event, &fields)
        } else {
            Self::format_text(event, &fields)
        };
        let mut writer = self.writer.make_writer();
        let _ = std::io::Write::write_all(&mut writer, line.as_bytes());
        let _ = std::io::Write::flush(&mut writer);
    }
}

#[cfg(test)]
mod tests {
    use super::FormatLayer;
    use crate::logging::redact::Redactor;
    use std::sync::{Arc, Mutex as StdMutex};
    use tracing::subscriber::with_default;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::registry;

    struct SharedBuf(Arc<StdMutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut guarded = self
                .0
                .lock()
                .map_err(|_| std::io::Error::other("poisoned bench buffer"))?;
            guarded.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn text_lines_carry_span_id_and_redacted_fields() -> anyhow::Result<()> {
        let buf = Arc::new(StdMutex::new(Vec::new()));
        let layer = FormatLayer::new(
            {
                let buf = Arc::clone(&buf);
                move || SharedBuf(Arc::clone(&buf))
            },
            false,
            Redactor::new(true, false),
        );
        let subscriber = registry().with(layer);
        with_default(subscriber, || {
            let span = tracing::info_span!("request", kind = "tab.sync");
            let _enter = span.enter();
            tracing::info!(url = "https://h.example.com/p?q=1", "did thing");
        });
        let raw = buf
            .lock()
            .map_err(|_| std::io::Error::other("poisoned bench buffer"))?
            .clone();
        let out = String::from_utf8(raw)?;
        assert!(out.contains("span=request#"), "{out}");
        assert!(!out.contains("q=1"), "{out}");
        assert!(out.contains("INFO"), "{out}");
        assert!(out.contains("did thing"), "{out}");
        Ok(())
    }

    #[test]
    fn json_lines_are_single_parseable_objects() -> anyhow::Result<()> {
        let buf = Arc::new(StdMutex::new(Vec::new()));
        let layer = FormatLayer::new(
            {
                let buf = Arc::clone(&buf);
                move || SharedBuf(Arc::clone(&buf))
            },
            true,
            Redactor::new(true, false),
        );
        let subscriber = registry().with(layer);
        with_default(subscriber, || {
            tracing::warn!(title = "sensitive prompt", "something");
        });
        let raw = buf
            .lock()
            .map_err(|_| std::io::Error::other("poisoned bench buffer"))?
            .clone();
        let out = String::from_utf8(raw)?;
        let value: serde_json::Value = serde_json::from_str(out.trim_end())?;
        assert_eq!(value["level"], "warn");
        assert!(
            value["fields"]["title"]
                .as_str()
                .is_some_and(|t| t.starts_with("#h"))
        );
        Ok(())
    }
}
