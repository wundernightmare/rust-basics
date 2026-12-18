use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prometheus::{IntCounterVec, Opts, Registry};
use serde::Serialize;
use tracing::Level;

use crate::sampling::Sampler;
use crate::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn parse(level: &str) -> Option<Self> {
        match level.trim().to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" | "warning" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Trace => 0,
            Self::Debug => 1,
            Self::Info => 2,
            Self::Warn => 3,
            Self::Error => 4,
        }
    }

    fn from_rank(rank: u8) -> Self {
        match rank {
            0 => Self::Trace,
            1 => Self::Debug,
            3 => Self::Warn,
            4 => Self::Error,
            _ => Self::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLevelState {
    pub level: &'static str,
    pub base: &'static str,
    pub expires_at_ms: Option<u64>,
    pub max_ttl_secs: u64,
}

pub(crate) struct LevelControl {
    base: LogLevel,
    current: AtomicU8,
    expires_at_ms: AtomicU64,
    max_ttl: Duration,
}

impl LevelControl {
    fn new(level: LogLevel, max_ttl: Duration) -> Self {
        Self {
            base: level,
            current: AtomicU8::new(level.rank()),
            expires_at_ms: AtomicU64::new(0),
            max_ttl,
        }
    }

    pub fn enabled(&self, level: Level) -> bool {
        self.current().rank() <= rank(level)
    }

    fn current(&self) -> LogLevel {
        let expires = self.expires_at_ms.load(Ordering::Acquire);
        if expires > 0 && expires <= unix_millis() {
            self.reset();
        }
        LogLevel::from_rank(self.current.load(Ordering::Acquire))
    }

    fn set(&self, level: LogLevel, ttl: Option<Duration>) {
        let expires = match ttl.unwrap_or(self.max_ttl).min(self.max_ttl) {
            ttl if ttl.is_zero() => 0,
            ttl => unix_millis().saturating_add(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)),
        };
        self.expires_at_ms.store(expires, Ordering::Release);
        self.current.store(level.rank(), Ordering::Release);
    }

    fn reset(&self) {
        self.expires_at_ms.store(0, Ordering::Release);
        self.current.store(self.base.rank(), Ordering::Release);
    }

    fn snapshot(&self) -> LogLevelState {
        let level = self.current();
        let expires_at_ms = match self.expires_at_ms.load(Ordering::Acquire) {
            0 => None,
            value => Some(value),
        };
        LogLevelState {
            level: level.as_str(),
            base: self.base.as_str(),
            expires_at_ms,
            max_ttl_secs: self.max_ttl.as_secs(),
        }
    }
}

#[derive(Clone)]
pub struct LogControl {
    level: Arc<LevelControl>,
    sampler: Arc<Sampler>,
}

static CURRENT: OnceLock<RwLock<Option<LogControl>>> = OnceLock::new();

impl LogControl {
    pub(crate) fn new(config: &Config) -> Self {
        let dropped = IntCounterVec::new(
            Opts::new("log_dropped_total", "Log records dropped by sampling."),
            &["level"],
        )
        .expect("valid log_dropped_total descriptor");
        for level in ["debug", "info"] {
            dropped.with_label_values(&[level]).reset();
        }
        Self {
            level: Arc::new(LevelControl::new(
                LogLevel::parse(&config.level).unwrap_or(LogLevel::Info),
                Duration::from_secs(config.level_max_ttl_secs),
            )),
            sampler: Arc::new(Sampler::new(
                config.sample_initial,
                config.sample_thereafter,
                Duration::from_millis(config.sample_tick_ms),
                dropped,
            )),
        }
    }

    pub(crate) fn level(&self) -> &LevelControl {
        &self.level
    }

    pub(crate) fn sampler(&self) -> &Sampler {
        &self.sampler
    }

    pub fn current() -> Option<Self> {
        CURRENT
            .get_or_init(|| RwLock::new(None))
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Publish this control for operations endpoints and metrics after its
    /// subscriber has been installed successfully.
    pub fn install(self) {
        *CURRENT
            .get_or_init(|| RwLock::new(None))
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(self);
    }

    /// Change the level until `ttl` expires, capped by `LOG_LEVEL_MAX_TTL`.
    /// `None` uses that cap; zero makes the change permanent.
    pub fn set_level(&self, level: LogLevel, ttl: Option<Duration>) {
        self.level.set(level, ttl);
    }

    pub fn reset_level(&self) {
        self.level.reset();
    }

    pub fn snapshot(&self) -> LogLevelState {
        self.level.snapshot()
    }

    /// Register the shared drop counter; every server in this process reports
    /// the same log sampling counters without duplicate registration.
    pub fn register_metrics(&self, registry: &Registry) -> Result<(), prometheus::Error> {
        registry.register(Box::new(self.sampler.dropped.clone()))
    }
}

fn rank(level: Level) -> u8 {
    if level == Level::TRACE {
        LogLevel::Trace.rank()
    } else if level == Level::DEBUG {
        LogLevel::Debug.rank()
    } else if level == Level::INFO {
        LogLevel::Info.rank()
    } else if level == Level::WARN {
        LogLevel::Warn.rank()
    } else {
        LogLevel::Error.rank()
    }
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_level_expires_and_can_be_reset() {
        let level = LevelControl::new(LogLevel::Info, Duration::from_millis(5));
        assert!(!level.enabled(Level::DEBUG));
        level.set(LogLevel::Debug, Some(Duration::from_millis(5)));
        assert!(level.enabled(Level::DEBUG));
        std::thread::sleep(Duration::from_millis(8));
        assert!(!level.enabled(Level::DEBUG));
        assert_eq!(level.snapshot().level, "info");
        assert_eq!(level.snapshot().expires_at_ms, None);

        level.set(LogLevel::Trace, Some(Duration::ZERO));
        assert!(level.enabled(Level::TRACE));
        level.reset();
        assert_eq!(level.current(), LogLevel::Info);
    }

    #[test]
    fn ttl_is_capped() {
        let level = LevelControl::new(LogLevel::Info, Duration::from_millis(50));
        level.set(LogLevel::Debug, Some(Duration::from_secs(60)));
        let expires = level.snapshot().expires_at_ms.expect("expiry");
        assert!(expires <= unix_millis() + 50);
    }
}
