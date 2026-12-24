//! The ELK log center: each event that passes the filter becomes a document in the daily index
//! `<prefix>-YYYY.MM.DD`, sent with `_bulk` from a background thread. Bounded on every side: the
//! queue (an error storm against a slow node cannot eat the memory), each field, each request.

use crate::config::LogCenterConfig;
use chrono::{SecondsFormat, Utc};
use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

const QUEUE_SIZE: usize = 1_000;
const MAX_BATCH: usize = 200;
const MAX_FIELD_CHARS: usize = 8_000;
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const FAILURE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

thread_local! {
    /// Set on the sender thread: whatever it logs (its HTTP client's own events) is not shipped.
    static SENDING: Cell<bool> = const { Cell::new(false) };
}

enum Message {
    /// The `_bulk` action line and the document line, newline-terminated.
    Document(String),
    Flush(SyncSender<()>),
}

/// Turns events into documents and queues them for the sender thread.
pub struct LogCenterLayer {
    queue: SyncSender<Message>,
    config: LogCenterConfig,
    host: String,
}

pub(super) struct Handle(SyncSender<Message>);

impl Handle {
    /// Waits until everything queued before this call is sent, or `timeout` passes.
    pub(super) fn flush(self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (ack, done) = sync_channel(1);
        let mut message = Message::Flush(ack);
        while let Err(error) = self.0.try_send(message) {
            let TrySendError::Full(back) = error else { return };
            if Instant::now() >= deadline {
                return;
            }
            message = back;
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

pub(super) fn start(node: &str, config: &LogCenterConfig) -> anyhow::Result<(Handle, LogCenterLayer)> {
    let (queue, inbox) = sync_channel(QUEUE_SIZE);
    let (node, config) = (node.to_string(), config.clone());
    let layer = LogCenterLayer { queue: queue.clone(), config: config.clone(), host: hostname() };
    std::thread::Builder::new().name("prf-log-center".into()).spawn(move || send_loop(&node, &config, &inbox))?;
    Ok((Handle(queue), layer))
}

/// The fields of a span, kept in its extensions so events inside it can carry them.
struct SpanFields(Map<String, Value>);

impl<S: Subscriber + for<'span> LookupSpan<'span>> Layer<S> for LogCenterLayer {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut fields = Fields::default();
            attrs.record(&mut fields);
            span.extensions_mut().insert(SpanFields(fields.map));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(SpanFields(map)) = span.extensions_mut().get_mut::<SpanFields>()
        {
            let mut fields = Fields { map: std::mem::take(map), ..Fields::default() };
            values.record(&mut fields);
            *map = fields.map;
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        if SENDING.with(Cell::get) {
            return;
        }
        let mut context = Map::new();
        for span in ctx.event_scope(event).into_iter().flat_map(|scope| scope.from_root()) {
            if let Some(SpanFields(map)) = span.extensions().get::<SpanFields>() {
                context
                    .extend(map.iter().filter(|(k, _)| !k.starts_with("otel.")).map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        context.extend(fields.map);

        let (meta, level) = (event.metadata(), event.metadata().level().as_str());
        // Links the record to its APM transaction in Kibana. Invalid when APM is off.
        let trace = tracing::Span::current().context().span().span_context().clone();
        let trace = trace.is_valid().then_some(trace);
        let now = Utc::now();
        let doc = [
            ("@timestamp", Some(now.to_rfc3339_opts(SecondsFormat::Micros, true).into())),
            ("message", Some(clip(fields.message.trim_end()).into())),
            ("level", Some(level.into())),
            ("severity", Some(level.to_lowercase().into())),
            ("logger", Some(meta.target().into())),
            ("service", Some(self.config.service_name.as_str().into())),
            ("environment", Some(self.config.environment.as_str().into())),
            ("host", Some(self.host.as_str().into())),
            ("module", meta.module_path().map(Value::from)),
            ("file", meta.file().map(Value::from)),
            ("line", meta.line().map(Value::from)),
            ("thread", std::thread::current().name().map(Value::from)),
            ("exception", fields.exception.map(|e| clip(&e).into())),
            ("request_id", context.remove("request_id")),
            ("trace.id", trace.as_ref().map(|t| t.trace_id().to_string().into())),
            ("span.id", trace.as_ref().map(|t| t.span_id().to_string().into())),
            ("fields", (!context.is_empty()).then_some(Value::Object(context))),
        ];
        let doc: Map<String, Value> =
            doc.into_iter().filter_map(|(key, value)| Some((key.to_string(), value?))).collect();
        // `create`, not `index`: also valid when the prefix matches a data stream template.
        let action = json!({"create": {"_index": format!("{}-{}", self.config.index_prefix, now.format("%Y.%m.%d"))}});
        // Full queue: drop. Blocking here would stall the request that logged.
        let _ = self.queue.try_send(Message::Document(format!("{action}\n{}\n", Value::Object(doc))));
    }
}

fn send_loop(node: &str, config: &LogCenterConfig, inbox: &Receiver<Message>) {
    SENDING.with(|s| s.set(true));
    let client = reqwest::blocking::Client::builder()
        .timeout(SEND_TIMEOUT)
        .danger_accept_invalid_certs(!config.verify_ssl)
        .build();
    let client = match client {
        Ok(client) => client,
        Err(e) => return eprintln!("WARNING: log center off, cannot build its HTTP client: {e}"),
    };
    let mut last_failure_report: Option<Instant> = None;
    while let Ok(first) = inbox.recv() {
        let (mut body, mut count, mut acks, mut next) = (String::new(), 0, Vec::new(), Some(first));
        while let Some(message) = next {
            match message {
                Message::Document(lines) => (body, count) = (body + &lines, count + 1),
                Message::Flush(ack) => acks.push(ack),
            }
            next = if count < MAX_BATCH { inbox.try_recv().ok() } else { None };
        }
        if count > 0
            && let Err(error) = send(&client, node, config, body)
            && last_failure_report.is_none_or(|last| last.elapsed() >= FAILURE_REPORT_INTERVAL)
        {
            last_failure_report = Some(Instant::now());
            eprintln!("WARNING: log center ({node}) failed: {error}; dropping records, next report in 60s");
        }
        for ack in acks {
            let _ = ack.send(());
        }
    }
}

fn send(client: &reqwest::blocking::Client, node: &str, config: &LogCenterConfig, body: String) -> Result<(), String> {
    let request = client.post(format!("{}/_bulk", node.trim_end_matches('/'))).body(body);
    let mut request = request.header("content-type", "application/x-ndjson");
    if let Some(user) = &config.user {
        request = request.basic_auth(user, config.password.as_ref().map(crate::config::Secret::expose));
    }
    let response = request.send().map_err(|e| format!("{e}"))?;
    let (status, text) = (response.status(), response.text().unwrap_or_default());
    if !status.is_success() {
        return Err(format!("HTTP {status}: {}", clip_to(&text, 300)));
    }
    let reply: Value = serde_json::from_str(&text).unwrap_or_default();
    if reply.get("errors").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }
    let items = reply["items"].as_array().into_iter().flatten();
    let reason = items.filter_map(|item| item.get("create")?.get("error")).next();
    Err(format!(
        "some records rejected: {}",
        reason.map_or_else(|| "unknown".to_string(), |e| clip_to(&e.to_string(), 300))
    ))
}

/// Collects an event's or span's fields; `message` and a recorded `error` are kept apart.
#[derive(Default)]
struct Fields {
    map: Map<String, Value>,
    message: String,
    exception: Option<String>,
}

impl Fields {
    fn text(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = value;
        } else {
            self.map.insert(field.name().into(), json!(clip(&value)));
        }
    }
}

macro_rules! record_values {
    ($($method:ident: $ty:ty),*) => {$(
        fn $method(&mut self, field: &Field, value: $ty) {
            self.map.insert(field.name().into(), json!(value));
        }
    )*};
}

impl Visit for Fields {
    record_values!(record_i64: i64, record_u64: u64, record_f64: f64, record_bool: bool);

    fn record_str(&mut self, field: &Field, value: &str) {
        self.text(field, value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.text(field, format!("{value:?}"));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        let causes = std::iter::successors(value.source(), |cause| cause.source());
        self.exception = Some(causes.fold(value.to_string(), |chain, cause| format!("{chain}\ncaused by: {cause}")));
        self.map.insert(field.name().into(), json!(value.to_string()));
    }
}

/// Cuts the middle out of an oversized field: the ends say where it started and what failed.
fn clip(text: &str) -> String {
    let (count, half) = (text.chars().count(), MAX_FIELD_CHARS / 2);
    if count <= MAX_FIELD_CHARS {
        return text.to_string();
    }
    let (head, tail): (String, String) = (text.chars().take(half).collect(), text.chars().skip(count - half).collect());
    format!("{head}\n... {} characters cut ...\n{tail}", count - 2 * half)
}

fn clip_to(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn hostname() -> String {
    let file = |path| std::fs::read_to_string(path).ok().map(|h| h.trim().to_string());
    let env = std::env::var("HOSTNAME").ok().filter(|h| !h.is_empty());
    env.or_else(|| file("/proc/sys/kernel/hostname"))
        .or_else(|| file("/etc/hostname"))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_both_ends() {
        let long = format!("start{}end", "x".repeat(MAX_FIELD_CHARS * 2));
        let clipped = clip(&long);
        assert!(clipped.starts_with("start") && clipped.ends_with("end"));
        assert!(clipped.contains("characters cut"));
        assert_eq!(clip("short"), "short");
    }
}
