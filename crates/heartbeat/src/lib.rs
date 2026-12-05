//! Background ticker with the shared health and metrics surface.

#![allow(clippy::must_use_candidate, clippy::missing_errors_doc)]

mod config;
mod worker;

pub use config::Config;
pub use worker::Worker;
