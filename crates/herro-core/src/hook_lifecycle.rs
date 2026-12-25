//! Restart policy for the isolated hook process.
//!
//! The coordinator owns process generations, cancellation and actual scheduling.
//! This pure policy reproduces the legacy HotkeyClient's rolling 120-second
//! crash window and five exponentially delayed restart attempts without sleeping.
use std::collections::VecDeque;
use std::time::Duration;

pub const CRASH_WINDOW_MS: u64 = 120_000;
pub const MAX_RESTARTS: usize = 5;

#[derive(Debug, Default)]
pub struct RestartBudget {
    crashes: VecDeque<u64>,
}

impl RestartBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an observed helper exit and return its permitted restart delay.
    /// A crash exactly 120 seconds old has left the rolling window. `None`
    /// means the coordinator must stop restarting and surface a useful status.
    pub fn crashed(&mut self, now_ms: u64) -> Option<Duration> {
        self.crashes
            .retain(|at| now_ms.saturating_sub(*at) < CRASH_WINDOW_MS);
        self.crashes.push_back(now_ms);

        // Only the most recent six crashes can affect this five-restart policy.
        // Keeping their timestamps preserves rolling-window behavior while
        // bounding memory even if the caller repeatedly reports denied exits.
        while self.crashes.len() > MAX_RESTARTS + 1 {
            self.crashes.pop_front();
        }
        if self.crashes.len() > MAX_RESTARTS {
            None
        } else {
            Some(Duration::from_secs(1 << (self.crashes.len() - 1)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_restarts_use_legacy_backoff_and_sixth_stops() {
        let mut budget = RestartBudget::new();
        for seconds in [1, 2, 4, 8, 16] {
            assert_eq!(budget.crashed(1000), Some(Duration::from_secs(seconds)));
        }
        assert_eq!(budget.crashed(1000), None);
        assert_eq!(budget.crashed(1001), None);
    }

    #[test]
    fn a_quiet_window_resets_the_budget() {
        let mut budget = RestartBudget::new();
        for _ in 0..6 {
            budget.crashed(0);
        }
        assert_eq!(budget.crashed(CRASH_WINDOW_MS - 1), None);
        // The denied crash one millisecond before expiry still counts.
        assert_eq!(
            budget.crashed(CRASH_WINDOW_MS),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            budget.crashed(2 * CRASH_WINDOW_MS),
            Some(Duration::from_secs(1))
        );
    }

    #[test]
    fn exact_window_boundary_expires_old_crashes() {
        let mut budget = RestartBudget::new();
        for _ in 0..6 {
            budget.crashed(50);
        }
        assert_eq!(
            budget.crashed(50 + CRASH_WINDOW_MS),
            Some(Duration::from_secs(1))
        );
    }

    #[test]
    fn rolling_window_retains_other_recent_failures() {
        let mut budget = RestartBudget::new();
        for at in [0, 20_000, 40_000, 60_000, 80_000] {
            assert!(budget.crashed(at).is_some());
        }
        // Only the first event expires, so this is still the fifth recent crash.
        assert_eq!(budget.crashed(120_000), Some(Duration::from_secs(16)));
        assert_eq!(budget.crashed(120_001), None);
    }

    #[test]
    fn adversarial_repeated_reports_cannot_grow_memory() {
        let mut budget = RestartBudget::new();
        for at in 0..100_000 {
            budget.crashed(at);
        }
        assert_eq!(budget.crashes.len(), MAX_RESTARTS + 1);
        assert_eq!(budget.crashed(100_001), None);
        assert_eq!(
            budget.crashed(100_001 + CRASH_WINDOW_MS),
            Some(Duration::from_secs(1))
        );
    }

    #[test]
    fn integer_time_boundaries_do_not_overflow() {
        let mut budget = RestartBudget::new();
        assert_eq!(budget.crashed(0), Some(Duration::from_secs(1)));
        assert_eq!(budget.crashed(u64::MAX), Some(Duration::from_secs(1)));
        assert_eq!(budget.crashed(u64::MAX), Some(Duration::from_secs(2)));
    }
}
