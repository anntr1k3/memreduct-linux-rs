use std::time::{Duration, Instant};

use crate::config::AppConfig;

const MIN_INTERVAL: Duration = Duration::from_secs(60);
const HYSTERESIS_PCT: f64 = 5.0;

/// Scheduling belongs to the tray, not to each window that displays metrics.
pub struct Autoclean {
    last_attempt: Instant,
    threshold_armed: bool,
    threshold: Option<f64>,
}

impl Autoclean {
    pub fn new(now: Instant) -> Self {
        Self {
            last_attempt: now,
            threshold_armed: true,
            threshold: None,
        }
    }

    pub fn record_attempt(&mut self, now: Instant) {
        self.last_attempt = now;
    }

    pub fn should_clean(&mut self, now: Instant, used_pct: f64, cfg: &AppConfig) -> bool {
        let threshold = cfg.threshold_enabled.then_some(cfg.threshold_pct);
        if self.threshold != threshold {
            self.threshold = threshold;
            self.threshold_armed = true;
        }
        if threshold.is_some_and(|pct| used_pct <= (pct - HYSTERESIS_PCT).max(0.0)) {
            self.threshold_armed = true;
        }

        let elapsed = now.saturating_duration_since(self.last_attempt);
        if elapsed < MIN_INTERVAL {
            return false;
        }
        let over_threshold = threshold.is_some_and(|pct| used_pct >= pct);
        let timer_due = cfg.timer_enabled && elapsed.as_secs() / 60 >= cfg.timer_minutes.max(1);
        if (over_threshold && self.threshold_armed) || timer_due {
            if over_threshold {
                self.threshold_armed = false;
            }
            self.record_attempt(now);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_pressure_does_not_retrigger_and_hysteresis_rearms() {
        let start = Instant::now();
        let cfg = AppConfig {
            threshold_enabled: true,
            ..AppConfig::default()
        };
        let mut schedule = Autoclean::new(start);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(schedule.should_clean(at(60), 82.0, &cfg));
        assert!(!schedule.should_clean(at(120), 79.0, &cfg));
        assert!(!schedule.should_clean(at(121), 82.0, &cfg));
        assert!(!schedule.should_clean(at(122), 75.0, &cfg));
        assert!(schedule.should_clean(at(123), 82.0, &cfg));
    }

    #[test]
    fn timer_and_threshold_share_one_cooldown_even_when_cleaning_fails() {
        let start = Instant::now();
        let cfg = AppConfig {
            threshold_enabled: true,
            timer_enabled: true,
            timer_minutes: 2,
            ..AppConfig::default()
        };
        let mut schedule = Autoclean::new(start);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(schedule.should_clean(at(120), 82.0, &cfg));
        assert!(!schedule.should_clean(at(121), 82.0, &cfg));
        assert!(schedule.should_clean(at(240), 82.0, &cfg));
    }
}
