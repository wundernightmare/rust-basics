use std::sync::Mutex;
use std::time::{Duration, Instant};

use opentelemetry_otlp::SpanExporter;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::SpanData;
use opentelemetry_sdk::Resource;

/// Keeps the exporter's retry policy while bounding duplicate failure logs.
#[derive(Debug)]
pub(crate) struct ThrottledExporter {
    inner: SpanExporter,
    last_warning: Mutex<Option<Instant>>,
    interval: Duration,
}

impl ThrottledExporter {
    pub fn new(inner: SpanExporter) -> Self {
        Self {
            inner,
            last_warning: Mutex::new(None),
            interval: Duration::from_secs(30),
        }
    }

    fn should_log(&self) -> bool {
        let now = Instant::now();
        let mut last = self
            .last_warning
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|last| now.saturating_duration_since(last) < self.interval) {
            return false;
        }
        *last = Some(now);
        true
    }

    fn log_error(&self, error: &opentelemetry_sdk::error::OTelSdkError, batch_size: usize) {
        if self.should_log() {
            tracing::warn!(error = %error, batch_size, "OTLP span export failed");
        }
    }
}

impl opentelemetry_sdk::trace::SpanExporter for ThrottledExporter {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let batch_size = batch.len();
        let result = self.inner.export(batch).await;
        if let Err(error) = &result {
            self.log_error(error, batch_size);
        }
        result
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn repeated_failures_share_a_warning_window() {
        let exporter = ThrottledExporter {
            inner: SpanExporter::builder()
                .with_tonic()
                .build()
                .expect("exporter"),
            last_warning: Mutex::new(None),
            interval: Duration::from_secs(60),
        };
        assert!(exporter.should_log());
        assert!((0..10).all(|_| !exporter.should_log()));
    }
}
