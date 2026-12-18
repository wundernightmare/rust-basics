//! ECS logging with bounded per-message sampling and runtime log levels.
//! Install the layer beneath `tracing-opentelemetry` so log records carry
//! the current trace and span IDs even when no OTLP exporter is configured.

#![allow(
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::module_name_repetitions
)]

mod config;
mod context;
mod control;
mod format;
mod redact;
mod sampling;

pub use config::Config;
pub use control::{LogControl, LogLevel, LogLevelState};
pub use redact::{is_secret_key, redact, redact_text, REDACTED, TRUNCATED};

use std::fmt;

use serde::Serialize;
use tracing::{Metadata, Span, Subscriber};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Filter, SubscriberExt};
use tracing_subscriber::registry::{LookupSpan, Registry};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

#[derive(Debug, Default)]
pub struct RequestContext {
    pub request_id: String,
    pub debug: bool,
}

/// Attach an inbound request ID to its span for all logs in that request.
pub fn set_request_id(span: &Span, request_id: String) -> bool {
    update_request(span, |context| context.request_id = request_id)
}

/// Bypass both the configured level and sampling for a deliberately debugged request.
pub fn enable_debug(span: &Span) -> bool {
    update_request(span, |context| context.debug = true)
}

fn update_request(span: &Span, update: impl FnOnce(&mut RequestContext)) -> bool {
    span.with_subscriber(|(id, subscriber)| {
        let Some(registry) = subscriber.downcast_ref::<Registry>() else {
            return false;
        };
        let Some(span) = registry.span(id) else {
            return false;
        };
        let mut extensions = span.extensions_mut();
        if let Some(context) = extensions.get_mut::<RequestContext>() {
            update(context);
        } else {
            let mut context = RequestContext::default();
            update(&mut context);
            extensions.replace(context);
        }
        true
    })
    .unwrap_or(false)
}

/// Pass a serializable value through recursive redaction as a JSON object.
/// Use `payload = ?logx::json(&value)` in a `tracing` event.
pub fn json<T: Serialize>(value: &T) -> Json<'_, T> {
    Json(value)
}

pub struct Json<'a, T>(&'a T);

impl<T: Serialize> fmt::Debug for Json<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match serde_json::to_string(self.0) {
            Ok(value) => formatter.write_str(&value),
            Err(_) => formatter.write_str("\"[unserializable]\""),
        }
    }
}

#[derive(Clone)]
struct LevelFilter {
    control: LogControl,
}

impl<S> Filter<S> for LevelFilter
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn enabled(&self, metadata: &Metadata<'_>, ctx: &Context<'_, S>) -> bool {
        let debug = ctx.lookup_current().is_some_and(|span| {
            span.scope().any(|span| {
                span.extensions()
                    .get::<RequestContext>()
                    .is_some_and(|context| context.debug)
            })
        });
        debug || self.control.level().enabled(*metadata.level())
    }
}

/// Build a layer and its independent runtime control, writing to stdout.
pub fn layer<S>(config: &Config) -> (impl Layer<S>, LogControl)
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    layer_with_writer(config, std::io::stdout)
}

/// Build a layer with an explicit writer, useful for embedding and tests.
pub fn layer_with_writer<S, W>(config: &Config, writer: W) -> (impl Layer<S>, LogControl)
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    let control = LogControl::new(config);
    let formatter = format::Formatter::new(config, control.clone());
    let layer = context::TraceContextLayer
        .and_then(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .event_format(formatter)
                .with_writer(writer),
        )
        .with_filter(LevelFilter {
            control: control.clone(),
        });
    (layer, control)
}

/// Install stdout logging globally. A second initialization keeps the active
/// subscriber and returns its control. `RUST_LOG` adds target-level filtering.
pub fn init(config: &Config) -> LogControl {
    let (layer, control) = layer(config);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("trace"));
    if tracing_subscriber::registry()
        .with(filter)
        .with(layer)
        .try_init()
        .is_ok()
    {
        control.clone().install();
    }
    LogControl::current().unwrap_or(control)
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{json, Value};
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("buffer").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Buffer {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl Buffer {
        fn lines(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().expect("buffer").clone())
                .expect("utf8")
                .lines()
                .map(|line| serde_json::from_str(line).expect("JSON log"))
                .collect()
        }
    }

    fn config() -> Config {
        Config {
            service: "tasks".to_owned(),
            version: "1.2.3".to_owned(),
            environment: "test".to_owned(),
            sample_initial: 1,
            ..Config::default()
        }
    }

    #[test]
    fn writes_ecs_redacts_nested_json_and_samples_low_severity() {
        let buffer = Buffer::default();
        let (layer, _) = layer_with_writer(&config(), buffer.clone());
        let subscriber = Registry::default().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(
                payload = ?json(&json!({"password": "secret", "nested": [{"token": "abc"}]})),
                "fetch failed"
            );
            tracing::info!("fetch failed");
            tracing::warn!(authorization = "Bearer secret", "retry exhausted");
        });

        let lines = buffer.lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["message"], "fetch failed");
        assert_eq!(lines[0]["ecs.version"], "8.11.0");
        assert_eq!(lines[0]["service.name"], "tasks");
        assert_eq!(lines[0]["service.version"], "1.2.3");
        assert_eq!(lines[0]["service.environment"], "test");
        assert_eq!(lines[0]["payload"]["password"], REDACTED);
        assert_eq!(lines[0]["payload"]["nested"][0]["token"], REDACTED);
        assert_eq!(lines[1]["authorization"], REDACTED);
        assert_eq!(lines[1]["log.level"], "warn");
        assert!(lines[0]["@timestamp"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z')));
        assert!(!buffer
            .lines()
            .iter()
            .any(|line| line.to_string().contains("secret")));
    }

    #[test]
    fn debug_request_bypasses_level_and_sampling_and_carries_request_id() {
        let buffer = Buffer::default();
        let (layer, control) = layer_with_writer(&config(), buffer.clone());
        let subscriber = Registry::default().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("http.request");
            assert!(set_request_id(&span, "request-123".to_owned()));
            assert!(enable_debug(&span));
            span.in_scope(|| {
                tracing::debug!("debug once");
                tracing::debug!("debug once");
            });
        });
        assert_eq!(buffer.lines().len(), 2);
        assert!(buffer
            .lines()
            .iter()
            .all(|line| line["http.request.id"] == "request-123"));
        assert_eq!(control.snapshot().level, "info");
    }

    #[test]
    fn runtime_level_takes_effect_immediately() {
        let buffer = Buffer::default();
        let (layer, control) = layer_with_writer(&config(), buffer.clone());
        let subscriber = Registry::default().with(layer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("filtered");
            control.set_level(LogLevel::Debug, Some(Duration::ZERO));
            tracing::debug!("visible");
        });
        assert_eq!(buffer.lines().len(), 1);
        assert_eq!(buffer.lines()[0]["message"], "visible");
        control.reset_level();
        assert_eq!(control.snapshot().level, "info");
    }

    #[test]
    fn text_output_is_readable_and_redacted() {
        let buffer = Buffer::default();
        let config = Config {
            format: "text".to_owned(),
            ..config()
        };
        let (layer, _) = layer_with_writer(&config, buffer.clone());
        tracing::subscriber::with_default(Registry::default().with(layer), || {
            tracing::info!(url = "postgres://user:pass@localhost/db", "started");
        });
        let text = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf8");
        assert!(text.contains("info tasks started"), "{text}");
        assert!(
            text.contains("postgres://user:xxxxx@localhost/db"),
            "{text}"
        );
        assert!(!text.contains(":pass@"), "{text}");
    }
}
