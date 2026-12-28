include!("../../src/pull_requests/cadence.rs");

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
