use std::time::Duration;

use serde::Deserialize;

/// OTLP/gRPC exporter and service-resource configuration.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub otel_enabled: bool,
    #[serde(default = "default_service")]
    pub otel_service_name: String,
    #[serde(default = "default_environment")]
    pub otel_environment: String,
    #[serde(default = "default_endpoint")]
    pub otel_endpoint: String,
    #[serde(default = "default_ratio")]
    pub otel_sampler_ratio: f64,
    #[serde(default = "default_redraw_remote_parent")]
    pub otel_traces_redraw_remote_parent: bool,
    #[serde(default)]
    pub otel_exporter_otlp_ca_file: Option<String>,
    #[serde(default)]
    pub otel_exporter_otlp_client_cert_file: Option<String>,
    #[serde(default)]
    pub otel_exporter_otlp_client_key_file: Option<String>,
    #[serde(default = "default_export_timeout_secs")]
    pub otel_export_timeout_secs: u64,
    #[serde(default = "default_batch_delay_ms")]
    pub otel_batch_delay_ms: u64,
    #[serde(default = "default_max_queue_size")]
    pub otel_max_queue_size: usize,
    #[serde(default = "default_max_export_batch_size")]
    pub otel_max_export_batch_size: usize,
}

fn default_service() -> String {
    "service".to_owned()
}
fn default_environment() -> String {
    "development".to_owned()
}
fn default_endpoint() -> String {
    "http://localhost:4317".to_owned()
}
fn default_ratio() -> f64 {
    1.0
}
fn default_redraw_remote_parent() -> bool {
    true
}
fn default_export_timeout_secs() -> u64 {
    10
}
fn default_batch_delay_ms() -> u64 {
    1_000
}
fn default_max_queue_size() -> usize {
    2_048
}
fn default_max_export_batch_size() -> usize {
    512
}

impl Config {
    pub fn from_env(prefix: &str) -> Result<Self, envy::Error> {
        envy::prefixed(prefix).from_env::<Self>()
    }

    pub fn export_timeout(&self) -> Duration {
        Duration::from_secs(self.otel_export_timeout_secs)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if !(0.0..=1.0).contains(&self.otel_sampler_ratio) || !self.otel_sampler_ratio.is_finite() {
            anyhow::bail!("otel_sampler_ratio must be finite and between 0 and 1");
        }
        if self.otel_export_timeout_secs == 0
            || self.otel_batch_delay_ms == 0
            || self.otel_max_queue_size == 0
            || self.otel_max_export_batch_size == 0
        {
            anyhow::bail!("OTLP timeouts, delay, queue and batch size must be positive");
        }
        if self.otel_exporter_otlp_client_cert_file.is_some()
            != self.otel_exporter_otlp_client_key_file.is_some()
        {
            anyhow::bail!("OTLP client certificate and key must be configured together");
        }
        if !self.otel_endpoint.starts_with("http://") && !self.otel_endpoint.starts_with("https://")
        {
            anyhow::bail!("otel_endpoint must use http:// or https://");
        }
        if self.otel_endpoint.starts_with("http://")
            && (self.otel_exporter_otlp_ca_file.is_some()
                || self.otel_exporter_otlp_client_cert_file.is_some())
        {
            anyhow::bail!("OTLP TLS files require an https:// endpoint");
        }
        Ok(())
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            otel_enabled: false,
            otel_service_name: default_service(),
            otel_environment: default_environment(),
            otel_endpoint: default_endpoint(),
            otel_sampler_ratio: default_ratio(),
            otel_traces_redraw_remote_parent: default_redraw_remote_parent(),
            otel_exporter_otlp_ca_file: None,
            otel_exporter_otlp_client_cert_file: None,
            otel_exporter_otlp_client_key_file: None,
            otel_export_timeout_secs: default_export_timeout_secs(),
            otel_batch_delay_ms: default_batch_delay_ms(),
            otel_max_queue_size: default_max_queue_size(),
            otel_max_export_batch_size: default_max_export_batch_size(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_sampling_and_incomplete_mtls() {
        assert!(Config {
            otel_sampler_ratio: f64::NAN,
            ..Config::default()
        }
        .validate()
        .is_err());
        assert!(Config {
            otel_exporter_otlp_client_cert_file: Some("client.pem".to_owned()),
            ..Config::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn plaintext_local_endpoint_uses_explicit_scheme() {
        Config::default().validate().expect("default config");
        assert!(Config {
            otel_endpoint: "localhost:4317".to_owned(),
            ..Config::default()
        }
        .validate()
        .is_err());
    }
}
