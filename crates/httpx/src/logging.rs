use crate::Config;

/// Install the shared ECS logger for a service without an OTLP exporter.
/// A second initialization keeps the active subscriber and returns its control.
pub fn init_tracing(level: &str, format: &str) -> logx::LogControl {
    logx::init(&logx::Config {
        level: level.to_owned(),
        format: format.to_owned(),
        ..logx::Config::default()
    })
}

pub(crate) fn log_config(config: &Config) -> logx::Config {
    logx::Config {
        service: config.service_name.clone(),
        environment: config.service_environment.clone(),
        level: config.log_level.clone(),
        format: config.log_format.clone(),
        redact_keys: config
            .log_redact_keys
            .split(',')
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
            .collect(),
        sample_initial: config.log_sample_initial,
        sample_thereafter: config.log_sample_thereafter,
        sample_tick_ms: config.log_sample_tick_ms,
        level_max_ttl_secs: config.log_level_max_ttl_secs,
        ..logx::Config::default()
    }
}
