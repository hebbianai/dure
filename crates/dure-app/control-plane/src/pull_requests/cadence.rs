use dure_source_control::forge::{ForgeRateLimit, ForgeRefusal, ForgeUnavailable};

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

/// An RFC 3339 time from the host, in milliseconds.
pub(super) fn host_time(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
        .filter(|ms| *ms >= 0)
}
