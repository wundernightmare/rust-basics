//! Per-target HTTP policies over a shared reqwest pool: rate limiting,
//! circuit breaking, transient retries, timeouts, metrics, and bounded shutdown.

#![allow(
    clippy::must_use_candidate,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions
)]

mod backoff;
mod circuit_breaker;
mod client;
mod config;
mod error;
mod metrics;

pub use circuit_breaker::CbState;
pub use client::{OutboundRequest, ResilientHttpClient, ResourceGroup};
pub use config::{ClientConfig, OutboundTargetConfig};
pub use error::{OutboundError, ShutdownError};
pub use metrics::Metrics;
