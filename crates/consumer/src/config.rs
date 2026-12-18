//! Consumer worker configuration, populated from `CONSUMER_`-prefixed
//! environment variables (env-only, mirroring `heartbeat` — the YAML config-file
//! story is shown in `tasks`).

use serde::Deserialize;

/// Carries the shared HTTP fields (for the health/metrics server) plus the
/// broker subscription and tracing settings. All keys are prefixed `CONSUMER_`:
///
/// | Variable                   | Default        | Meaning                       |
/// | -------------------------- | -------------- | ----------------------------- |
/// | `CONSUMER_ADDR`            | `0.0.0.0:8083` | API listener (operations use `CONSUMER_ADMIN_ADDR`) |
/// | `CONSUMER_LOG_LEVEL`       | `info`         | log level                     |
/// | `CONSUMER_LOG_FORMAT`      | `json`         | `json` or `text`              |
/// | `CONSUMER_KAFKA_BROKERS`   | `localhost:9092` | comma-separated seeds       |
/// | `CONSUMER_KAFKA_TOPIC`     | `tasks.events` | topic to drain                |
/// | `CONSUMER_KAFKA_GROUP`     | `tasks-consumer` | consumer group id           |
/// | `CONSUMER_OTEL_ENABLED`    | `false`        | export traces                 |
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default = "default_addr")]
    pub addr: String,
    #[serde(default = "default_admin_addr")]
    pub admin_addr: String,
    #[serde(default = "default_shutdown_secs")]
    pub shutdown_timeout_secs: u64,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_log_format")]
    pub log_format: String,

    #[serde(default = "default_brokers")]
    pub kafka_brokers: String,
    #[serde(default = "default_topic")]
    pub kafka_topic: String,
    #[serde(default = "default_group")]
    pub kafka_group: String,
    #[serde(default = "default_probe_secs")]
    pub kafka_probe_secs: u64,

    #[serde(default)]
    pub otel_enabled: bool,
    #[serde(default = "default_service")]
    pub otel_service_name: String,
    #[serde(default = "default_endpoint")]
    pub otel_endpoint: String,
    #[serde(default = "default_ratio")]
    pub otel_sampler_ratio: f64,

    #[serde(flatten)]
    pub http: httpx::Config,
    #[serde(flatten)]
    pub otel: otelx::Config,
}

fn default_addr() -> String {
    "0.0.0.0:8083".to_owned()
}
fn default_admin_addr() -> String {
    "127.0.0.1:28094".to_owned()
}
fn default_shutdown_secs() -> u64 {
    10
}
fn default_log_level() -> String {
    "info".to_owned()
}
fn default_log_format() -> String {
    "json".to_owned()
}
fn default_brokers() -> String {
    "localhost:9092".to_owned()
}
fn default_topic() -> String {
    "tasks.events".to_owned()
}
fn default_group() -> String {
    "tasks-consumer".to_owned()
}
fn default_probe_secs() -> u64 {
    5
}
fn default_service() -> String {
    "consumer".to_owned()
}
fn default_endpoint() -> String {
    "http://localhost:4317".to_owned()
}
fn default_ratio() -> f64 {
    1.0
}

impl Config {
    /// Parse from `CONSUMER_`-prefixed environment variables.
    pub fn from_env() -> anyhow::Result<Self> {
        httpx::load_yaml(None, "CONSUMER_")
    }

    #[must_use]
    pub fn httpx(&self) -> httpx::Config {
        httpx::Config {
            addr: self.addr.clone(),
            admin_addr: self.admin_addr.clone(),
            service_name: self.otel_service_name.clone(),
            service_environment: self.otel.otel_environment.clone(),
            otel_traces_redraw_remote_parent: self.otel.otel_traces_redraw_remote_parent,
            shutdown_timeout_secs: self.shutdown_timeout_secs,
            log_level: self.log_level.clone(),
            log_format: self.log_format.clone(),
            ..self.http.clone()
        }
    }

    #[must_use]
    pub fn kafka(&self) -> kafka::Config {
        kafka::Config {
            kafka_brokers: self.kafka_brokers.clone(),
            kafka_topic: self.kafka_topic.clone(),
            kafka_group: self.kafka_group.clone(),
            kafka_client_id: "consumer".to_owned(),
            kafka_probe_secs: self.kafka_probe_secs,
        }
    }

    #[must_use]
    pub fn otelx(&self) -> otelx::Config {
        otelx::Config {
            otel_enabled: self.otel_enabled,
            otel_service_name: self.otel_service_name.clone(),
            otel_endpoint: self.otel_endpoint.clone(),
            otel_sampler_ratio: self.otel_sampler_ratio,
            ..self.otel.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_booleans_reach_nested_http_config() {
        temp_env::with_var("CONSUMER_ADMIN_INSECURE", Some("true"), || {
            let config = Config::from_env().expect("typed environment config");
            assert!(config.httpx().admin_insecure);
            assert_eq!(config.httpx().admin_addr, "127.0.0.1:28094");
        });
    }
}
