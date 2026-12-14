//! How fast a remote backend's messages reach this computer's agents
//! (#1799, slice 3c). Each profile has a budget that every entry read from it
//! spends, delivered or not, so a remote that floods this computer, even
//! with entries for agents that don't exist, is slowed down. Each recipient
//! has its own, so one remote agent can't bury one of ours. The budgets
//! live in memory: the remote can't restart this backend.

use std::collections::HashMap;
use std::time::Duration;

use dure_app::AgentIdV1;
use tokio::time::Instant;

/// A rate: `burst` at once, then one more each `every`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rate {
    pub(crate) burst: u32,
    pub(crate) every: Duration,
}

/// The rates every link keeps to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rates {
    /// Per profile: a burst of 20, then one every 5 s.
    pub(crate) profile: Rate,
    /// Per profile, over a day: 500.
    pub(crate) profile_day: Rate,
    /// Per recipient: 6 a minute.
    pub(crate) recipient: Rate,
    /// Per recipient: 30 an hour.
    pub(crate) recipient_hour: Rate,
}

impl Rates {
    pub(crate) const STANDARD: Self = Self {
        profile: Rate {
            burst: 20,
            every: Duration::from_secs(5),
        },
        profile_day: Rate {
            burst: 500,
            every: Duration::from_millis(24 * 60 * 60 * 1000 / 500),
        },
        recipient: Rate {
            burst: 6,
            every: Duration::from_secs(10),
        },
        recipient_hour: Rate {
            burst: 30,
            every: Duration::from_secs(120),
        },
    };
}

/// A token bucket: full at first, one token back each `every`.
#[derive(Clone, Debug)]
struct Bucket {
    rate: Rate,
    tokens: u32,
    /// When the next token comes back, while the bucket isn't full.
    next: Instant,
}

impl Bucket {
    fn new(rate: Rate, now: Instant) -> Self {
        Self {
            rate,
            tokens: rate.burst,
            next: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        if self.tokens >= self.rate.burst {
            self.next = now;
            return;
        }
        while self.tokens < self.rate.burst && self.next <= now {
            self.tokens += 1;
            self.next += self.rate.every;
        }
    }

    /// When a token is there to take: now, or when the next comes back.
    fn ready_at(&mut self, now: Instant) -> Instant {
        self.refill(now);
        if self.tokens > 0 { now } else { self.next }
    }

    fn take(&mut self, now: Instant) {
        self.refill(now);
        if self.tokens == self.rate.burst {
            // The first token taken from a full bucket starts its clock.
            self.next = now + self.rate.every;
        }
        self.tokens = self.tokens.saturating_sub(1);
    }
}

/// Two buckets that must both have a token.
#[derive(Clone, Debug)]
struct Pair(Bucket, Bucket);

impl Pair {
    fn new(short: Rate, long: Rate, now: Instant) -> Self {
        Self(Bucket::new(short, now), Bucket::new(long, now))
    }

    fn ready_at(&mut self, now: Instant) -> Instant {
        self.0.ready_at(now).max(self.1.ready_at(now))
    }

    fn take(&mut self, now: Instant) {
        self.0.take(now);
        self.1.take(now);
    }
}

/// One profile's budgets: its own, and its recipients'.
#[derive(Debug)]
pub(crate) struct Budgets {
    rates: Rates,
    profile: Pair,
    recipients: HashMap<AgentIdV1, Pair>,
}

impl Budgets {
    pub(crate) fn new(rates: Rates, now: Instant) -> Self {
        Self {
            rates,
            profile: Pair::new(rates.profile, rates.profile_day, now),
            recipients: HashMap::new(),
        }
    }

    /// When the profile may spend on another entry.
    pub(crate) fn profile_ready_at(&mut self, now: Instant) -> Instant {
        self.profile.ready_at(now)
    }

    /// Spends one of the profile's: an entry read and decided.
    pub(crate) fn spend_profile(&mut self, now: Instant) {
        self.profile.take(now);
    }

    /// When `recipient` may be given another message.
    pub(crate) fn recipient_ready_at(&mut self, recipient: &AgentIdV1, now: Instant) -> Instant {
        self.recipient(recipient, now).ready_at(now)
    }

    /// Spends one of `recipient`'s: a message given to it.
    pub(crate) fn spend_recipient(&mut self, recipient: &AgentIdV1, now: Instant) {
        self.recipient(recipient, now).take(now);
    }

    fn recipient(&mut self, recipient: &AgentIdV1, now: Instant) -> &mut Pair {
        let rates = self.rates;
        // Recipients whose buckets are full again are forgotten, so the map
        // holds only those still paying back.
        self.recipients.retain(|_, pair| {
            pair.0.refill(now);
            pair.1.refill(now);
            pair.0.tokens < rates.recipient.burst || pair.1.tokens < rates.recipient_hour.burst
        });
        self.recipients
            .entry(recipient.clone())
            .or_insert_with(|| Pair::new(rates.recipient, rates.recipient_hour, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> AgentIdV1 {
        AgentIdV1::new(id).unwrap()
    }

    #[test]
    fn a_profile_takes_a_burst_then_one_each_period() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        for _ in 0..20 {
            assert_eq!(budgets.profile_ready_at(start), start);
            budgets.spend_profile(start);
        }
        assert_eq!(
            budgets.profile_ready_at(start),
            start + Duration::from_secs(5)
        );
        let later = start + Duration::from_secs(5);
        assert_eq!(budgets.profile_ready_at(later), later);
        budgets.spend_profile(later);
        assert_eq!(
            budgets.profile_ready_at(later),
            start + Duration::from_secs(10)
        );
    }

    #[test]
    fn a_profile_spends_no_more_than_its_day() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        let hour = start + Duration::from_secs(60 * 60);
        let mut spent = 0;
        // Spending whenever the budget allows, for an hour: the short bucket
        // alone would allow 20 + 720.
        let mut now = budgets.profile_ready_at(start);
        while now < hour {
            budgets.spend_profile(now);
            spent += 1;
            now = budgets.profile_ready_at(now);
        }
        // The day's 500, and the one every 172.8 s the day gives back.
        assert!((500..=521).contains(&spent), "spent {spent}");
    }

    #[test]
    fn a_recipient_takes_six_a_minute_and_thirty_an_hour() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        let one = agent("agent-one");
        for _ in 0..6 {
            assert_eq!(budgets.recipient_ready_at(&one, start), start);
            budgets.spend_recipient(&one, start);
        }
        assert_eq!(
            budgets.recipient_ready_at(&one, start),
            start + Duration::from_secs(10)
        );
        // Another recipient has its own.
        let two = agent("agent-two");
        assert_eq!(budgets.recipient_ready_at(&two, start), start);
        let hour = start + Duration::from_secs(60 * 60);
        let mut given = 6;
        let mut now = budgets.recipient_ready_at(&one, start);
        while now < hour {
            budgets.spend_recipient(&one, now);
            given += 1;
            now = budgets.recipient_ready_at(&one, now);
        }
        // The hour's 30, and the one every 120 s the hour gives back; the
        // minute's alone would allow 6 + 360.
        assert!((30..=60).contains(&given), "given {given}");
    }
}
