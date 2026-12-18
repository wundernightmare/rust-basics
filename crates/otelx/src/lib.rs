//! OpenTelemetry tracing, W3C trace-context/baggage propagation and ECS logs.
//! OTLP export is opt-in; local HTTP tracing still uses the same propagators.

#![allow(
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::module_name_repetitions
)]

mod config;
mod exporter;
mod sampler;

pub use config::Config;
pub use sampler::prepare_parent;

use std::time::Duration;

use opentelemetry::propagation::TextMapCompositePropagator;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry::KeyValue;
use opentelemetry_otlp::{SpanExporter, WithExportConfig, WithTonicConfig};
use opentelemetry_sdk::propagation::{BaggagePropagator, TraceContextPropagator};
use opentelemetry_sdk::trace::{BatchConfigBuilder, BatchSpanProcessor, SdkTracerProvider};
use opentelemetry_sdk::Resource;
use opentelemetry_semantic_conventions::resource::{
    DEPLOYMENT_ENVIRONMENT_NAME, SERVICE_INSTANCE_ID, SERVICE_NAME, SERVICE_VERSION,
};
use opentelemetry_semantic_conventions::SCHEMA_URL;
use tonic::transport::{Certificate, ClientTlsConfig, Identity};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::exporter::ThrottledExporter;
use crate::sampler::EdgeSampler;

pub struct TracingGuard {
    provider: Option<SdkTracerProvider>,
    shutdown_timeout: Duration,
}

impl Drop for TracingGuard {
    fn drop(&mut self) {
        if let Some(provider) = self.provider.take() {
            if let Err(error) = provider.shutdown_with_timeout(self.shutdown_timeout) {
                tracing::warn!(error = %error, "OTLP tracer shutdown failed");
            }
        }
    }
}

/// Install one subscriber for logs and spans. A second initialization leaves
/// the active subscriber untouched and retains its runtime logging control.
pub fn init(cfg: &Config, logging: &logx::Config) -> anyhow::Result<TracingGuard> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    cfg.validate()?;
    opentelemetry::global::set_text_map_propagator(TextMapCompositePropagator::new(vec![
        Box::new(TraceContextPropagator::new()),
        Box::new(BaggagePropagator::new()),
    ]));

    let mut logging = logging.clone();
    if logging.service == "service" {
        logging.service.clone_from(&cfg.otel_service_name);
    }
    if logging.environment == "development" {
        logging.environment.clone_from(&cfg.otel_environment);
    }
    let (log_layer, log_control) = logx::layer(&logging);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("trace"));
    let registry = tracing_subscriber::registry().with(filter).with(log_layer);
    if !cfg.otel_enabled {
        if registry.try_init().is_ok() {
            log_control.install();
        }
        tracing::info!(service = %cfg.otel_service_name, "tracing export disabled");
        return Ok(TracingGuard {
            provider: None,
            shutdown_timeout: cfg.export_timeout(),
        });
    }

    let batch = BatchConfigBuilder::default()
        .with_max_queue_size(cfg.otel_max_queue_size)
        .with_max_export_batch_size(cfg.otel_max_export_batch_size)
        .with_scheduled_delay(Duration::from_millis(cfg.otel_batch_delay_ms))
        .build();
    let processor = BatchSpanProcessor::builder(ThrottledExporter::new(exporter(cfg)?))
        .with_batch_config(batch)
        .build();
    let provider = SdkTracerProvider::builder()
        .with_span_processor(processor)
        .with_sampler(EdgeSampler::new(
            cfg.otel_sampler_ratio,
            cfg.otel_traces_redraw_remote_parent,
        ))
        .with_resource(resource(cfg))
        .build();
    let tracer = provider.tracer("rust-basics");
    opentelemetry::global::set_tracer_provider(provider.clone());
    if registry
        .with(tracing_opentelemetry::layer().with_tracer(tracer))
        .try_init()
        .is_ok()
    {
        log_control.install();
    }

    tracing::info!(
        service = %cfg.otel_service_name,
        endpoint = %cfg.otel_endpoint,
        sampler_ratio = cfg.otel_sampler_ratio,
        "tracing export enabled"
    );
    Ok(TracingGuard {
        provider: Some(provider),
        shutdown_timeout: cfg.export_timeout(),
    })
}

fn exporter(cfg: &Config) -> anyhow::Result<SpanExporter> {
    let mut builder = SpanExporter::builder()
        .with_tonic()
        .with_endpoint(&cfg.otel_endpoint)
        .with_timeout(cfg.export_timeout());
    let mut tls = ClientTlsConfig::new();
    if let Some(path) = &cfg.otel_exporter_otlp_ca_file {
        let pem = std::fs::read(path)
            .map_err(|error| anyhow::anyhow!("read OTLP CA file {path:?}: {error}"))?;
        tls = tls.ca_certificate(Certificate::from_pem(pem));
    }
    if let (Some(cert), Some(key)) = (
        &cfg.otel_exporter_otlp_client_cert_file,
        &cfg.otel_exporter_otlp_client_key_file,
    ) {
        let cert = std::fs::read(cert)
            .map_err(|error| anyhow::anyhow!("read OTLP client certificate {cert:?}: {error}"))?;
        let key = std::fs::read(key)
            .map_err(|error| anyhow::anyhow!("read OTLP client key {key:?}: {error}"))?;
        tls = tls.identity(Identity::from_pem(cert, key));
    }
    if cfg.otel_exporter_otlp_ca_file.is_some() || cfg.otel_exporter_otlp_client_cert_file.is_some()
    {
        builder = builder.with_tls_config(tls);
    }
    Ok(builder.build()?)
}

fn resource(cfg: &Config) -> Resource {
    let instance = std::env::var("HOSTNAME")
        .ok()
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| format!("pid-{}", std::process::id()));
    Resource::builder_empty()
        .with_schema_url(Vec::<KeyValue>::new(), SCHEMA_URL)
        .with_attributes([
            KeyValue::new(SERVICE_NAME, cfg.otel_service_name.clone()),
            KeyValue::new(SERVICE_VERSION, env!("CARGO_PKG_VERSION")),
            KeyValue::new(SERVICE_INSTANCE_ID, instance),
            KeyValue::new(DEPLOYMENT_ENVIRONMENT_NAME, cfg.otel_environment.clone()),
        ])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_declares_the_sdk_semantic_conventions() {
        let resource = resource(&Config::default());
        assert_eq!(resource.schema_url(), Some(SCHEMA_URL));
        match resource.get(&opentelemetry::Key::from_static_str(SERVICE_NAME)) {
            Some(opentelemetry::Value::String(name)) => assert_eq!(name.as_str(), "service"),
            other => panic!("unexpected service.name: {other:?}"),
        }
        assert!(resource
            .get(&opentelemetry::Key::from_static_str(
                DEPLOYMENT_ENVIRONMENT_NAME
            ))
            .is_some());
    }
}
