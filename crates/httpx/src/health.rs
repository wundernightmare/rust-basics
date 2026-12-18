use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub type CheckFn = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
struct Check {
    probe: CheckFn,
    optional: bool,
}

#[derive(Clone, Default)]
pub struct HealthSnapshot {
    pub ok: bool,
    pub degraded: bool,
    pub checks: BTreeMap<String, String>,
}

/// Liveness and cached readiness. Registered synchronous checks run at startup
/// and in the background; the request path only reads the published snapshot.
#[derive(Clone, Default)]
pub struct Health {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    ready: AtomicBool,
    checks: RwLock<BTreeMap<String, Check>>,
    snapshot: RwLock<HealthSnapshot>,
}

impl Health {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a critical check and evaluate it once before returning.
    pub fn register<F>(&self, name: &str, check: F)
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.register_inner(name, check, false);
    }

    /// An optional dependency degrades the response without closing readiness.
    pub fn register_optional<F>(&self, name: &str, check: F)
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.register_inner(name, check, true);
    }

    fn register_inner<F>(&self, name: &str, check: F, optional: bool)
    where
        F: Fn() -> Result<(), String> + Send + Sync + 'static,
    {
        self.inner
            .checks
            .write()
            .expect("health lock not poisoned")
            .insert(
                name.to_owned(),
                Check {
                    probe: Arc::new(check),
                    optional,
                },
            );
        self.refresh();
    }

    pub fn set_ready(&self, ready: bool) {
        if ready {
            self.refresh();
        }
        self.inner.ready.store(ready, Ordering::Release);
    }

    pub fn is_ready(&self) -> bool {
        self.inner.ready.load(Ordering::Acquire)
    }

    /// Evaluate checks now. Use this at startup or from a background probe;
    /// readiness handlers use [`Health::snapshot`] instead.
    pub fn run_checks(&self) -> (bool, BTreeMap<String, String>) {
        let snapshot = self.refresh();
        (snapshot.ok, snapshot.checks)
    }

    /// Read the last published checks without running dependency probes.
    ///
    /// # Panics
    /// Panics if another thread panicked while holding the health lock.
    pub fn snapshot(&self) -> HealthSnapshot {
        self.inner
            .snapshot
            .read()
            .expect("health lock not poisoned")
            .clone()
    }

    pub(crate) fn start(
        self,
        interval: Duration,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        self.refresh();
                    }
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }

    fn refresh(&self) -> HealthSnapshot {
        let checks = self
            .inner
            .checks
            .read()
            .expect("health lock not poisoned")
            .clone();
        let mut snapshot = HealthSnapshot {
            ok: true,
            ..HealthSnapshot::default()
        };
        for (name, check) in checks {
            match (check.probe)() {
                Ok(()) => {
                    snapshot.checks.insert(name, "ok".to_owned());
                }
                Err(reason) => {
                    snapshot.ok &= check.optional;
                    snapshot.degraded = true;
                    snapshot.checks.insert(name, reason);
                }
            }
        }
        *self
            .inner
            .snapshot
            .write()
            .expect("health lock not poisoned") = snapshot.clone();
        snapshot
    }
}
