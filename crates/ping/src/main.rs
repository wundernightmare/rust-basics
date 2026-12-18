//! Serve the ping routes with shared HTTP scaffolding.

use std::sync::Arc;

use ping::Options;
use secrets::SecretString;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut cfg = httpx::Config::from_env("PING_")?;
    "ping".clone_into(&mut cfg.service_name);
    logx::init(&cfg.log_config());

    let opts = Options {
        rate_limit_rps: std::env::var("PING_RATE_LIMIT_RPS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        api_key: std::env::var("PING_API_KEY")
            .ok()
            .filter(|s| !s.is_empty())
            .map(|k| Arc::new(SecretString::from(k))),
    };

    tracing::info!(
        addr = %cfg.addr,
        rate_limit_rps = opts.rate_limit_rps,
        secure = opts.api_key.is_some(),
        "ping starting"
    );

    httpx::Server::new(cfg)
        .with_routes(ping::routes(opts))
        .run()
        .await
}
