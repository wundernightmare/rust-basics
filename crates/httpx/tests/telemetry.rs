use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::Router;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{
    InMemorySpanExporter, InMemorySpanExporterBuilder, SdkTracerProvider,
};
use serde_json::{json, Value};
use tower::ServiceExt;
use tracing::instrument::WithSubscriber as _;
use tracing_subscriber::layer::SubscriberExt;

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

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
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

#[tokio::test]
async fn logs_spans_and_metrics_describe_the_same_bounded_request() {
    let exporter = InMemorySpanExporterBuilder::new().build();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let tracer = provider.tracer("telemetry-contract");
    opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
    let buffer = Buffer::default();
    let (log_layer, _) = logx::layer_with_writer(
        &logx::Config {
            service: "tasks".to_owned(),
            sample_initial: 0,
            ..logx::Config::default()
        },
        buffer.clone(),
    );
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(tracer))
        .with(log_layer);
    let server = httpx::Server::new(httpx::Config {
        debug_trace_token: Some("local-debug-token".to_owned()),
        ..httpx::Config::default()
    })
    .with_routes(Router::new().route(
        "/tasks/{id}",
        post(|| async {
            tracing::debug!(
                payload = ?logx::json(&json!({"password": "must-not-leak"})),
                "task.create.debug"
            );
            StatusCode::CREATED
        }),
    ));

    let response = server
        .router()
        .oneshot(
            Request::post("/tasks/123")
                .header("x-request-id", "request-contract")
                .header("x-debug-trace", "local-debug-token")
                .header(
                    "traceparent",
                    "00-0102030405060708090a0b0c0d0e0f10-0102030405060708-01",
                )
                .body(Body::empty())
                .expect("request"),
        )
        .with_subscriber(subscriber)
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.headers().get("x-request-id").expect("request ID"),
        "request-contract"
    );

    assert_contract(&exporter, &buffer);

    let metrics = server.metrics.render();
    assert!(metrics.contains(r#"route="/tasks/{id}""#), "{metrics}");
    assert!(!metrics.contains("/tasks/123"), "{metrics}");
    assert!(!metrics.lines().any(|line| {
        line.starts_with("http_request_duration_seconds") && line.contains("status=")
    }));
    drop(provider);
}

fn assert_contract(exporter: &InMemorySpanExporter, buffer: &Buffer) {
    let spans = exporter.get_finished_spans().expect("spans");
    let span = spans
        .iter()
        .find(|span| span.name == "http.request")
        .unwrap_or_else(|| {
            panic!(
                "HTTP server span missing: {spans:?}; logs: {:?}",
                buffer.lines()
            )
        });
    assert_eq!(span.span_kind, opentelemetry::trace::SpanKind::Server);
    assert_eq!(
        span.span_context.trace_id().to_string(),
        "0102030405060708090a0b0c0d0e0f10"
    );
    assert_eq!(
        span.attributes
            .iter()
            .find(|attribute| attribute.key.as_str() == "http.request.id")
            .map(|attribute| attribute.value.as_str()),
        Some("request-contract".into())
    );
    assert_eq!(
        span.attributes
            .iter()
            .find(|attribute| attribute.key.as_str() == "http.route")
            .map(|attribute| attribute.value.as_str()),
        Some("/tasks/{id}".into())
    );
    let trace_id = span.span_context.trace_id().to_string();
    let span_id = span.span_context.span_id().to_string();
    let lines = buffer.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    for line in &lines {
        assert_eq!(line["trace.id"], trace_id, "{lines:?}");
        assert_eq!(line["span.id"], span_id);
        assert_eq!(line["http.request.id"], "request-contract");
        assert_eq!(line["service.name"], "tasks");
    }
    assert_eq!(lines[0]["payload"]["password"], "[redacted]");
    assert!(lines
        .iter()
        .all(|line| !line.to_string().contains("must-not-leak")));
}
