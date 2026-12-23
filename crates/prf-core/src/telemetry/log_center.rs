//! The ELK log center: each event that passes the layer's filter becomes one document in the
//! daily index `<prefix>-YYYY.MM.DD`, sent with the `_bulk` API from a background thread.
//!
//! Bounded on every side: the queue holds [`QUEUE_SIZE`] documents (more are dropped, so an
//! error storm against a slow node cannot eat the memory), a field holds [`MAX_FIELD_CHARS`],
//! a request carries [`MAX_BATCH`] documents. A node that is down or refuses the credentials is
//! reported on stderr at most once a minute.

use crate::config::LogCenterConfig;
use chrono::{DateTime, Utc};
use opentelemetry::trace::TraceContextExt;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::fmt::Write as _;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Subscriber};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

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
    Document(Map<String, Value>),
    Flush(SyncSender<()>),
}

/// The `tracing` layer: turns events into documents and queues them for the sender thread.
pub struct LogCenterLayer {
    queue: SyncSender<Message>,
    service: String,
    environment: String,
    host: String,
}

/// Flushes the sender thread's queue at shutdown.
pub(super) struct Handle {
    queue: SyncSender<Message>,
}

impl Handle {
    /// Waits until everything queued before this call is sent, or `timeout` passes.
    pub(super) fn flush(self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (ack, done) = sync_channel(1);
        let mut message = Message::Flush(ack);
        loop {
            match self.queue.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Full(back)) if Instant::now() < deadline => {
                    message = back;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return,
            }
        }
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

/// Starts the sender thread for `node` and returns the layer feeding it.
pub(super) fn start(node: &str, config: &LogCenterConfig) -> anyhow::Result<(Handle, LogCenterLayer)> {
    let (queue, inbox) = sync_channel(QUEUE_SIZE);
    let sender = Sender {
        url: format!("{}/_bulk", node.trim_end_matches('/')),
        node: node.to_string(),
        index_prefix: config.index_prefix.clone(),
        user: config.user.clone(),
        password: config.password.as_ref().map(|p| p.expose().to_string()),
        verify_ssl: config.verify_ssl,
        last_failure_report: None,
    };
    std::thread::Builder::new().name("prf-log-center".into()).spawn(move || sender.run(inbox))?;
    let layer = LogCenterLayer {
        queue: queue.clone(),
        service: config.service_name.clone(),
        environment: config.environment.clone(),
        host: hostname(),
    };
    Ok((Handle { queue }, layer))
}

/// The fields of a span, kept in its extensions so events inside it can carry them.
struct SpanFields(Map<String, Value>);

impl<S> Layer<S> for LogCenterLayer
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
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
        let meta = event.metadata();
        let mut context = Map::new();
        if let Some(scope) = ctx.event_scope(event) {
            for span in scope.from_root() {
                if let Some(SpanFields(map)) = span.extensions().get::<SpanFields>() {
                    context.extend(
                        map.iter().filter(|(k, _)| !k.starts_with("otel.")).map(|(k, v)| (k.clone(), v.clone())),
                    );
                }
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        context.extend(fields.map);

        let now = Utc::now();
        let mut doc = Map::new();
        doc.insert("@timestamp".into(), json!(now.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
        doc.insert("message".into(), json!(clip(fields.message.trim_end())));
        doc.insert("level".into(), json!(meta.level().as_str()));
        doc.insert("severity".into(), json!(meta.level().as_str().to_lowercase()));
        doc.insert("logger".into(), json!(meta.target()));
        doc.insert("service".into(), json!(self.service));
        doc.insert("environment".into(), json!(self.environment));
        doc.insert("host".into(), json!(self.host));
        if let Some(module) = meta.module_path() {
            doc.insert("module".into(), json!(module));
        }
        if let Some(file) = meta.file() {
            doc.insert("file".into(), json!(file));
        }
        if let Some(line) = meta.line() {
            doc.insert("line".into(), json!(line));
        }
        if let Some(thread) = std::thread::current().name() {
            doc.insert("thread".into(), json!(thread));
        }
        if let Some(exception) = fields.exception {
            doc.insert("exception".into(), json!(clip(&exception)));
        }
        if let Some(request_id) = context.remove("request_id") {
            doc.insert("request_id".into(), request_id);
        }
        // Links the record to its APM transaction in Kibana. Empty when APM is off.
        let span_context = tracing::Span::current().context().span().span_context().clone();
        if span_context.is_valid() {
            doc.insert("trace.id".into(), json!(span_context.trace_id().to_string()));
            doc.insert("span.id".into(), json!(span_context.span_id().to_string()));
        }
        if !context.is_empty() {
            doc.insert("fields".into(), Value::Object(context));
        }
        // Full queue: drop. Blocking here would stall the request that logged.
        let _ = self.queue.try_send(Message::Document(doc));
    }
}

struct Sender {
    url: String,
    node: String,
    index_prefix: String,
    user: Option<String>,
    password: Option<String>,
    verify_ssl: bool,
    last_failure_report: Option<Instant>,
}

impl Sender {
    fn run(mut self, inbox: Receiver<Message>) {
        SENDING.with(|s| s.set(true));
        let client = match reqwest::blocking::Client::builder()
            .timeout(SEND_TIMEOUT)
            .danger_accept_invalid_certs(!self.verify_ssl)
            .build()
        {
            Ok(client) => client,
            Err(e) => {
                eprintln!("WARNING: log center off, cannot build its HTTP client: {e}");
                return;
            }
        };
        while let Ok(first) = inbox.recv() {
            let mut body = String::new();
            let mut count = 0;
            let mut acks = Vec::new();
            let mut next = Some(first);
            while let Some(message) = next.take() {
                match message {
                    Message::Document(doc) => {
                        self.append(&mut body, doc);
                        count += 1;
                    }
                    Message::Flush(ack) => acks.push(ack),
                }
                if count < MAX_BATCH {
                    next = inbox.try_recv().ok();
                }
            }
            if count > 0
                && let Err(e) = self.send(&client, body)
            {
                self.report_failure(&e);
            }
            for ack in acks {
                let _ = ack.send(());
            }
        }
    }

    fn append(&self, body: &mut String, doc: Map<String, Value>) {
        let created = doc
            .get("@timestamp")
            .and_then(Value::as_str)
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map_or_else(Utc::now, |t| t.with_timezone(&Utc));
        // `create`, not `index`: also valid when the prefix matches a data stream template.
        let action = json!({"create": {"_index": format!("{}-{}", self.index_prefix, created.format("%Y.%m.%d"))}});
        let _ = writeln!(body, "{action}");
        let _ = writeln!(body, "{}", Value::Object(doc));
    }

    fn send(&self, client: &reqwest::blocking::Client, body: String) -> Result<(), String> {
        let mut request = client.post(&self.url).header("content-type", "application/x-ndjson").body(body);
        if let Some(user) = &self.user {
            request = request.basic_auth(user, self.password.as_deref());
        }
        let response = request.send().map_err(|e| format!("{e}"))?;
        let status = response.status();
        let text = response.text().unwrap_or_default();
        if !status.is_success() {
            return Err(format!("HTTP {status}: {}", clip_to(&text, 300)));
        }
        let reply: Value = serde_json::from_str(&text).unwrap_or_default();
        if reply.get("errors").and_then(Value::as_bool) == Some(true) {
            let reason = reply["items"]
                .as_array()
                .and_then(|items| items.iter().find_map(|item| item.get("create")?.get("error").cloned()))
                .map_or_else(|| "unknown".to_string(), |e| clip_to(&e.to_string(), 300));
            return Err(format!("some records rejected: {reason}"));
        }
        Ok(())
    }

    fn report_failure(&mut self, error: &str) {
        let now = Instant::now();
        if self.last_failure_report.is_some_and(|last| now.duration_since(last) < FAILURE_REPORT_INTERVAL) {
            return;
        }
        self.last_failure_report = Some(now);
        eprintln!("WARNING: log center ({}) failed: {error}; dropping records, next report in 60s", self.node);
    }
}

/// Collects an event's or span's fields; `message` and a recorded `error` are kept apart.
#[derive(Default)]
struct Fields {
    map: Map<String, Value>,
    message: String,
    exception: Option<String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.map.insert(field.name().into(), json!(clip(value)));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.map.insert(field.name().into(), json!(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.map.insert(field.name().into(), json!(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.map.insert(field.name().into(), json!(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.map.insert(field.name().into(), json!(value));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        let mut chain = value.to_string();
        let mut source = value.source();
        while let Some(cause) = source {
            let _ = write!(chain, "\ncaused by: {cause}");
            source = cause.source();
        }
        self.map.insert(field.name().into(), json!(value.to_string()));
        self.exception = Some(chain);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.map.insert(field.name().into(), json!(clip(&format!("{value:?}"))));
        }
    }
}

/// Cuts the middle out of an oversized field: the ends say where it started and what failed.
fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_FIELD_CHARS {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let half = MAX_FIELD_CHARS / 2;
    let head: String = chars[..half].iter().collect();
    let tail: String = chars[chars.len() - half..].iter().collect();
    format!("{head}\n... {} characters cut ...\n{tail}", chars.len() - 2 * half)
}

fn clip_to(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|h| h.trim().to_string()))
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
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
