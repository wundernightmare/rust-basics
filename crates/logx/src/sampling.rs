#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prometheus::IntCounterVec;
use tracing::Level;

const SLOTS: usize = 4096;

struct Slot {
    reset_at: Duration,
    count: u64,
}

pub(crate) struct Sampler {
    initial: u64,
    thereafter: u64,
    tick: Duration,
    slots: Box<[Mutex<Slot>]>,
    pub(crate) dropped: IntCounterVec,
    now: Arc<dyn Fn() -> Duration + Send + Sync>,
}

impl Sampler {
    pub fn new(initial: u64, thereafter: u64, tick: Duration, dropped: IntCounterVec) -> Self {
        let started = std::time::Instant::now();
        Self {
            initial,
            thereafter: thereafter.max(1),
            tick: if tick.is_zero() {
                Duration::from_secs(1)
            } else {
                tick
            },
            slots: (0..SLOTS)
                .map(|_| {
                    Mutex::new(Slot {
                        reset_at: Duration::ZERO,
                        count: 0,
                    })
                })
                .collect(),
            dropped,
            now: Arc::new(move || started.elapsed()),
        }
    }

    pub fn allow(&self, level: Level, message: &str) -> bool {
        if self.initial == 0 || level <= Level::WARN {
            return true;
        }

        let now = (self.now)();
        let mut slot = self.slots[slot(level, message)]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if now >= slot.reset_at {
            slot.reset_at = now.saturating_add(self.tick);
            slot.count = 0;
        }
        slot.count = slot.count.saturating_add(1);
        let n = slot.count;
        drop(slot);

        if n <= self.initial || (n - self.initial).is_multiple_of(self.thereafter) {
            return true;
        }

        let label = if level == Level::INFO {
            "info"
        } else {
            "debug"
        };
        self.dropped.with_label_values(&[label]).inc();
        false
    }
}

fn slot(level: Level, message: &str) -> usize {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in message.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let level: u64 = if level == Level::TRACE {
        0
    } else if level == Level::DEBUG {
        1
    } else {
        2
    };
    let slots = u64::try_from(SLOTS).expect("slot count fits u64");
    usize::try_from((hash ^ level) % slots).expect("slot index fits usize")
}

#[cfg(test)]
mod tests {
    use prometheus::{Opts, Registry};

    use super::*;

    fn sampler(initial: u64, thereafter: u64) -> (Sampler, Arc<AtomicU64>, Registry) {
        let dropped = IntCounterVec::new(Opts::new("log_dropped_total", "drops"), &["level"])
            .expect("counter");
        let registry = Registry::new();
        registry
            .register(Box::new(dropped.clone()))
            .expect("register");
        let tick = Arc::new(AtomicU64::new(0));
        let clock = Arc::clone(&tick);
        let mut sampler = Sampler::new(initial, thereafter, Duration::from_secs(1), dropped);
        sampler.now = Arc::new(move || Duration::from_millis(clock.load(Ordering::Relaxed)));
        (sampler, tick, registry)
    }

    #[test]
    fn passes_first_n_then_every_m_and_resets_by_window() {
        let (sampler, tick, registry) = sampler(2, 3);
        let passes = (0..9)
            .map(|_| sampler.allow(Level::INFO, "same message"))
            .collect::<Vec<_>>();
        assert_eq!(
            passes,
            [true, true, false, false, true, false, false, true, false]
        );
        assert_eq!(sampler.dropped.with_label_values(&["info"]).get(), 5);
        assert_eq!(sampler.dropped.with_label_values(&["debug"]).get(), 0);
        assert_eq!(registry.gather()[0].get_metric().len(), 2);

        tick.store(1_001, Ordering::Relaxed);
        assert!(sampler.allow(Level::INFO, "same message"));
    }

    #[test]
    fn warnings_and_disabled_sampling_always_pass() {
        let (sampled, _, _) = sampler(1, 100);
        for _ in 0..10 {
            assert!(sampled.allow(Level::WARN, "same message"));
            assert!(sampled.allow(Level::ERROR, "same message"));
        }
        let (disabled, _, _) = sampler(0, 100);
        assert!((0..200).all(|_| disabled.allow(Level::DEBUG, "same message")));
        assert_eq!(disabled.dropped.with_label_values(&["debug"]).get(), 0);
    }

    #[test]
    fn levels_and_messages_have_separate_budgets() {
        let (sampler, _, _) = sampler(1, 100);
        assert!(sampler.allow(Level::DEBUG, "same message"));
        assert!(sampler.allow(Level::INFO, "same message"));
        assert!(sampler.allow(Level::DEBUG, "another message"));
        assert!(!sampler.allow(Level::DEBUG, "same message"));
    }
}
