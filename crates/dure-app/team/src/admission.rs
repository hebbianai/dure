//! Rates and volumes: how much of something may happen, decided after
//! [`authorize`](crate::policy::authorize) has allowed it.
//!
//! Admission grants nothing. It only says "not now" to what the rules
//! already allow, so a mistake here can make the team space quieter and
//! never more open.
//!
//! What is counted, and how much of it, is data: [`LIMITS`] names each limit
//! with its default, and a stored [`Limit`] overrides the numbers for the
//! organization, one conversation or one principal.

use serde::{Deserialize, Serialize};

use crate::conversation::Sender;
use crate::id::{LimitKind, PrincipalId, ResourceId};
use crate::names::limit;

/// The shortest window a stored limit may count over.
pub const MIN_WINDOW_MS: i64 = 1_000;
/// The longest window any stored limit may count over: one day.
pub const MAX_WINDOW_MS: i64 = 24 * 60 * 60 * 1_000;

/// How much, in how long.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limit {
    /// The most in one window, or at once when there is no window.
    pub max: u32,
    /// The window the count is taken over. `None` counts what is there
    /// now: a queue, or a run that something else ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_ms: Option<i64>,
}

/// What happens to whatever goes above a limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Over {
    /// It is not taken now: whoever sent it gathers what it has into one
    /// and comes back when the window ends.
    Digest,
    /// It is not taken.
    Refuse,
}

/// One limit of the built-in table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LimitSpec {
    pub kind: &'static str,
    /// What holds where no stored limit says otherwise.
    pub default: Limit,
    /// The least it may be set to.
    pub least: u32,
    /// The longest window it may be counted over.
    pub longest_ms: i64,
    pub over: Over,
    /// Whether it is counted for one principal, and so may be set for one.
    pub per_principal: bool,
    /// Whether it is counted in one conversation, and so may be set for
    /// one.
    pub per_conversation: bool,
}

const TEN_MINUTES_MS: i64 = 10 * 60 * 1_000;

/// How far apart the times of two requests may be that are served one after the
/// other, when the clock was not set.
pub(crate) const CLOCK_SLACK_MS: i64 = 60 * 1_000;

const fn spec(kind: &'static str, max: u32, window_ms: Option<i64>, over: Over) -> LimitSpec {
    LimitSpec {
        kind,
        default: Limit { max, window_ms },
        least: 0,
        longest_ms: MAX_WINDOW_MS,
        over,
        per_principal: true,
        per_conversation: false,
    }
}

/// What one agent posts in one conversation. Above it the agent is told to
/// gather the rest into one post.
pub const AGENT_POSTS: LimitSpec = LimitSpec {
    per_conversation: true,
    ..spec(limit::AGENT_POSTS, 30, Some(TEN_MINUTES_MS), Over::Digest)
};
/// The reactions one agent gives or takes back in one conversation. Each
/// one is a change everyone watching is told of.
pub const AGENT_REACTIONS: LimitSpec = LimitSpec {
    per_conversation: true,
    ..spec(
        limit::AGENT_REACTIONS,
        30,
        Some(TEN_MINUTES_MS),
        Over::Refuse,
    )
};
/// The deliveries to other people's agents that one person's own requests
/// make: by their own messages, and by what their agents write for them
/// alone ([`reach_used`]).
pub const MEMBER_MENTIONS: LimitSpec = spec(
    limit::MEMBER_MENTIONS,
    30,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// The deliveries to other people's agents that one person's agents make
/// on someone else's request. A budget of its own: a teammate who asks
/// someone's agent for a lot uses up none of what that person may ask for
/// themselves, and none of their own.
pub const MEMBER_RELAYS: LimitSpec =
    spec(limit::MEMBER_RELAYS, 30, Some(TEN_MINUTES_MS), Over::Refuse);
/// The alerts to other people that one person's own requests raise: by
/// their own messages, and by what their agents write for them alone.
pub const MEMBER_ALERTS: LimitSpec =
    spec(limit::MEMBER_ALERTS, 60, Some(TEN_MINUTES_MS), Over::Refuse);
/// The alerts that what one person's agents write on someone else's
/// request raises. A budget of its own, as [`MEMBER_RELAYS`] is.
pub const MEMBER_RELAY_ALERTS: LimitSpec = spec(
    limit::MEMBER_RELAY_ALERTS,
    60,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// What one person changes about who is where and what is set: the
/// conversations they make, join and leave, whom they add and invite, the
/// agents they register, seat and unseat and who manages those, limits and
/// retention. Each is recorded in the audit when it happens, and each can be
/// done and undone for ever, so this bounds what one person writes there.
/// Setting a limit is one of them, so there is always one: at none, nobody
/// could ever set this one back.
pub const MEMBER_CHANGES: LimitSpec = LimitSpec {
    least: 1,
    ..spec(
        limit::MEMBER_CHANGES,
        60,
        Some(TEN_MINUTES_MS),
        Over::Refuse,
    )
};
/// What one person writes: every command that others may see something of, or
/// that is kept for them. It is more than anyone does by hand, and it bounds what
/// one person adds to the organization's log, which everyone who watches reads
/// through.
pub const MEMBER_WRITES: LimitSpec = spec(
    limit::MEMBER_WRITES,
    600,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// What one person's agents write, all of them together. A budget of its own:
/// agents that are busy, for their owner or for someone else, use up nothing of
/// what their owner may write themselves.
pub const MEMBER_AGENT_WRITES: LimitSpec = spec(
    limit::MEMBER_AGENT_WRITES,
    600,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// What one person says of themselves: up to where they have read, and what
/// alerts them. Nobody else sees it. It is counted apart, because an app marks
/// what its person reads, and reading a busy channel must not use up what they
/// may write there.
pub const MEMBER_MARKS: LimitSpec = spec(
    limit::MEMBER_MARKS,
    1_200,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// What one person does to manage an organization: the limits they set, how long
/// messages are kept, and the messages they take down. Nothing else uses it up,
/// neither what they write nor what their agents do, and it is never so low or
/// counted over so long that someone locks themselves out.
pub const MEMBER_MANAGING: LimitSpec = LimitSpec {
    least: 60,
    longest_ms: TEN_MINUTES_MS,
    ..spec(
        limit::MEMBER_MANAGING,
        600,
        Some(TEN_MINUTES_MS),
        Over::Refuse,
    )
};
/// The channels one person made. A channel is there for good.
pub const MEMBER_CHANNELS: LimitSpec = spec(limit::MEMBER_CHANNELS, 200, None, Over::Refuse);
/// What happens in the organization, counted in entries of its log: whatever all
/// its members write together. It is far more than one of them may write in the
/// same time, so nobody uses it up alone. What takes something away is held at
/// twice as much, so that one window has no more than that.
///
/// Whoever comes to it learns that everyone together wrote as much, also where
/// they cannot read. So it is raised and never lowered: whoever wants less sets
/// what one person may write.
pub const ORGANIZATION_EVENTS: LimitSpec = LimitSpec {
    per_principal: false,
    least: 10_000,
    longest_ms: TEN_MINUTES_MS,
    ..spec(
        limit::ORGANIZATION_EVENTS,
        10_000,
        Some(TEN_MINUTES_MS),
        Over::Refuse,
    )
};
// One member with their agents is far from what everyone may write, though some
// of what they do makes several entries.
const _: () = {
    let one = MEMBER_WRITES.default.max + MEMBER_AGENT_WRITES.default.max;
    assert!(ORGANIZATION_EVENTS.least > 5 * one);
};

/// What reaches one agent that is not its owner's own request.
pub const AGENT_INCOMING: LimitSpec = spec(
    limit::AGENT_INCOMING,
    60,
    Some(TEN_MINUTES_MS),
    Over::Refuse,
);
/// What waits to be delivered to one agent.
pub const AGENT_QUEUED: LimitSpec = spec(limit::AGENT_QUEUED, 32, None, Over::Refuse);
/// The files kept for one member, in kibibytes ([`kibibytes`]): their own
/// and their agents'. Counted in kibibytes so that a limit of several
/// gibibytes is still a number a limit holds.
pub const MEMBER_STORAGE: LimitSpec = spec(limit::MEMBER_STORAGE, 1024 * 1024, None, Over::Refuse);
/// What agents have delivered to agents in one conversation since a person
/// last wrote there: the loop guard.
pub const AGENT_RUN: LimitSpec = LimitSpec {
    per_principal: false,
    per_conversation: true,
    ..spec(limit::AGENT_RUN, 8, None, Over::Refuse)
};

/// What [`AGENT_RUN`] is in a personal workspace as it is founded (#2651).
/// There the person's own budgets count nothing their agents ask of each
/// other, so this is the only brake (lead ruling).
pub const PERSONAL_AGENT_RUN: Limit = Limit {
    max: 4,
    window_ms: None,
};
const _: () = assert!(PERSONAL_AGENT_RUN.max >= AGENT_RUN.least);

/// The invites that are open at once: neither used nor past their time.
pub const ORGANIZATION_INVITES: LimitSpec = LimitSpec {
    per_principal: false,
    ..spec(limit::ORGANIZATION_INVITES, 20, None, Over::Refuse)
};

/// The entries kept beside the membership log for one member. Whoever sends
/// them to a restored host sends as many as it lost, and any member can sign
/// more of them without end.
pub const MEMBER_SUPERSEDED: LimitSpec = spec(limit::MEMBER_SUPERSEDED, 500, None, Over::Refuse);

/// Every limit this build asks.
pub const LIMITS: &[LimitSpec] = &[
    AGENT_POSTS,
    AGENT_REACTIONS,
    MEMBER_MENTIONS,
    MEMBER_RELAYS,
    MEMBER_ALERTS,
    MEMBER_RELAY_ALERTS,
    MEMBER_CHANGES,
    MEMBER_WRITES,
    MEMBER_AGENT_WRITES,
    MEMBER_MARKS,
    MEMBER_MANAGING,
    MEMBER_CHANNELS,
    AGENT_INCOMING,
    AGENT_QUEUED,
    MEMBER_STORAGE,
    AGENT_RUN,
    ORGANIZATION_INVITES,
    ORGANIZATION_EVENTS,
    MEMBER_SUPERSEDED,
];

/// The built-in row of a limit, if this build asks it.
pub fn spec_of(kind: &LimitKind) -> Option<&'static LimitSpec> {
    LIMITS.iter().find(|spec| spec.kind == kind.as_str())
}

/// Where a stored limit holds. The narrowest one that applies is the one
/// that holds: for one principal, else for one conversation, else for the
/// organization.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "for", rename_all = "snake_case")]
pub enum LimitPlace {
    Organization,
    Conversation {
        id: ResourceId,
    },
    Principal {
        id: PrincipalId,
    },
    /// A place a newer peer names that this build does not know. No limit is
    /// stored for it.
    #[serde(other)]
    Unknown,
}

/// What one counter counts: a limit, for one principal, in one
/// conversation, or both.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterKey {
    pub limit: LimitKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal: Option<PrincipalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ResourceId>,
}

impl CounterKey {
    /// The counter of `spec` for these two. What the limit does not count
    /// by is left out, so one counter is never kept under two keys.
    pub fn of(
        spec: &LimitSpec,
        principal: Option<&PrincipalId>,
        conversation: Option<&ResourceId>,
    ) -> Self {
        Self {
            limit: limit::of(spec.kind),
            principal: principal.filter(|_| spec.per_principal).cloned(),
            conversation: conversation.filter(|_| spec.per_conversation).cloned(),
        }
    }

    /// Where a stored limit for this counter may be, narrowest first.
    pub fn places(&self) -> Vec<LimitPlace> {
        let principal = self
            .principal
            .iter()
            .map(|id| LimitPlace::Principal { id: id.clone() });
        let conversation = self
            .conversation
            .iter()
            .map(|id| LimitPlace::Conversation { id: id.clone() });
        principal
            .chain(conversation)
            .chain([LimitPlace::Organization])
            .collect()
    }
}

/// How much was counted, in the window that began at `window_start_ms`. A
/// count with no window begins at zero.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counter {
    pub window_start_ms: i64,
    pub count: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Accept,
    /// Not now: come back with one combined item at `until_ms`.
    Digest {
        until_ms: i64,
    },
    /// Not taken. `until_ms` is when the window ends, when there is one.
    Refuse {
        until_ms: Option<i64>,
    },
}

impl Admission {
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Accept)
    }

    /// When what was stopped may be tried again, if a time says so.
    pub fn until_ms(&self) -> Option<i64> {
        match self {
            Self::Accept => None,
            Self::Digest { until_ms } => Some(*until_ms),
            Self::Refuse { until_ms } => *until_ms,
        }
    }
}

/// When the window that holds `now_ms` began: windows are counted from
/// zero, one after another.
pub(crate) fn window_start(window_ms: i64, now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(window_ms)
}

/// What counts at `now_ms`: the stored count if it is of the window that
/// holds now, and nothing if that window has passed.
///
/// Requests are not served in the order of their times. One from just before a
/// later window counts in that one, once it has begun: otherwise two that take
/// turns at the edge would each start the count over. One from longer before was
/// sent after the clock was set back, and counts in its own.
fn counted(limit: &Limit, counter: Option<Counter>, now_ms: i64) -> Counter {
    let start = limit
        .window_ms
        .map_or(0, |window| window_start(window, now_ms));
    let soon = now_ms..=now_ms.saturating_add(CLOCK_SLACK_MS);
    let begins = |at_ms| {
        let window = limit.window_ms;
        window.is_some_and(|window| window_start(window, at_ms) == at_ms)
    };
    let holds = |counter: &Counter| {
        let at_ms = counter.window_start_ms;
        at_ms == start || (soon.contains(&at_ms) && begins(at_ms))
    };
    counter.filter(holds).unwrap_or(Counter {
        window_start_ms: start,
        count: 0,
    })
}

/// Decides whether `adding` more may happen at `now_ms`, given what was
/// counted so far. Only what is accepted is counted afterwards
/// ([`count_after`]).
pub fn admit(
    limit: &Limit,
    over: Over,
    counter: Option<Counter>,
    adding: u32,
    now_ms: i64,
) -> Admission {
    let so_far = counted(limit, counter, now_ms);
    if so_far.count.saturating_add(adding) <= limit.max {
        return Admission::Accept;
    }
    let until_ms = limit
        .window_ms
        .map(|window| so_far.window_start_ms + window);
    match (over, until_ms) {
        (Over::Digest, Some(until_ms)) => Admission::Digest { until_ms },
        // A count with no window has no time to come back at.
        (Over::Digest, None) | (Over::Refuse, _) => Admission::Refuse { until_ms },
    }
}

/// The counter to store once `adding` more were accepted at `now_ms`.
pub fn count_after(limit: &Limit, counter: Option<Counter>, adding: u32, now_ms: i64) -> Counter {
    let so_far = counted(limit, counter, now_ms);
    Counter {
        count: so_far.count.saturating_add(adding),
        ..so_far
    }
}

/// What `bytes` weigh against a limit counted in kibibytes: rounded up, so
/// no file weighs nothing.
pub fn kibibytes(bytes: u64) -> u32 {
    u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX)
}

/// Who pays for one delivery to an agent, or one alert to a person.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Paid<'a> {
    /// Nobody: it is wholly the request of the agent's own owner, or of
    /// the person alerted.
    Nobody,
    /// The sending person, as their own request: [`MEMBER_MENTIONS`].
    Own(&'a PrincipalId),
    /// The sending person, for what their agent sends on someone else's
    /// request: [`MEMBER_RELAYS`].
    Relayed(&'a PrincipalId),
}

/// Who pays for one delivery to an agent or one alert to a person that a
/// message makes.
///
/// Cost follows the backend the transport proved. `sending` is the person
/// whose backend sent the message: its author, or the owner of the agent
/// that wrote it. It is never the person whose request the message says it
/// is. That is the sending backend's own word, the delivery it names, and
/// a word must not move cost onto someone else: a backend that names one
/// person's delivery for ever spends nothing of theirs.
///
/// - Nobody pays when the request is wholly that of `whose`, the agent's
///   own owner or the person alerted: that costs nobody else.
/// - The sending person pays as for their own request when it is wholly
///   theirs,
/// - and as for a relay when their agent sends on someone else's.
pub fn reach_used<'a>(
    sender: &Sender,
    sending: &'a PrincipalId,
    whose: Option<&PrincipalId>,
) -> Paid<'a> {
    if whose.is_some_and(|owner| sender.wholly(owner)) {
        Paid::Nobody
    } else if sender.wholly(sending) {
        Paid::Own(sending)
    } else {
        Paid::Relayed(sending)
    }
}

/// Whether a limit is counted at `place`, so that one may be stored there. It
/// is asked before `place` is looked up, so the answer does not depend on
/// whether there is such a conversation or person.
pub fn check_place(spec: &LimitSpec, place: &LimitPlace) -> Result<(), &'static str> {
    let counted_there = match place {
        LimitPlace::Organization => true,
        LimitPlace::Conversation { .. } => spec.per_conversation,
        LimitPlace::Principal { .. } => spec.per_principal,
        LimitPlace::Unknown => false,
    };
    counted_there.then_some(()).ok_or("not_counted_there")
}

/// Why a limit is not one that may be stored at `place`.
pub fn check_limit(
    spec: &LimitSpec,
    place: &LimitPlace,
    limit: &Limit,
) -> Result<(), &'static str> {
    check_place(spec, place)?;
    if limit.max < spec.least {
        return Err("too_low");
    }
    match (spec.default.window_ms, limit.window_ms) {
        (Some(_), Some(window)) if (MIN_WINDOW_MS..=spec.longest_ms).contains(&window) => Ok(()),
        (Some(_), Some(_)) => Err("window_out_of_range"),
        (Some(_), None) => Err("window_missing"),
        (None, Some(_)) => Err("window_not_counted"),
        (None, None) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(id: &str) -> PrincipalId {
        PrincipalId::new(id).expect("valid")
    }

    fn conversation(id: &str) -> ResourceId {
        ResourceId::new(id).expect("valid")
    }

    #[test]
    fn a_limit_above_which_one_gathers_has_a_time_to_come_back_at() {
        for spec in LIMITS {
            if spec.over == Over::Digest {
                assert!(spec.default.window_ms.is_some(), "{}", spec.kind);
            }
            let anywhere = LimitPlace::Organization;
            assert_eq!(
                check_limit(spec, &anywhere, &spec.default),
                Ok(()),
                "{}",
                spec.kind
            );
        }
    }

    #[test]
    fn a_stored_limit_is_looked_for_narrowest_first() {
        let bot = principal("prn-bot");
        let general = conversation("general");
        let key = CounterKey::of(&AGENT_POSTS, Some(&bot), Some(&general));
        assert_eq!(
            key.places(),
            [
                LimitPlace::Principal { id: bot.clone() },
                LimitPlace::Conversation {
                    id: general.clone()
                },
                LimitPlace::Organization,
            ]
        );
        // What a limit does not count by is not part of its key.
        let incoming = CounterKey::of(&AGENT_INCOMING, Some(&bot), Some(&general));
        assert_eq!(incoming.conversation, None);
        assert_eq!(
            incoming.places(),
            [
                LimitPlace::Principal { id: bot.clone() },
                LimitPlace::Organization
            ]
        );
        let run = CounterKey::of(&AGENT_RUN, Some(&bot), Some(&general));
        assert_eq!(run.principal, None);
        assert_eq!(
            run.places(),
            [
                LimitPlace::Conversation { id: general },
                LimitPlace::Organization
            ]
        );
    }

    #[test]
    fn a_limit_is_stored_only_where_it_is_counted_and_with_a_window_it_has() {
        let bot = LimitPlace::Principal {
            id: principal("prn-bot"),
        };
        let general = LimitPlace::Conversation {
            id: conversation("general"),
        };
        let windowed = |window_ms| Limit {
            max: 5,
            window_ms: Some(window_ms),
        };
        let plain = Limit {
            max: 5,
            window_ms: None,
        };
        assert_eq!(
            check_limit(&AGENT_POSTS, &general, &windowed(60_000)),
            Ok(())
        );
        assert_eq!(check_limit(&AGENT_POSTS, &bot, &windowed(60_000)), Ok(()));
        assert_eq!(
            check_limit(&AGENT_INCOMING, &general, &windowed(60_000)),
            Err("not_counted_there")
        );
        assert_eq!(
            check_limit(&AGENT_RUN, &bot, &plain),
            Err("not_counted_there")
        );
        assert_eq!(check_limit(&AGENT_RUN, &general, &plain), Ok(()));
        // At none, nobody could ever set it back: that is a change too.
        let changes = |max| {
            let limit = Limit {
                max,
                ..windowed(60_000)
            };
            check_limit(&MEMBER_CHANGES, &LimitPlace::Organization, &limit)
        };
        assert_eq!((changes(0), changes(1)), (Err("too_low"), Ok(())));

        assert_eq!(
            check_limit(&AGENT_POSTS, &bot, &plain),
            Err("window_missing")
        );
        assert_eq!(
            check_limit(&AGENT_RUN, &general, &windowed(60_000)),
            Err("window_not_counted")
        );
        for window_ms in [MIN_WINDOW_MS, MAX_WINDOW_MS] {
            assert_eq!(
                check_limit(&AGENT_POSTS, &bot, &windowed(window_ms)),
                Ok(())
            );
        }
        for window_ms in [MIN_WINDOW_MS - 1, MAX_WINDOW_MS + 1, 0, -1] {
            assert_eq!(
                check_limit(&AGENT_POSTS, &bot, &windowed(window_ms)),
                Err("window_out_of_range"),
                "{window_ms}"
            );
        }
    }
}
