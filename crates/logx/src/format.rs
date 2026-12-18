use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use crate::context::TraceIds;
use serde_json::{Map, Value};
use time::format_description::well_known::Rfc3339;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

use crate::redact::redact_named;
use crate::{Config, LogControl, RequestContext};

pub(crate) struct Formatter {
    control: LogControl,
    service: Arc<str>,
    version: Arc<str>,
    environment: Arc<str>,
    hostname: Arc<str>,
    redact_keys: Arc<HashSet<String>>,
    text: bool,
}

impl Formatter {
    pub fn new(config: &Config, control: LogControl) -> Self {
        Self {
            control,
            service: Arc::from(config.service.as_str()),
            version: Arc::from(config.version.as_str()),
            environment: Arc::from(config.environment.as_str()),
            hostname: Arc::from(
                std::env::var("HOSTNAME")
                    .ok()
                    .filter(|hostname| !hostname.is_empty())
                    .unwrap_or_else(|| "unknown".to_owned()),
            ),
            redact_keys: Arc::new(
                config
                    .redact_keys
                    .iter()
                    .map(|key| key.trim().to_lowercase())
                    .filter(|key| !key.is_empty())
                    .collect(),
            ),
            text: config.format.eq_ignore_ascii_case("text"),
        }
    }
}

impl<S, N> FormatEvent<S, N> for Formatter
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let scope = ctx.event_scope().into_iter().flatten().collect::<Vec<_>>();
        let debug = scope.iter().any(|span| {
            span.extensions()
                .get::<RequestContext>()
                .is_some_and(|context| context.debug)
        });
        let metadata = event.metadata();
        let mut visitor = FieldVisitor::new(&self.redact_keys);
        event.record(&mut visitor);
        if visitor.message.is_empty() {
            visitor.message = visitor.fields.remove("name").map_or_else(
                || metadata.name().to_owned(),
                |value| match value {
                    Value::String(name) => name,
                    value => value.to_string(),
                },
            );
        }
        if !debug
            && !self
                .control
                .sampler()
                .allow(*metadata.level(), &visitor.message)
        {
            return Ok(());
        }

        let mut fields = Map::new();
        for span in scope.iter().rev() {
            if let Some(context) = span.extensions().get::<RequestContext>() {
                if !context.request_id.is_empty() {
                    fields.insert(
                        "http.request.id".to_owned(),
                        Value::String(context.request_id.clone()),
                    );
                }
            }
        }
        fields.extend(visitor.fields);
        let context = scope
            .first()
            .and_then(|span| span.extensions().get::<TraceIds>().cloned());
        insert_context(&mut fields, context.as_ref());

        if self.text {
            write!(
                writer,
                "{} {} {} {}",
                timestamp()?,
                metadata.level().as_str().to_ascii_lowercase(),
                self.service,
                visitor.message
            )?;
            for (key, value) in fields {
                write!(writer, " {key}={value}")?;
            }
            return writeln!(writer);
        }

        let line = self.json_record(metadata, visitor.message, fields)?;
        writeln!(writer, "{line}")
    }
}

impl Formatter {
    fn json_record(
        &self,
        metadata: &tracing::Metadata<'_>,
        message: String,
        fields: Map<String, Value>,
    ) -> Result<String, fmt::Error> {
        let mut line = Map::new();
        line.insert("@timestamp".to_owned(), Value::String(timestamp()?));
        line.insert(
            "log.level".to_owned(),
            Value::String(metadata.level().as_str().to_ascii_lowercase()),
        );
        line.insert("message".to_owned(), Value::String(message));
        line.insert("ecs.version".to_owned(), Value::String("8.11.0".to_owned()));
        line.insert(
            "service.name".to_owned(),
            Value::String(self.service.to_string()),
        );
        line.insert(
            "service.version".to_owned(),
            Value::String(self.version.to_string()),
        );
        line.insert(
            "service.environment".to_owned(),
            Value::String(self.environment.to_string()),
        );
        line.insert(
            "process.pid".to_owned(),
            Value::Number(std::process::id().into()),
        );
        line.insert(
            "host.hostname".to_owned(),
            Value::String(self.hostname.to_string()),
        );
        line.insert(
            "log.logger".to_owned(),
            Value::String(metadata.target().to_owned()),
        );
        if let Some(file) = metadata.file() {
            line.insert(
                "log.origin.file.name".to_owned(),
                Value::String(file.to_owned()),
            );
        }
        if let Some(line_number) = metadata.line() {
            line.insert(
                "log.origin.file.line".to_owned(),
                Value::Number(line_number.into()),
            );
        }
        line.extend(fields);
        serde_json::to_string(&Value::Object(line)).map_err(|_| fmt::Error)
    }
}

fn insert_context(fields: &mut Map<String, Value>, context: Option<&TraceIds>) {
    let Some(context) = context else {
        return;
    };
    let trace_key = if context.sampled {
        "trace.id"
    } else {
        "trace.unsampled_id"
    };
    fields.insert(
        trace_key.to_owned(),
        Value::String(context.trace_id.clone()),
    );
    fields.insert("span.id".to_owned(), Value::String(context.span_id.clone()));
}

struct FieldVisitor<'a> {
    message: String,
    fields: Map<String, Value>,
    redact_keys: &'a HashSet<String>,
}

impl FieldVisitor<'_> {
    fn new(redact_keys: &HashSet<String>) -> FieldVisitor<'_> {
        FieldVisitor {
            message: String::new(),
            fields: Map::new(),
            redact_keys,
        }
    }

    fn insert(&mut self, field: &Field, value: Value) {
        let name = field.name();
        if name == "message" {
            self.message = match value {
                Value::String(message) => message,
                value => value.to_string(),
            };
        } else if !name.starts_with("log.") {
            self.fields.insert(
                ecs_name(name).to_owned(),
                redact_named(name, &value, self.redact_keys),
            );
        }
    }
}

impl Visit for FieldVisitor<'_> {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.insert(field, Value::from(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field, Value::from(value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.insert(field, Value::String(value.to_owned()));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.record_str(field, &value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let text = format!("{value:?}");
        let value = if field.name() != "message" && (text.starts_with('{') || text.starts_with('['))
        {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        } else {
            Value::String(text)
        };
        self.insert(field, value);
    }
}

fn ecs_name(name: &str) -> &str {
    match name {
        "trace_id" => "trace.id",
        "trace_unsampled_id" => "trace.unsampled_id",
        "span_id" => "span.id",
        "request_id" => "http.request.id",
        "method" => "http.request.method",
        "status" => "http.response.status_code",
        "path" => "url.path",
        "error" | "err" => "error.message",
        "stack" => "error.stack_trace",
        "panic" => "error.type",
        name => name,
    }
}

fn timestamp() -> Result<String, fmt::Error> {
    time::OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(|_| fmt::Error)
}
