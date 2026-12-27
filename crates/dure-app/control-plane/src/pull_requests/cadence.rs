//! How often the observer asks, and how it backs off.
//!
//! | State | Next ask |
//! |---|---|
//! | Active (Run started, PR opened/reopened or still-running checks observed in 24 h) | 60 s |
//! | Otherwise | 10 min |
//! | Failed or timed out | doubles from 1 min up to 30 min |
//! | No GitHub remote | 6 h |
//! | `gh` missing or signed out | one probe every 5 min, for every repository |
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

/// What the observer knows of the host as a whole. One `gh` and one sign-in
/// serve every repository, so a missing `gh`, a sign-out and a spent rate
/// limit hold them all, and one probe at a time finds out when it is over.
#[derive(Debug, Default)]
pub(super) struct HostBudget {
    /// Nobody asks before this time, for this reason.
    hold: Option<(i64, ForgeRefusal)>,
    /// Everyone asks at the idle cadence before this.
    slow_until_ms: i64,
    reset_at_ms: Option<i64>,
}

impl HostBudget {
    /// Why nobody asks now, if nobody does.
    pub(super) fn held(&self, now_ms: i64) -> Option<ForgeRefusal> {
        self.hold
            .filter(|(until_ms, _)| now_ms < *until_ms)
            .map(|(_, refusal)| refusal)
    }

    /// When the current hold ends, or the start of time when there is none.
    pub(super) fn hold_until_ms(&self) -> i64 {
        self.hold.map_or(i64::MIN, |(until_ms, _)| until_ms)
    }

    /// An answer came, and maybe said how much is left.
    pub(super) fn answered(&mut self, rate_limit: Option<&ForgeRateLimit>, now_ms: i64) {
        self.hold = None;
        let Some(rate_limit) = rate_limit else {
            return;
        };
        if rate_limit.limit == 0 {
            self.refused(ForgeUnavailable::NotAuthenticated.into(), now_ms);
            return;
        }
        self.reset_at_ms = host_time(&rate_limit.reset_at).filter(|reset| *reset > now_ms);
        if rate_limit.remaining == 0 {
            self.hold = Some((
                self.reset_at_ms.unwrap_or(now_ms + RATE_LIMIT_FALLBACK_MS),
                ForgeRefusal::RateLimited,
            ));
        } else if rate_limit.remaining.saturating_mul(100)
            < rate_limit.limit.saturating_mul(LOW_BUDGET_PERCENT)
        {
            self.slow_until_ms = self.reset_at_ms.unwrap_or(now_ms + IDLE_INTERVAL_MS);
        }
    }

    /// The host refused. Says whether the refusal holds every repository.
    pub(super) fn refused(&mut self, refusal: ForgeRefusal, now_ms: i64) -> bool {
        let until_ms = match refusal {
            ForgeRefusal::RateLimited => self
                .reset_at_ms
                .filter(|reset| *reset > now_ms)
                .unwrap_or(now_ms + RATE_LIMIT_FALLBACK_MS),
            ForgeRefusal::Unavailable(
                ForgeUnavailable::ReaderMissing | ForgeUnavailable::NotAuthenticated,
            ) => now_ms + SIGNED_OUT_INTERVAL_MS,
            ForgeRefusal::Unavailable(
                ForgeUnavailable::NotHosted | ForgeUnavailable::TimedOut | ForgeUnavailable::Failed,
            ) => return false,
        };
        self.hold = Some((until_ms, refusal));
        true
    }
}

/// When to ask a repository again after it answered.
pub(super) fn after_answer(active: bool, budget: &HostBudget, now_ms: i64) -> i64 {
    let interval = if active && now_ms >= budget.slow_until_ms {
        ACTIVE_INTERVAL_MS
    } else {
        IDLE_INTERVAL_MS
    };
    (now_ms + interval).max(budget.hold_until_ms())
}

/// When to ask a repository again after its `failures`th refusal of its own
/// in a row. A refusal that holds every repository waits for the hold.
pub(super) fn after_refusal(
    refusal: ForgeRefusal,
    failures: u32,
    budget: &HostBudget,
    now_ms: i64,
) -> i64 {
    let delay = match refusal {
        ForgeRefusal::Unavailable(ForgeUnavailable::NotHosted) => NOT_HOSTED_INTERVAL_MS,
        ForgeRefusal::Unavailable(ForgeUnavailable::TimedOut | ForgeUnavailable::Failed) => {
            FAILURE_BASE_MS
                .saturating_mul(1_i64 << failures.saturating_sub(1).min(16))
                .min(MAX_BACKOFF_MS)
        }
        ForgeRefusal::RateLimited
        | ForgeRefusal::Unavailable(
            ForgeUnavailable::ReaderMissing | ForgeUnavailable::NotAuthenticated,
        ) => 0,
    };
    (now_ms + delay).max(budget.hold_until_ms())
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
    fn an_unhosted_repository_waits_six_hours_on_its_own() {
        let mut budget = HostBudget::default();
        assert!(!budget.refused(ForgeUnavailable::NotHosted.into(), NOW));
        assert_eq!(budget.held(NOW), None);
        assert_eq!(
            after_refusal(ForgeUnavailable::NotHosted.into(), 1, &budget, NOW),
            NOW + 6 * 60 * 60_000
        );
    }

    /// One `gh` and one sign-in serve every repository, so a missing or
    /// signed-out `gh` holds them all for five minutes, and an answer ends
    /// the hold.
    #[test]
    fn a_missing_or_signed_out_gh_holds_every_repository() {
        for reason in [
            ForgeUnavailable::ReaderMissing,
            ForgeUnavailable::NotAuthenticated,
        ] {
            let mut budget = HostBudget::default();
            assert!(budget.refused(reason.into(), NOW));
            assert_eq!(budget.held(NOW + 5 * 60_000 - 1), Some(reason.into()));
            assert_eq!(budget.held(NOW + 5 * 60_000), None);
            assert_eq!(
                after_refusal(reason.into(), 9, &budget, NOW),
                NOW + 5 * 60_000
            );

            budget.answered(None, NOW + 5 * 60_000);
            assert_eq!(budget.held(NOW + 5 * 60_000), None);
            assert_eq!(budget.hold_until_ms(), i64::MIN);
        }
    }

    #[test]
    fn a_rate_limit_holds_every_repository_until_the_reset() {
        let mut budget = HostBudget::default();
        budget.answered(Some(&limit(900, "2026-12-06T00:40:00Z")), NOW);
        assert!(budget.refused(ForgeRefusal::RateLimited, NOW + 1_000));

        let reset = NOW + 40 * 60_000;
        assert_eq!(budget.held(reset - 1), Some(ForgeRefusal::RateLimited));
        assert_eq!(budget.held(reset), None);
        assert_eq!(after_answer(true, &budget, NOW + 1_000), reset);
        assert_eq!(
            after_refusal(ForgeRefusal::RateLimited, 1, &budget, NOW + 1_000),
            reset
        );

        // Without a known reset, it waits a quarter of an hour.
        let mut unknown = HostBudget::default();
        unknown.refused(ForgeRefusal::RateLimited, NOW);
        assert!(unknown.held(NOW + 15 * 60_000 - 1).is_some());
        assert!(unknown.held(NOW + 15 * 60_000).is_none());
    }

    #[test]
    fn a_zero_limit_is_signed_out_without_adopting_its_reset() {
        let mut budget = HostBudget::default();
        budget.answered(
            Some(&ForgeRateLimit {
                limit: 0,
                remaining: 0,
                reset_at: "2026-12-06T01:00:00Z".into(),
            }),
            NOW,
        );
        assert_eq!(
            budget.held(NOW),
            Some(ForgeUnavailable::NotAuthenticated.into())
        );
        assert_eq!(after_answer(true, &budget, NOW), NOW + 5 * MINUTE_MS);
        assert_eq!(budget.held(NOW + 5 * MINUTE_MS), None);
        assert_eq!(budget.reset_at_ms, None);
    }

    #[test]
    fn a_spent_or_nearly_spent_budget_slows_or_holds_everyone() {
        let mut spent = HostBudget::default();
        spent.answered(Some(&limit(0, "2026-12-06T00:20:00Z")), NOW);
        assert_eq!(
            spent.held(NOW + 20 * 60_000 - 1),
            Some(ForgeRefusal::RateLimited)
        );

        let mut low = HostBudget::default();
        low.answered(Some(&limit(499, "2026-12-06T00:30:00Z")), NOW);
        assert_eq!(low.held(NOW), None);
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
