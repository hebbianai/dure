//! How fast a remote backend's messages reach this computer's agents
//! (#1799, slice 3c). Each profile has a budget that every entry read from it
//! spends as it is read, whatever becomes of it, and that may run into debt:
//! a page of 16 entries read with one token left waits until all 16 are paid
//! for. A remote that floods this computer, even with entries it can't read
//! or for agents that don't exist, is read no faster than the budget allows.
//! Each recipient has its own, so one remote agent can't bury one of ours,
//! and its own for each kind of entry: the results of its child Runs there
//! (slice 4) don't spend what its messages may, nor the other way round.
//! The budgets live in memory: the remote can't restart this backend.

use std::collections::HashMap;
use std::time::Duration;

use dure_app::{AgentIdV1, ClientLinkDestinationV1};
use tokio::time::Instant;

use super::message::Kind;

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
    /// Per recipient, over an hour: 120.
    pub(crate) recipient_hour: Rate,
    /// Per parent, of its child Runs' results: a burst of 20, then one
    /// every 5 s.
    pub(crate) child_result: Rate,
    /// Per parent, of its child Runs' results, over a day: 500.
    pub(crate) child_result_day: Rate,
    /// Per relay from one profile to another: a burst of 20, then one every
    /// 5 s.
    pub(crate) relay: Rate,
    /// Per relay from one profile to another, over a day: 500.
    pub(crate) relay_day: Rate,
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
            burst: 120,
            every: Duration::from_secs(30),
        },
        child_result: Rate {
            burst: 20,
            every: Duration::from_secs(5),
        },
        child_result_day: Rate {
            burst: 500,
            every: Duration::from_millis(24 * 60 * 60 * 1000 / 500),
        },
        relay: Rate {
            burst: 20,
            every: Duration::from_secs(5),
        },
        relay_day: Rate {
            burst: 500,
            every: Duration::from_millis(24 * 60 * 60 * 1000 / 500),
        },
    };
}

/// A token bucket: full at first, one token back each `every`. Taking from
/// an empty bucket runs it into debt, paid back at the same rate.
#[derive(Clone, Debug)]
struct Bucket {
    rate: Rate,
    tokens: i64,
    /// When the next token comes back, while the bucket isn't full.
    next: Instant,
}

impl Bucket {
    fn new(rate: Rate, now: Instant) -> Self {
        Self {
            rate,
            tokens: i64::from(rate.burst),
            next: now,
        }
    }

    fn full(&self) -> bool {
        self.tokens >= i64::from(self.rate.burst)
    }

    fn refill(&mut self, now: Instant) {
        if self.full() {
            self.next = now;
            return;
        }
        if self.next > now {
            return;
        }
        let every = self.rate.every.as_nanos().max(1);
        let due = now.duration_since(self.next).as_nanos() / every + 1;
        let missing = i64::from(self.rate.burst) - self.tokens;
        let back = i64::try_from(due).unwrap_or(i64::MAX).min(missing);
        self.tokens += back;
        self.next += self.rate.every * u32::try_from(back).unwrap_or(u32::MAX);
    }

    /// When a token is there to take: now, or when the debt is paid and
    /// the next comes back.
    fn ready_at(&mut self, now: Instant) -> Instant {
        self.refill(now);
        if self.tokens > 0 {
            return now;
        }
        let owed = u32::try_from(-self.tokens).unwrap_or(u32::MAX);
        self.next + self.rate.every * owed
    }

    fn take(&mut self, now: Instant) {
        self.refill(now);
        if self.full() {
            // The first token taken from a full bucket starts its clock.
            self.next = now + self.rate.every;
        }
        self.tokens -= 1;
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

/// One profile's budgets: its own, and its recipients' for each kind of
/// entry.
#[derive(Debug)]
pub(crate) struct Budgets {
    rates: Rates,
    profile: Pair,
    recipients: HashMap<(Kind, AgentIdV1), Pair>,
    /// Its relays, by the profile each goes to.
    relays: HashMap<String, Pair>,
}

impl Budgets {
    pub(crate) fn new(rates: Rates, now: Instant) -> Self {
        Self {
            rates,
            profile: Pair::new(rates.profile, rates.profile_day, now),
            recipients: HashMap::new(),
            relays: HashMap::new(),
        }
    }

    /// When this profile may relay another entry to `to`.
    pub(crate) fn relay_ready_at(&mut self, to: &str, now: Instant) -> Instant {
        self.relay(to, now).ready_at(now)
    }

    /// Spends one of the relay's to `to`: an entry relayed there.
    pub(crate) fn spend_relay(&mut self, to: &str, now: Instant) {
        self.relay(to, now).take(now);
    }

    fn relay(&mut self, to: &str, now: Instant) -> &mut Pair {
        let rates = self.rates;
        forget_paid_back(&mut self.relays, now);
        self.relays
            .entry(to.to_owned())
            .or_insert_with(|| Pair::new(rates.relay, rates.relay_day, now))
    }

    /// When the profile may spend on another entry.
    pub(crate) fn profile_ready_at(&mut self, now: Instant) -> Instant {
        self.profile.ready_at(now)
    }

    /// Spends one of the profile's: an entry read, whatever becomes of it.
    pub(crate) fn spend_profile(&mut self, now: Instant) {
        self.profile.take(now);
    }

    /// When `recipient` may be given another entry of `kind`.
    pub(crate) fn recipient_ready_at(
        &mut self,
        kind: Kind,
        recipient: &AgentIdV1,
        now: Instant,
    ) -> Instant {
        self.recipient(kind, recipient, now).ready_at(now)
    }

    /// Spends one of `recipient`'s for `kind`: an entry given to it.
    pub(crate) fn spend_recipient(&mut self, kind: Kind, recipient: &AgentIdV1, now: Instant) {
        self.recipient(kind, recipient, now).take(now);
    }

    fn recipient(&mut self, kind: Kind, recipient: &AgentIdV1, now: Instant) -> &mut Pair {
        let rates = self.rates;
        forget_paid_back(&mut self.recipients, now);
        self.recipients
            .entry((kind, recipient.clone()))
            .or_insert_with(|| match kind {
                Kind::Message | Kind::Relay => {
                    Pair::new(rates.recipient, rates.recipient_hour, now)
                }
                Kind::ChildResult => Pair::new(rates.child_result, rates.child_result_day, now),
            })
    }
}

/// Forgets the buckets that are full again, so a map holds only those still
/// paying back.
fn forget_paid_back<K>(pairs: &mut HashMap<K, Pair>, now: Instant) {
    pairs.retain(|_, pair| {
        pair.0.refill(now);
        pair.1.refill(now);
        !pair.0.full() || !pair.1.full()
    });
}

/// The budgets of the agents on other backends that relays go to, shared by
/// every profile that relays to them: 6 a minute and 120 an hour each,
/// whoever relays. A backend is known by its place, which every profile of
/// it names alike ([`ClientLinkDestinationV1::place`]).
#[derive(Debug)]
pub(crate) struct RelayRecipients {
    rates: Rates,
    agents: HashMap<(Place, AgentIdV1), Pair>,
}

/// A backend's place: host, port, user and endpoint.
type Place = (String, u16, String, String);

impl RelayRecipients {
    pub(crate) fn new(rates: Rates) -> Self {
        Self {
            rates,
            agents: HashMap::new(),
        }
    }

    /// When the agent `agent` on the backend at `to` may be given another
    /// relay.
    pub(crate) fn ready_at(
        &mut self,
        to: &ClientLinkDestinationV1,
        agent: &AgentIdV1,
        now: Instant,
    ) -> Instant {
        self.agent(to, agent, now).ready_at(now)
    }

    /// Spends one of that agent's: a relay given to it.
    pub(crate) fn spend(&mut self, to: &ClientLinkDestinationV1, agent: &AgentIdV1, now: Instant) {
        self.agent(to, agent, now).take(now);
    }

    fn agent(
        &mut self,
        to: &ClientLinkDestinationV1,
        agent: &AgentIdV1,
        now: Instant,
    ) -> &mut Pair {
        let rates = self.rates;
        forget_paid_back(&mut self.agents, now);
        let (host, port, user, endpoint) = to.lasting_place();
        self.agents
            .entry((
                (host.to_owned(), port, user.to_owned(), endpoint.to_owned()),
                agent.clone(),
            ))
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

    /// One agent's hour allows more in a day than its backend's day does: the
    /// backend's day bounds what a single agent gets too.
    #[test]
    fn a_profiles_day_bounds_a_single_recipient() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        let one = agent("agent-one");
        let day = start + Duration::from_secs(24 * 60 * 60);
        let mut given = 0;
        let mut now = start;
        while now < day {
            budgets.spend_profile(now);
            budgets.spend_recipient(Kind::Message, &one, now);
            given += 1;
            now = budgets
                .profile_ready_at(now)
                .max(budgets.recipient_ready_at(Kind::Message, &one, now));
        }
        // The day's 500 and the 500 a day gives back; the agent's own hour
        // alone would allow 120 + 2,880.
        assert!((500..=1_000).contains(&given), "given {given}");
    }

    #[test]
    fn a_recipient_takes_six_a_minute_and_120_an_hour() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        let one = agent("agent-one");
        for _ in 0..6 {
            assert_eq!(
                budgets.recipient_ready_at(Kind::Message, &one, start),
                start
            );
            budgets.spend_recipient(Kind::Message, &one, start);
        }
        assert_eq!(
            budgets.recipient_ready_at(Kind::Message, &one, start),
            start + Duration::from_secs(10)
        );
        // Another recipient has its own.
        let two = agent("agent-two");
        assert_eq!(
            budgets.recipient_ready_at(Kind::Message, &two, start),
            start
        );
        let hour = start + Duration::from_secs(60 * 60);
        let mut given = 6;
        let mut now = budgets.recipient_ready_at(Kind::Message, &one, start);
        while now < hour {
            budgets.spend_recipient(Kind::Message, &one, now);
            given += 1;
            now = budgets.recipient_ready_at(Kind::Message, &one, now);
        }
        // The hour's 120, and the one every 30 s the hour gives back; the
        // minute's alone would allow 6 + 360.
        assert!((120..=240).contains(&given), "given {given}");
    }

    #[test]
    fn a_parents_child_results_have_their_own_budget() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        let parent = agent("agent-parent");
        // Its messages spent: its children's results still go, 20 at once.
        for _ in 0..6 {
            budgets.spend_recipient(Kind::Message, &parent, start);
        }
        assert!(budgets.recipient_ready_at(Kind::Message, &parent, start) > start);
        for _ in 0..20 {
            assert_eq!(
                budgets.recipient_ready_at(Kind::ChildResult, &parent, start),
                start
            );
            budgets.spend_recipient(Kind::ChildResult, &parent, start);
        }
        assert_eq!(
            budgets.recipient_ready_at(Kind::ChildResult, &parent, start),
            start + Duration::from_secs(5)
        );
        // And its results spent leave its messages as they were.
        assert_eq!(
            budgets.recipient_ready_at(Kind::Message, &parent, start),
            start + Duration::from_secs(10)
        );
    }

    #[test]
    fn a_page_read_past_the_budget_is_paid_for_before_the_next() {
        let start = Instant::now();
        let mut budgets = Budgets::new(Rates::STANDARD, start);
        // 20 at once, then a page of 16 with nothing left.
        for _ in 0..36 {
            budgets.spend_profile(start);
        }
        assert_eq!(
            budgets.profile_ready_at(start),
            start + Duration::from_secs(5 * 17)
        );
        let paid = start + Duration::from_secs(5 * 17);
        assert_eq!(budgets.profile_ready_at(paid), paid);
    }

    /// An agent on B is known by B's place, not by the backend its profile
    /// expects, which every backend names alike: one name at two places is
    /// two budgets, and one place is one budget whatever its profile
    /// expects.
    #[test]
    fn an_agent_on_b_is_known_by_bs_place() {
        let start = Instant::now();
        let mut recipients = RelayRecipients::new(Rates::STANDARD);
        let at = |host: &str, backend_id: &str| ClientLinkDestinationV1 {
            host: host.into(),
            port: 22,
            user: "dev".into(),
            endpoint: "unix /home/dev/.dure/backend.sock".into(),
            backend_id: backend_id.into(),
        };
        let one = agent("agent-b-1");
        for _ in 0..6 {
            assert_eq!(
                recipients.ready_at(&at("gpu.example.test", "dure-local"), &one, start),
                start
            );
            recipients.spend(&at("gpu.example.test", "dure-local"), &one, start);
        }
        assert!(recipients.ready_at(&at("gpu.example.test", "dure-local"), &one, start) > start);
        assert!(recipients.ready_at(&at("gpu.example.test", "elsewhere"), &one, start) > start);
        assert_eq!(
            recipients.ready_at(&at("ci.example.test", "dure-local"), &one, start),
            start
        );
    }

    /// A relay given before B was updated and one given after it name two
    /// sockets of one Dure home: the agent there has one budget for both.
    #[test]
    fn an_agent_on_b_has_one_budget_across_an_update_of_b() {
        let start = Instant::now();
        let mut recipients = RelayRecipients::new(Rates::STANDARD);
        let serving = |generation: &str| ClientLinkDestinationV1 {
            host: "gpu.example.test".into(),
            port: 22,
            user: "dev".into(),
            endpoint: format!(
                "unix /tmp/d.1000/b.aaaaaaaaaaaaaaaa/{}",
                dure_app::generation_socket_name(generation)
            ),
            backend_id: "dure-local".into(),
        };
        let one = agent("agent-b-1");
        for _ in 0..6 {
            recipients.spend(&serving("local-v1-before"), &one, start);
        }
        assert!(recipients.ready_at(&serving("local-v1-after"), &one, start) > start);
    }
}
