//! Shared axum server configuration, request metrics, health checks, logging,
//! and graceful shutdown for workspace services.
//!
//! ```no_run
//! # async fn run() -> anyhow::Result<()> {
//! use axum::{routing::get, Router};
//!
//! let cfg = httpx::Config::from_env("PING_")?;
//! httpx::init_tracing(&cfg.log_level, &cfg.log_format);
//! let routes = Router::new().route("/ping", get(|| async { "pong" }));
//! httpx::Server::new(cfg).with_routes(routes).run().await
//! # }
//! ```

// Keep the strict clippy gate without requiring boilerplate documentation.
#![allow(
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::module_name_repetitions
)]

mod admin;
mod config;
mod health;
mod logging;
mod metrics;
mod problem;
mod request;
mod server;

pub use config::{load_yaml, Config};
pub use health::{Health, HealthSnapshot};
pub use logging::init_tracing;
pub use logx::{LogControl, LogLevel, LogLevelState};
pub use metrics::Metrics;
pub use problem::{Problem, PROBLEM_CONTENT_TYPE};
pub use request::{RequestBudget, RequestId};
pub use server::Server;
