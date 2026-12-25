use std::time::{Duration, Instant};

use crate::config::AppConfig;

const MIN_INTERVAL: Duration = Duration::from_secs(60);
const HYSTERESIS_PCT: f64 = 5.0;

/// Scheduling belongs to the tray, not to each window that displays metrics.
pub struct Autoclean {
    last_attempt: Instant,
    timer: Option<(u64, Instant)>,
    threshold_armed: bool,
    threshold: Option<f64>,
}

impl Autoclean {
    pub fn new(now: Instant) -> Self {
        Self {
            last_attempt: now,
            timer: None,
            threshold_armed: true,
            threshold: None,
        }
    }

    pub fn record_attempt(&mut self, now: Instant) {
        self.last_attempt = now;
    }

    pub fn should_clean(&mut self, now: Instant, used_pct: f64, cfg: &AppConfig) -> bool {
        let minutes = cfg.timer_enabled.then_some(cfg.timer_minutes.max(1));
        if self.timer.map(|(interval, _)| interval) != minutes {
            self.timer = minutes.map(|interval| (interval, now));
        }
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
        let timer_due = self.timer.is_some_and(|(interval, enabled_at)| {
            now.saturating_duration_since(enabled_at.max(self.last_attempt))
                .as_secs()
                / 60
                >= interval
        });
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
    fn timer_starts_when_enabled_or_changed() {
        let start = Instant::now();
        let mut cfg = AppConfig::default();
        let mut schedule = Autoclean::new(start);
        let at = |minutes| start + Duration::from_secs(minutes * 60u64);
        assert!(!schedule.should_clean(start, 50.0, &cfg));
        cfg.timer_enabled = true;
        assert!(!schedule.should_clean(at(120), 50.0, &cfg));
        cfg.timer_minutes = 5;
        assert!(!schedule.should_clean(at(130), 50.0, &cfg));
        assert!(!schedule.should_clean(at(134), 50.0, &cfg));
        assert!(schedule.should_clean(at(135), 50.0, &cfg));
    }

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
