use std::path::Path;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_yaml_ng::{Mapping, Value};

/// Load YAML defaults overlaid with prefixed environment variables. A missing
/// file is allowed; malformed YAML and mismatched field types are errors.
pub fn load_yaml<T: DeserializeOwned>(path: Option<&str>, env_prefix: &str) -> anyhow::Result<T> {
    let mut root: Value = match path {
        Some(p) if Path::new(p).exists() => serde_yaml_ng::from_str(&std::fs::read_to_string(p)?)?,
        _ => Value::Mapping(Mapping::new()),
    };
    let map = root
        .as_mapping_mut()
        .ok_or_else(|| anyhow::anyhow!("httpx: YAML config root must be a mapping"))?;

    for (key, val) in std::env::vars() {
        let Some(rest) = key.strip_prefix(env_prefix) else {
            continue;
        };
        let parsed: Value = serde_yaml_ng::from_str(&val).unwrap_or(Value::String(val.clone()));
        map.insert(Value::String(rest.to_lowercase()), parsed);
    }

    Ok(serde_yaml_ng::from_value(root)?)
}

/// Shared API, operations-listener, request-budget and logging configuration.
#[derive(Clone, Deserialize)]
pub struct Config {
    #[serde(default = "default_addr")]
    pub addr: String,
    #[serde(default = "default_admin_addr")]
    pub admin_addr: String,
    #[serde(default)]
    pub admin_token: Option<String>,
    #[serde(default)]
    pub admin_insecure: bool,
    #[serde(default = "default_shutdown_secs")]
    pub shutdown_timeout_secs: u64,
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_request_timeout_min_ms")]
    pub request_timeout_min_ms: u64,
    #[serde(default = "default_health_check_interval_ms")]
    pub health_check_interval_ms: u64,
    #[serde(default = "default_service_name")]
    pub service_name: String,
    #[serde(default = "default_service_environment")]
    pub service_environment: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_log_format")]
    pub log_format: String,
    #[serde(default)]
    pub log_redact_keys: String,
    #[serde(default = "default_sample_initial")]
    pub log_sample_initial: u64,
    #[serde(default = "default_sample_thereafter")]
    pub log_sample_thereafter: u64,
    #[serde(default = "default_sample_tick_ms")]
    pub log_sample_tick_ms: u64,
    #[serde(default = "default_level_max_ttl_secs")]
    pub log_level_max_ttl_secs: u64,
    #[serde(default = "default_redraw_remote_parent")]
    pub otel_traces_redraw_remote_parent: bool,
    #[serde(default)]
    pub debug_trace_token: Option<String>,
    #[serde(default)]
    pub debug_trace_trust_remote: bool,
}

fn default_addr() -> String {
    "0.0.0.0:8080".to_owned()
}
fn default_admin_addr() -> String {
    "127.0.0.1:28091".to_owned()
}
fn default_shutdown_secs() -> u64 {
    10
}
fn default_request_timeout_ms() -> u64 {
    30_000
}
fn default_request_timeout_min_ms() -> u64 {
    10
}
fn default_health_check_interval_ms() -> u64 {
    1_000
}
fn default_service_name() -> String {
    "service".to_owned()
}
fn default_service_environment() -> String {
    "development".to_owned()
}
fn default_log_level() -> String {
    "info".to_owned()
}
fn default_log_format() -> String {
    "json".to_owned()
}
fn default_sample_initial() -> u64 {
    100
}
fn default_sample_thereafter() -> u64 {
    100
}
fn default_sample_tick_ms() -> u64 {
    1_000
}
fn default_level_max_ttl_secs() -> u64 {
    86_400
}
fn default_redraw_remote_parent() -> bool {
    true
}

impl std::fmt::Debug for Config {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Config")
            .field("addr", &self.addr)
            .field("admin_addr", &self.admin_addr)
            .field(
                "admin_token",
                &self.admin_token.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "debug_trace_token",
                &self.debug_trace_token.as_ref().map(|_| "[redacted]"),
            )
            .field("service_name", &self.service_name)
            .field("log_level", &self.log_level)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Parse from `PREFIX`-prefixed environment variables (use `""` for none).
    pub fn from_env(prefix: &str) -> Result<Self, envy::Error> {
        envy::prefixed(prefix).from_env::<Self>()
    }

    pub fn shutdown_timeout(&self) -> Duration {
        Duration::from_secs(self.shutdown_timeout_secs)
    }

    pub fn request_timeout(&self) -> Option<Duration> {
        (self.request_timeout_ms > 0).then(|| Duration::from_millis(self.request_timeout_ms))
    }

    /// Operational endpoints require a bearer token outside a loopback listener
    /// unless the explicit local-development override is enabled.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.request_timeout_min_ms == 0
            || (self.request_timeout_ms > 0
                && self.request_timeout_min_ms > self.request_timeout_ms)
        {
            anyhow::bail!(
                "request_timeout_min_ms must be positive and no greater than request_timeout_ms"
            );
        }
        if self.health_check_interval_ms == 0 {
            anyhow::bail!("health_check_interval_ms must be positive");
        }
        let addr: std::net::SocketAddr = self.admin_addr.parse().map_err(|error| {
            anyhow::anyhow!("invalid admin listen addr {:?}: {error}", self.admin_addr)
        })?;
        if !addr.ip().is_loopback()
            && self.admin_token.as_deref().is_none_or(str::is_empty)
            && !self.admin_insecure
        {
            anyhow::bail!("admin_token is required for a non-loopback admin listener (or set admin_insecure=true locally)");
        }
        Ok(())
    }

    pub fn log_config(&self) -> logx::Config {
        crate::logging::log_config(self)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            addr: default_addr(),
            admin_addr: default_admin_addr(),
            admin_token: None,
            admin_insecure: false,
            shutdown_timeout_secs: default_shutdown_secs(),
            request_timeout_ms: default_request_timeout_ms(),
            request_timeout_min_ms: default_request_timeout_min_ms(),
            health_check_interval_ms: default_health_check_interval_ms(),
            service_name: default_service_name(),
            service_environment: default_service_environment(),
            log_level: default_log_level(),
            log_format: default_log_format(),
            log_redact_keys: String::new(),
            log_sample_initial: default_sample_initial(),
            log_sample_thereafter: default_sample_thereafter(),
            log_sample_tick_ms: default_sample_tick_ms(),
            log_level_max_ttl_secs: default_level_max_ttl_secs(),
            otel_traces_redraw_remote_parent: default_redraw_remote_parent(),
            debug_trace_token: None,
            debug_trace_trust_remote: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_outside_loopback_requires_explicit_security_decision() {
        let config = Config {
            admin_addr: "0.0.0.0:9090".to_owned(),
            ..Config::default()
        };
        assert!(config.validate().is_err());
        Config {
            admin_token: Some("secret".to_owned()),
            ..config.clone()
        }
        .validate()
        .expect("token secures the listener");
        Config {
            admin_insecure: true,
            ..config
        }
        .validate()
        .expect("explicit local override");
    }
}
