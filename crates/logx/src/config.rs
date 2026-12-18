#[derive(Debug, Clone)]
pub struct Config {
    pub service: String,
    pub version: String,
    pub environment: String,
    pub level: String,
    pub format: String,
    pub redact_keys: Vec<String>,
    pub sample_initial: u64,
    pub sample_thereafter: u64,
    pub sample_tick_ms: u64,
    pub level_max_ttl_secs: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            service: "service".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            environment: "development".to_owned(),
            level: "info".to_owned(),
            format: "json".to_owned(),
            redact_keys: Vec::new(),
            sample_initial: 100,
            sample_thereafter: 100,
            sample_tick_ms: 1_000,
            level_max_ttl_secs: 86_400,
        }
    }
}
