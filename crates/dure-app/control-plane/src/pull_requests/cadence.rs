//! How often the observer asks, and how it backs off.
//!
//! | State | Next ask |
//! |---|---|
//! | Active repository (a Run started or a pull request opened in 24 h) | 60 s |
//! | Otherwise | 10 min |
//! | Failed or timed out | doubles from 1 min up to 30 min |
//! | `gh` missing or signed out | 5 min |
//! | No GitHub remote | 6 h |
//! | Rate limited | the host's reset time (15 min if unknown), for every repository |
//! | Under 10% of the hourly budget left | 10 min until the reset |

use dure_source_control::forge::{ForgeRateLimit, ForgeRefusal, ForgeUnavailable};

use super::host_time;

const MINUTE_MS: i64 = 60 * 1000;
pub(super) const ACTIVE_INTERVAL_MS: i64 = MINUTE_MS;
pub(super) const IDLE_INTERVAL_MS: i64 = 10 * MINUTE_MS;
const FAILURE_BASE_MS: i64 = MINUTE_MS;
const MAX_BACKOFF_MS: i64 = 30 * MINUTE_MS;
const SIGNED_OUT_INTERVAL_MS: i64 = 5 * MINUTE_MS;
const NOT_HOSTED_INTERVAL_MS: i64 = 6 * 60 * MINUTE_MS;
const RATE_LIMIT_FALLBACK_MS: i64 = 15 * MINUTE_MS;
const LOW_BUDGET_PERCENT: u64 = 10;

/// What the observer knows of the person's hourly budget, shared by every
/// repository because one `gh` sign-in pays for all of them.
#[derive(Debug, Default)]
pub(super) struct HostBudget {
    /// Nobody asks before this.
    hold_until_ms: i64,
    /// Everyone asks at the idle cadence before this.
    slow_until_ms: i64,
    reset_at_ms: Option<i64>,
}

impl HostBudget {
    pub(super) fn holds(&self, now_ms: i64) -> bool {
        now_ms < self.hold_until_ms
    }

    /// An answer said how much is left.
    pub(super) fn answered(&mut self, rate_limit: Option<&ForgeRateLimit>, now_ms: i64) {
        let Some(rate_limit) = rate_limit else {
            return;
        };
        self.reset_at_ms = host_time(&rate_limit.reset_at).filter(|reset| *reset > now_ms);
        if rate_limit.remaining == 0 {
            self.hold_until_ms = self.reset_at_ms.unwrap_or(now_ms + RATE_LIMIT_FALLBACK_MS);
        } else if rate_limit.remaining.saturating_mul(100)
            < rate_limit.limit.saturating_mul(LOW_BUDGET_PERCENT)
        {
            self.slow_until_ms = self.reset_at_ms.unwrap_or(now_ms + IDLE_INTERVAL_MS);
        }
    }

    /// The host refused for its rate limit.
    pub(super) fn rate_limited(&mut self, now_ms: i64) {
        self.hold_until_ms = self
            .reset_at_ms
            .filter(|reset| *reset > now_ms)
            .unwrap_or(now_ms + RATE_LIMIT_FALLBACK_MS);
    }
}

/// When to ask a repository again after it answered.
pub(super) fn after_answer(active: bool, budget: &HostBudget, now_ms: i64) -> i64 {
    let interval = if active && now_ms >= budget.slow_until_ms {
        ACTIVE_INTERVAL_MS
    } else {
        IDLE_INTERVAL_MS
    };
    (now_ms + interval).max(budget.hold_until_ms)
}

/// When to ask a repository again after its `failures`th refusal in a row.
pub(super) fn after_refusal(
    refusal: ForgeRefusal,
    failures: u32,
    budget: &HostBudget,
    now_ms: i64,
) -> i64 {
    let delay = match refusal {
        ForgeRefusal::RateLimited => 0,
        ForgeRefusal::Unavailable(
            ForgeUnavailable::ReaderMissing | ForgeUnavailable::NotAuthenticated,
        ) => SIGNED_OUT_INTERVAL_MS,
        ForgeRefusal::Unavailable(ForgeUnavailable::NotHosted) => NOT_HOSTED_INTERVAL_MS,
        ForgeRefusal::Unavailable(ForgeUnavailable::TimedOut | ForgeUnavailable::Failed) => {
            FAILURE_BASE_MS
                .saturating_mul(1_i64 << failures.saturating_sub(1).min(16))
                .min(MAX_BACKOFF_MS)
        }
    };
    (now_ms + delay).max(budget.hold_until_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_515_200_000; // 2026-12-06T00:00:00Z

    fn limit(remaining: u64, reset_at: &str) -> ForgeRateLimit {
        ForgeRateLimit {
            limit: 5000,
            remaining,
            reset_at: reset_at.into(),
        }
    }

    #[test]
    fn an_active_repository_is_asked_every_minute_and_an_idle_one_every_ten() {
        let budget = HostBudget::default();
        assert_eq!(after_answer(true, &budget, NOW), NOW + 60_000);
        assert_eq!(after_answer(false, &budget, NOW), NOW + 600_000);
    }

    #[test]
    fn failures_back_off_from_a_minute_to_half_an_hour() {
        let budget = HostBudget::default();
        let failed = ForgeRefusal::Unavailable(ForgeUnavailable::Failed);
        let delays: Vec<i64> = (1..=7)
            .map(|failures| after_refusal(failed, failures, &budget, NOW) - NOW)
            .collect();
        assert_eq!(
            delays,
            [
                60_000, 120_000, 240_000, 480_000, 960_000, 1_800_000, 1_800_000
            ]
        );
        let timed_out = ForgeRefusal::Unavailable(ForgeUnavailable::TimedOut);
        assert_eq!(after_refusal(timed_out, 1, &budget, NOW), NOW + 60_000);
    }

    #[test]
    fn signed_out_and_unhosted_repositories_wait_their_own_time() {
        let budget = HostBudget::default();
        for reason in [
            ForgeUnavailable::ReaderMissing,
            ForgeUnavailable::NotAuthenticated,
        ] {
            assert_eq!(
                after_refusal(reason.into(), 9, &budget, NOW),
                NOW + 5 * 60_000
            );
        }
        assert_eq!(
            after_refusal(ForgeUnavailable::NotHosted.into(), 1, &budget, NOW),
            NOW + 6 * 60 * 60_000
        );
    }

    #[test]
    fn a_rate_limit_holds_every_repository_until_the_reset() {
        let mut budget = HostBudget::default();
        budget.answered(Some(&limit(900, "2026-12-06T00:40:00Z")), NOW);
        budget.rate_limited(NOW + 1_000);

        let reset = NOW + 40 * 60_000;
        assert!(budget.holds(reset - 1));
        assert!(!budget.holds(reset));
        assert_eq!(after_answer(true, &budget, NOW + 1_000), reset);
        assert_eq!(
            after_refusal(ForgeRefusal::RateLimited, 1, &budget, NOW + 1_000),
            reset
        );

        // Without a known reset, it waits a quarter of an hour.
        let mut unknown = HostBudget::default();
        unknown.rate_limited(NOW);
        assert!(unknown.holds(NOW + 15 * 60_000 - 1));
        assert!(!unknown.holds(NOW + 15 * 60_000));
    }

    #[test]
    fn a_spent_or_nearly_spent_budget_slows_or_holds_everyone() {
        let mut spent = HostBudget::default();
        spent.answered(Some(&limit(0, "2026-12-06T00:20:00Z")), NOW);
        assert!(spent.holds(NOW + 20 * 60_000 - 1));

        let mut low = HostBudget::default();
        low.answered(Some(&limit(499, "2026-12-06T00:30:00Z")), NOW);
        assert!(!low.holds(NOW));
        assert_eq!(after_answer(true, &low, NOW), NOW + 600_000);
        assert_eq!(
            after_answer(true, &low, NOW + 30 * 60_000),
            NOW + 31 * 60_000
        );

        let mut plenty = HostBudget::default();
        plenty.answered(Some(&limit(500, "2026-12-06T00:30:00Z")), NOW);
        assert_eq!(after_answer(true, &plenty, NOW), NOW + 60_000);
    }
}
