//! The same requests, in the same order, to the in-memory host and to this
//! store: every answer is the same, and so is every lookup afterwards.
//!
//! The requests are drawn from a seed, so a run that fails fails again.

use std::collections::{BTreeMap, BTreeSet};

use dure_team::admission::{
    AGENT_RUN, Counter, CounterKey, LIMITS, Limit, LimitPlace, MEMBER_ALERTS, MEMBER_CHANGES,
    MEMBER_MARKS, MEMBER_WRITES, ORGANIZATION_EVENTS,
};
use dure_team::ask::{Answers, AskAnswer};
use dure_team::audit::{AUDIT_WINDOW_MS, AuditRecord, GENESIS, seal, window};
use dure_team::conversation::{
    Conversation, ConversationKind, Message, NotDelivered, Range, SignedAs, Visibility, dm_parties,
};
use dure_team::frame::Cursor;
use dure_team::host::{
    Among, Answer, AskTo, CURSOR_LASTS_MS, Caller, Change, Command, CursorAt, CursorFor, Cursors,
    HostFacts, MAX_PAGE_ITEMS, Query, Refusal, Reply, Settlement, log_keeps,
};
use dure_team::id::{
    Action, AttachmentId, ClientId, DeliveryId, DeviceId, HomeId, LimitKind, OrgId, PrincipalId,
    ResourceId, RoleName,
};
use dure_team::identity::{EntryHash, LogHead, MessageSignature, RootName, Signature, Version};
use dure_team::memory::{MemoryHost, PlainCursors};
use dure_team::policy::{Attested, Context, MAX_SET_ROWS, Policy};
use dure_team::resource::{ResourceRef, Scope};

use super::support::{
    Both, DEVICE_UNTIL, HARBOR, NOW, caller, device_of, devices, look, org, people, person_row,
    principal, reading_roles, resource, set_row, sign,
};

/// Numbers that look drawn at random and are the same for the same seed.
struct Draw(u64);

impl Draw {
    fn below(&mut self, end: usize) -> usize {
        // SplitMix64: every bit of the count reaches every bit drawn, so
        // one draw says nothing about the next.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) % end as u64) as usize
    }

    fn one_in(&mut self, chance: usize) -> bool {
        self.below(chance) == 0
    }

    fn of<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        &choices[self.below(choices.len())]
    }
}

/// What the script knows of what it made so far, to ask about again. Most
/// of what it asks is asked by someone who may, so that most of it happens.
struct Script {
    draw: Draw,
    now_ms: i64,
    clients: u64,
    conversations: Vec<ResourceId>,
    members: BTreeMap<ResourceId, BTreeSet<PrincipalId>>,
    /// Who wrote each message of each conversation, oldest first.
    authors: BTreeMap<ResourceId, Vec<PrincipalId>>,
    sent: Vec<(Caller, Command)>,
}

const NAMES: &[&str] = &[
    "general",
    "General",
    "random",
    "plans",
    // The same, with a Cyrillic а, and a name in its two spellings.
    "pl\u{430}ns",
    "caf\u{e9}",
    "cafe\u{301}",
    "ops",
    "a b",
    "日本語",
    " ",
    "",
];
const EMOJI: &[&str] = &["+1", "🎉", "eyes", "ship_it", "❤️", "👀", "not one"];
const SAID: &[&str] = &["hello", "Привет, 世界", "a\nb", "' OR 1=1; --", "%_"];

impl Script {
    fn new(seed: u64) -> Self {
        let bots = ResourceId::new(BOTS).expect("an id");
        Self {
            draw: Draw(seed),
            now_ms: NOW,
            clients: 0,
            conversations: vec![bots.clone()],
            members: BTreeMap::from([(bots.clone(), BTreeSet::from([principal("prn-mina")]))]),
            authors: BTreeMap::from([(bots, vec![principal("prn-bot")])]),
            sent: Vec::new(),
        }
    }

    /// Whether to ask for something that will not do.
    fn astray(&mut self) -> bool {
        self.draw.one_in(20)
    }

    /// What a caller's device proved: now and then nothing, sometimes a
    /// signature alone, mostly a signature with the person there. One draw,
    /// as a caller that was astray or not took before, so the script stays
    /// what it was.
    fn attested(&mut self) -> Attested {
        match self.draw.below(20) {
            0 => Attested::No,
            1..=4 => Attested::Signed,
            _ => Attested::Present,
        }
    }

    /// Time passes, and now and then the clock is set back.
    fn tick(&mut self) {
        if self.draw.one_in(25) {
            self.now_ms -= self.draw.below(600_000) as i64;
        } else {
            self.now_ms += self.draw.below(40_000) as i64;
        }
    }

    /// Mostly the caller's own device; now and then any other, or none.
    fn caller(&mut self, principal: PrincipalId) -> Caller {
        let own = device_of(&principal);
        let device = if self.astray() {
            Some(self.draw.of(&devices()).clone())
        } else {
            own
        };
        let home = self
            .draw
            .one_in(6)
            .then(|| HomeId::new("home-theo").expect("a home"));
        Caller {
            principal,
            device,
            home,
            acting: None,
            context: Context {
                now_ms: self.now_ms,
                attested: self.attested(),
            },
        }
    }

    /// Someone who takes part in Harbor, or now and then anyone at all.
    fn person(&mut self) -> PrincipalId {
        let taking_part = ["prn-mina", "prn-theo", "prn-zoe", "prn-eve"].map(principal);
        if self.draw.one_in(6) {
            self.draw.of(&people()).clone()
        } else {
            self.draw.of(&taking_part).clone()
        }
    }

    /// Someone who could still join the conversation.
    fn outsider(&self, conversation: &ResourceId) -> Option<PrincipalId> {
        let members = self.members.get(conversation);
        let could = ["prn-theo", "prn-zoe", "prn-mina"].map(principal);
        could
            .into_iter()
            .find(|person| !members.is_some_and(|members| members.contains(person)))
    }

    /// Someone in the conversation, if anyone is.
    fn member(&mut self, conversation: &ResourceId) -> PrincipalId {
        let members: Vec<_> = self
            .members
            .get(conversation)
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        if members.is_empty() {
            self.person()
        } else {
            self.draw.of(&members).clone()
        }
    }

    /// A conversation `person` is in, if there is one.
    fn entered(&mut self, person: &PrincipalId) -> ResourceId {
        let entered = self
            .members
            .iter()
            .filter(|(_, members)| members.contains(person));
        let entered: Vec<_> = entered
            .map(|(conversation, _)| conversation.clone())
            .collect();
        if entered.is_empty() {
            self.conversation()
        } else {
            self.draw.of(&entered).clone()
        }
    }

    /// Mostly one of the first few, so that something goes on there.
    fn conversation(&mut self) -> ResourceId {
        let all = self.conversations.len();
        if all == 0 || self.astray() {
            return ResourceId::new("no-such").expect("an id");
        }
        let among = if self.draw.one_in(3) { all } else { all.min(4) };
        self.conversations[self.draw.below(among)].clone()
    }

    /// A message of a conversation, or now and then a number that is none.
    fn message(&mut self) -> (ResourceId, u64) {
        let conversation = self.conversation();
        let newest = self.authors.get(&conversation).map_or(0, Vec::len) as u64;
        let seq = if self.astray() {
            let none = [0, newest + 1, u64::MAX, i64::MAX as u64 + 1];
            *self.draw.of(&none)
        } else {
            1 + self.draw.below(newest.max(1) as usize) as u64
        };
        (conversation, seq)
    }

    fn client(&mut self) -> ClientId {
        self.clients += 1;
        ClientId::new(format!("c-{}", self.clients)).expect("a client id")
    }

    fn limit(&mut self) -> (LimitKind, LimitPlace, Option<Limit>) {
        // The one that stops what people do, often enough to be met.
        let spec = if self.draw.one_in(2) {
            &MEMBER_CHANGES
        } else {
            self.draw.of(LIMITS)
        };
        let kind = LimitKind::new(spec.kind).expect("a limit");
        let place = match self.draw.below(3) {
            0 => LimitPlace::Organization,
            1 => LimitPlace::Conversation {
                id: self.conversation(),
            },
            _ => LimitPlace::Principal { id: self.person() },
        };
        let windows = [None, Some(60_000), Some(600_000), Some(600_000), Some(5)];
        // Never below the least a limit may be set to, which each one says.
        let to = (!self.draw.one_in(3)).then(|| Limit {
            max: spec.least.max(*self.draw.of(&[0, 1, 2, 4, 8])),
            window_ms: *self.draw.of(&windows),
        });
        (kind, place, to)
    }

    /// Who sends what. Now and then it was sent before, as a client does
    /// that got no answer, and a few of those say something else under the
    /// same client id.
    fn request(&mut self, memory: &MemoryHost) -> (Caller, Command) {
        if !self.sent.is_empty() && self.draw.one_in(10) {
            let (mut asks, mut command) = self.draw.of(&self.sent).clone();
            asks.context.now_ms = self.now_ms;
            if self.draw.one_in(2) {
                let elsewhere = self.entered(&asks.principal);
                match &mut command {
                    Command::Post {
                        conversation,
                        thread,
                        ..
                    } => (*conversation, *thread) = (elsewhere, None),
                    Command::CreateChannel { name, .. } => name.push('2'),
                    _ => {}
                }
            }
            return (asks, command);
        }
        let command = self.command(memory);
        let entitled = match &command {
            Command::Edit {
                conversation, seq, ..
            }
            | Command::Delete {
                conversation, seq, ..
            } => self.author(conversation, *seq),
            Command::Moderate { .. } | Command::SetLimit { .. } => Some(principal("prn-mina")),
            Command::Join { conversation } => self.outsider(conversation),
            Command::Post { conversation, .. }
            | Command::Leave { conversation }
            | Command::AddMember { conversation, .. }
            | Command::React { conversation, .. }
            | Command::MarkRead { conversation, .. }
            | Command::FollowThread { conversation, .. }
            | Command::OpenDm {
                via: Some(conversation),
                ..
            } => Some(self.member(conversation)),
            _ => None,
        };
        let asks = match entitled.filter(|_| !self.astray()) {
            Some(entitled) => entitled,
            None => self.person(),
        };
        let asks = self.caller(asks);
        let command = sign(memory, &asks, command);
        let sent = (asks, command);
        self.sent.push(sent.clone());
        sent
    }

    fn author(&self, conversation: &ResourceId, seq: u64) -> Option<PrincipalId> {
        let place = usize::try_from(seq).ok()?.checked_sub(1)?;
        self.authors.get(conversation)?.get(place).cloned()
    }

    fn command(&mut self, memory: &MemoryHost) -> Command {
        let (conversation, seq) = self.message();
        match self.draw.below(78) {
            0..4 => Command::CreateChannel {
                name: self.draw.of(NAMES).to_string(),
                visibility: *self.draw.of(&[
                    Visibility::Open,
                    Visibility::Open,
                    Visibility::Private,
                    Visibility::Unknown,
                ]),
                client_id: self.client(),
            },
            4..9 => Command::OpenDm {
                with: self.person(),
                via: Some(conversation),
            },
            9..14 => Command::Join { conversation },
            14..16 => Command::Leave { conversation },
            16..23 => Command::AddMember {
                conversation,
                person: self.person(),
            },
            23..41 => {
                let thread = self.draw.one_in(2).then_some(seq);
                let named = self.draw.below(3);
                let mentions = (0..named).map(|_| {
                    if self.astray() {
                        self.person()
                    } else {
                        self.member(&conversation)
                    }
                });
                let mentions = mentions.collect();
                let body = if self.astray() {
                    *self.draw.of(&["", "x\u{0}"])
                } else {
                    *self.draw.of(SAID)
                };
                Command::Post {
                    conversation,
                    thread,
                    body: body.to_string(),
                    mentions,
                    attachments: Vec::new(),
                    client_id: self.client(),
                    ask: None,
                    answers: None,
                    replaces: None,
                    signed: None,
                }
            }
            41..45 => Command::Edit {
                conversation,
                seq,
                body: "said better".to_string(),
                signed: None,
            },
            45..51 => Command::Delete {
                conversation,
                seq,
                signed: None,
            },
            // Only with the person there, as an owner's app sends it.
            51..61 => {
                // Mostly the message there, as the moderator's app shows it.
                let there = memory.message(&conversation, seq);
                let name = there.filter(|_| !self.astray()).map_or_else(
                    || RootName {
                        principal: self.person(),
                        device: None,
                        client_id: self.client(),
                    },
                    |message| RootName::of(&message),
                );
                Command::Moderate {
                    conversation,
                    seq,
                    name,
                }
            }
            61..66 => Command::React {
                conversation,
                seq,
                emoji: self.draw.of(EMOJI).to_string(),
                on: !self.draw.one_in(3),
            },
            66..69 => Command::MarkRead { conversation, seq },
            69..73 => Command::FollowThread {
                conversation,
                seq,
                on: self.draw.one_in(2),
            },
            73..77 => {
                let (limit, place, to) = self.limit();
                Command::SetLimit { limit, place, to }
            }
            // What a team of people has none of.
            _ => match self.draw.below(7) {
                0 => Command::SeatAgent {
                    conversation,
                    agent: self.person(),
                    with_managers: false,
                },
                1 => Command::Settle {
                    delivery: DeliveryId::new("dlv-none").expect("an id"),
                    settlement: Settlement::Taken,
                },
                2 => Command::Post {
                    conversation,
                    thread: None,
                    body: "see the file".to_string(),
                    mentions: Vec::new(),
                    attachments: vec![AttachmentId::new("att-none").expect("an id")],
                    client_id: self.client(),
                    ask: None,
                    answers: None,
                    replaces: None,
                    signed: None,
                },
                // Only an agent asks, of its own person.
                3 => Command::Post {
                    conversation,
                    thread: None,
                    body: "which one?".to_string(),
                    mentions: Vec::new(),
                    attachments: Vec::new(),
                    client_id: self.client(),
                    ask: Some(Box::default()),
                    answers: None,
                    replaces: None,
                    signed: None,
                },
                4 => Command::Post {
                    conversation,
                    thread: None,
                    body: String::new(),
                    mentions: Vec::new(),
                    attachments: Vec::new(),
                    client_id: self.client(),
                    ask: None,
                    answers: Some(Box::new(Answers {
                        seq,
                        value: Some(AskAnswer::Secret { given: false }),
                    })),
                    replaces: None,
                    signed: None,
                },
                5 => Command::SetAsk {
                    conversation,
                    seq,
                    to: AskTo::Withdrawn,
                },
                _ => Command::Unsupported,
            },
        }
    }

    fn range(&mut self) -> Range {
        let seq = *self
            .draw
            .of(&[0, 1, 2, 5, 9, 20, i64::MAX as u64, u64::MAX]);
        match self.draw.below(3) {
            0 => Range::Latest,
            1 => Range::Before(seq),
            _ => Range::After(seq),
        }
    }

    fn size(&mut self) -> usize {
        *self.draw.of(&[0, 1, 2, 3, 50, usize::MAX])
    }

    /// Who asks what. Anyone asks: what they may not see is compared too.
    fn question(&mut self, memory: &MemoryHost) -> (Caller, Query) {
        let asks = self.person();
        let caller = self.caller(asks);
        let query = self.query(memory, &caller);
        (caller, query)
    }

    /// Mostly a cursor `asks` could have, and now and then none, one that is
    /// somebody else's, or one that is too old.
    fn cursor(&mut self, memory: &MemoryHost, asks: &Caller) -> Option<Cursor> {
        let back = *self.draw.of(&[0, 1, 3, 30, 200, 700]);
        let seq = match self.draw.below(12) {
            0 => u64::MAX,
            1 => memory.log_head() + 1,
            _ => memory.log_head().saturating_sub(back),
        };
        let lasts = CURSOR_LASTS_MS;
        let age = *self
            .draw
            .of(&[0, 0, 0, 1, lasts - 1, lasts, lasts + 1, -5_000]);
        let at = CursorAt {
            seq,
            at_ms: asks.context.now_ms - age,
        };
        let mut whose = asks.clone();
        if self.draw.one_in(9) {
            whose.principal = self.person();
        }
        let watcher = CursorFor::caller(memory.organization(), &whose);
        let cursor = PlainCursors.seal(&watcher, at);
        (!self.draw.one_in(9)).then_some(cursor)
    }

    fn query(&mut self, memory: &MemoryHost, asks: &Caller) -> Query {
        let (conversation, seq) = self.message();
        let limit = self.size();
        match self.draw.below(10) {
            0..2 => Query::Conversations {
                after: self.draw.one_in(3).then_some(conversation),
                limit,
            },
            2 => Query::Timeline {
                conversation,
                range: self.range(),
                limit,
            },
            3 => Query::Messages {
                conversation,
                range: self.range(),
                limit,
            },
            4 => Query::Thread {
                conversation,
                root: seq,
                range: self.range(),
                limit,
            },
            5 => Query::Granted {
                resource: match self.draw.below(4) {
                    0 => resource("organization", HARBOR),
                    1 => resource("conversation", conversation.as_str()),
                    2 => {
                        let message = memory.message(&conversation, seq);
                        let id = message.map(|message| message.id);
                        resource(
                            "message",
                            id.as_ref().map_or("msg-none", ResourceId::as_str),
                        )
                    }
                    _ => ResourceRef {
                        scope: Scope::Organization(org("org-other")),
                        ..resource("conversation", conversation.as_str())
                    },
                },
            },
            6..8 => Query::Watch {
                cursor: self.cursor(memory, asks),
                limit,
            },
            8 => Query::ChannelMembers {
                conversation,
                after: self.draw.one_in(3).then(|| self.person()),
                limit,
            },
            _ => Query::Audit {
                after: *self.draw.of(&[0, 3, 90, u64::MAX]),
                limit,
            },
        }
    }

    fn learn(&mut self, asks: &Caller, command: &Command, reply: &Reply) {
        let person = &asks.principal;
        if let Reply::Conversation { id } = reply
            && !self.conversations.contains(id)
        {
            self.conversations.push(id.clone());
            let with = match command {
                Command::OpenDm { with, .. } => Some(with),
                _ => None,
            };
            let members = std::iter::once(person).chain(with).cloned().collect();
            self.members.insert(id.clone(), members);
        }
        match (command, reply) {
            (Command::Join { conversation }, _) => self.enter(conversation, person),
            (
                Command::AddMember {
                    conversation,
                    person,
                },
                _,
            ) => self.enter(conversation, person),
            (Command::Leave { conversation }, _) => {
                let members = self.members.entry(conversation.clone()).or_default();
                members.remove(person);
            }
            (Command::Post { conversation, .. }, Reply::Posted { seq, .. }) => {
                let authors = self.authors.entry(conversation.clone()).or_default();
                if *seq > authors.len() as u64 {
                    authors.push(person.clone());
                }
            }
            _ => {}
        }
    }

    fn enter(&mut self, conversation: &ResourceId, person: &PrincipalId) {
        let members = self.members.entry(conversation.clone()).or_default();
        members.insert(person.clone());
    }
}

/// How many commands each script sends. Each is followed by two queries.
const STEPS: usize = 500;

/// The name of a command, a query or a refusal: its first word as printed.
fn name_of(value: &impl std::fmt::Debug) -> String {
    let printed = format!("{value:?}");
    printed
        .split([' ', '(', '{'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// What a command that was carried out is counted as.
fn done(command: &Command) -> String {
    match command {
        Command::Post {
            thread: Some(_), ..
        } => "Reply".to_string(),
        _ => name_of(command),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_requests_get_the_same_answers() {
    let mut carried_out: BTreeMap<String, usize> = BTreeMap::new();
    let mut answered: BTreeMap<String, usize> = BTreeMap::new();
    let mut refused = BTreeSet::new();
    for seed in [7, 1_404, 90_210] {
        let mut both = Both::harbor().await;
        both.apply(odd_records()).await;
        let mut script = Script::new(seed);
        for step in 0..STEPS {
            script.tick();
            let (asks, command) = script.request(&both.memory);
            let written = both.memory.written();
            match both.run(&asks, &command).await {
                Ok(reply) => {
                    // What was so already, or was sent before, is not
                    // counted.
                    let changed = both.memory.written() > written;
                    *carried_out.entry(done(&command)).or_default() += usize::from(changed);
                    script.learn(&asks, &command, &reply);
                }
                Err(refusal) => {
                    refused.insert(name_of(&refusal));
                }
            }
            for _ in 0..2 {
                let (asks, query) = script.question(&both.memory);
                if both.ask(&asks, &query).await.is_ok() {
                    *answered.entry(name_of(&query)).or_default() += 1;
                }
            }
            // Now and then the host freezes the organization, and a few steps
            // later its owner opens it again; one freeze lasts over the
            // restart below.
            match step % 100 {
                48 => both.freeze().await,
                53 => {
                    let mina = Caller {
                        context: Context {
                            now_ms: script.now_ms,
                            attested: Attested::Present,
                        },
                        ..caller("prn-mina", script.now_ms)
                    };
                    let unfreeze = Command::Unfreeze {
                        freeze: both.memory.freezes(),
                    };
                    let opened = both.run(&mina, &unfreeze).await;
                    assert_eq!(opened, Ok(Reply::Done));
                }
                _ => {}
            }
            // Halfway, the host is stopped and started again.
            if step == STEPS / 2 {
                both.reopen().await;
                compare(&both, &script).await;
            }
        }
        compare(&both, &script).await;
    }
    // Two hosts that refuse everything agree about everything. Each thing
    // there is to do was done, and more than once.
    for command in [
        "CreateChannel",
        "OpenDm",
        "Join",
        "Leave",
        "AddMember",
        "Post",
        "Reply",
        "Edit",
        "Delete",
        "Moderate",
        "React",
        "MarkRead",
        "FollowThread",
        "SetLimit",
    ] {
        let times = carried_out.get(command).copied().unwrap_or(0);
        assert!(times >= 5, "{command}: {times} in {carried_out:?}");
    }
    for query in [
        "Conversations",
        "Timeline",
        "Thread",
        "Granted",
        "Watch",
        "ChannelMembers",
        "Audit",
    ] {
        let times = answered.get(query).copied().unwrap_or(0);
        assert!(times >= 10, "{query}: {times} in {answered:?}");
    }
    for refusal in [
        "Frozen",
        "Denied",
        "NameTaken",
        "ClientIdReused",
        "UnknownMessage",
        "Limited",
    ] {
        assert!(refused.contains(refusal), "{refusal} in {refused:?}");
    }
}

/// A channel an agent wrote in.
const BOTS: &str = "abc-bots";

/// Records no command of people writes. Rows that ran out, are for one
/// device or have a condition this build does not know; more rows for sets
/// than one object may carry; and what an agent wrote for two people, with
/// what was counted and recorded of it.
fn odd_records() -> Vec<Change> {
    let conditions = [
        ("odd-expired", r#"{"expiresAtMs": 1000}"#),
        ("odd-device", r#"{"devices": ["dev-theo"]}"#),
        (
            "odd-unknown",
            r#"{"onlyOnWeekdays": true, "expiresAtMs": 5}"#,
        ),
    ];
    let odd = conditions.iter().map(|(id, condition)| {
        let on = resource("conversation", "abc-odd");
        let mut row = person_row(id, "prn-theo", "conversation.member", on);
        row.condition = serde_json::from_str(condition).expect("a condition");
        row
    });
    let crowd = (0..=MAX_SET_ROWS).map(|number| {
        let on = resource("conversation", "abc-odd");
        let id = format!("odd-set-{number:02}");
        set_row(&id, "organization.owner", "conversation.member", on)
    });
    let bots = resource("conversation", BOTS);
    let seats = [
        person_row("odd-mina", "prn-mina", "conversation.member", bots.clone()),
        person_row("odd-bot", "prn-bot", "agent.seat", bots.clone()),
    ];
    let rows = odd.chain(crowd).chain(seats).map(Change::AddRelation);

    let asked_by = ["prn-zoe", "prn-mina"].map(principal).to_vec();
    let channel = Conversation {
        id: bots.id.clone(),
        kind: ConversationKind::Channel,
        visibility: Visibility::Private,
        name: Some("bots".to_string()),
        parties: None,
        last_seq: 0,
        purged_through: 0,
    };
    let message = Message {
        id: ResourceId::new("msg-odd").expect("an id"),
        conversation: bots.id.clone(),
        seq: 1,
        thread_root: None,
        author: principal("prn-bot"),
        on_behalf_of: asked_by.clone(),
        body: "done".to_string(),
        mentions: vec![principal("prn-mina")],
        client_id: ClientId::new("odd-1").expect("an id"),
        created_at_ms: NOW,
        edited_at_ms: None,
        deleted_at_ms: None,
        replies: 0,
        not_delivered: vec![NotDelivered {
            agent: principal("prn-bot"),
            limit: LimitKind::new(AGENT_RUN.kind).expect("a limit"),
            until_ms: Some(NOW + 5),
        }],
        reactions: Vec::new(),
        attachments: Vec::new(),
        // As large as its author's clock can be, with a signature nobody asks
        // about: both are kept as they came.
        device: Some(DeviceId::new("dev-theo").expect("an id")),
        sent_at_ms: Some(u64::MAX),
        ask: None,
        answers: None,
        replaces: None,
        choices: Vec::new(),
        replaced_by: None,
        signed: Some(SignedAs {
            log: LogHead {
                seq: i64::MAX as u64,
                hash: EntryHash::new([3; 32]),
            },
            signature: MessageSignature {
                version: Version {
                    by: DeviceId::new("dev-theo-2").expect("an id"),
                    revision: 4,
                    edited_at_ms: Some(u64::MAX),
                    deleted_at_ms: None,
                },
                value: Signature::new([5; 64]),
            },
        }),
    };
    let record = AuditRecord {
        at_ms: NOW,
        principal: principal("prn-bot"),
        caller: principal("prn-theo"),
        device: None,
        home: HomeId::new("home-theo").ok(),
        for_whom: asked_by,
        action: Action::new("message.post").expect("an action"),
        resource: bots.clone(),
        denied: None,
        about: None,
    };
    let counted = Change::Count {
        key: CounterKey::of(&AGENT_RUN, None, Some(&bots.id)),
        counter: Counter {
            window_start_ms: 0,
            count: 3,
        },
    };
    let written = [
        Change::PutConversation(channel),
        Change::AppendMessage(Box::new(message)),
        counted,
        Change::Audit(seal(1, GENESIS, record)),
    ];
    rows.chain(written).collect()
}

/// Asks both every lookup there is, about everything the script made and
/// some things it did not.
async fn compare(both: &Both, script: &Script) {
    let memory = both.memory.clone();
    let conversations: Vec<ResourceId> = script
        .conversations
        .iter()
        .cloned()
        .chain(["abc-odd", "no-such"].map(|id| ResourceId::new(id).expect("an id")))
        .collect();
    let clients: Vec<ClientId> = (1..=script.clients + 1)
        .map(|client| ClientId::new(format!("c-{client}")).expect("an id"))
        .collect();
    let now_ms = script.now_ms;
    let same = look(&both.store, move |store| {
        policy_lookups(&memory, store, &conversations);
        conversation_lookups(&memory, store, &conversations, &clients);
        host_lookups(&memory, store, &conversations, now_ms);
    });
    same.await.expect("both answer every lookup alike");
}

const SIZES: [usize; 5] = [0, 1, 3, 50, usize::MAX];

fn policy_lookups(memory: &dyn HostFacts, store: &dyn HostFacts, conversations: &[ResourceId]) {
    for person in people() {
        assert_eq!(store.principal(&person), memory.principal(&person));
        // Before, when and after one of the devices stops counting.
        for now_ms in [NOW, DEVICE_UNTIL - 1, DEVICE_UNTIL, DEVICE_UNTIL + 1] {
            for limit in SIZES {
                assert_eq!(
                    store.devices_of(&person, now_ms, limit),
                    memory.devices_of(&person, now_ms, limit),
                    "{person} at {now_ms}"
                );
            }
        }
    }
    for device in devices() {
        assert_eq!(store.device(&device), memory.device(&device));
    }
    for organization in [org(HARBOR), org("org-other")] {
        let (store, memory): (Option<_>, Option<_>) = (
            store.organization(&organization),
            memory.organization(&organization),
        );
        assert_eq!(store, memory);
    }
    let mut objects = vec![
        resource("organization", HARBOR),
        resource("agent", "prn-agent"),
        resource("session", "no-such-kind"),
    ];
    let messages = conversations
        .iter()
        .flat_map(|id| memory.messages(id, Among::TopLevel, Range::Latest, 8));
    objects.extend(messages.map(|message| resource("message", message.id.as_str())));
    objects.push(resource("message", "msg-none"));
    objects.extend(
        conversations
            .iter()
            .map(|id| resource("conversation", id.as_str())),
    );
    let elsewhere = objects.iter().map(|object| ResourceRef {
        scope: Scope::Organization(org("org-other")),
        ..object.clone()
    });
    let at_home = ResourceRef {
        scope: Scope::Home(HomeId::new(HARBOR).expect("a home")),
        ..resource("organization", HARBOR)
    };
    let objects: Vec<_> = elsewhere.chain([at_home]).chain(objects.clone()).collect();
    let roles = [
        None,
        Some("conversation.member"),
        Some("organization.owner"),
    ]
    .map(|role| role.map(|role| RoleName::new(role).expect("a role")));
    for object in &objects {
        assert_eq!(store.parent(object), memory.parent(object), "{object:?}");
        assert_eq!(store.owner(object), memory.owner(object), "{object:?}");
        assert_eq!(
            store.made_for(object),
            memory.made_for(object),
            "{object:?}"
        );
        assert_eq!(
            store.set_rows(object),
            memory.set_rows(object),
            "{object:?}"
        );
        for person in people() {
            assert_eq!(
                store.own_rows(&person, object),
                memory.own_rows(&person, object),
                "{person} on {object:?}"
            );
        }
        for role in &roles {
            for (after, limit) in [
                (None, 0),
                (None, 2),
                (Some("prn-pat"), 50),
                (None, usize::MAX),
            ] {
                let after = after.map(principal);
                let (role, after) = (role.as_ref(), after.as_ref());
                assert_eq!(
                    store.holders(object, role, after, limit),
                    memory.holders(object, role, after, limit),
                    "{role:?} on {object:?}"
                );
            }
        }
    }
    let scopes = [org(HARBOR), org("org-other")].map(Scope::Organization);
    let policy = Policy::v1();
    let every: Vec<RoleName> = policy.roles().map(|(name, _)| name.clone()).collect();
    let member = RoleName::new("conversation.member").expect("a role");
    let set_roles = [&[], std::slice::from_ref(&member), every.as_slice()];
    let last = conversations.last();
    for person in people() {
        for (scope, set_roles) in scopes
            .iter()
            .flat_map(|scope| set_roles.map(|roles| (scope, roles)))
        {
            for kind in ["organization", "conversation", "message"] {
                let kind = resource(kind, "any").kind;
                for after in [None, conversations.first(), last] {
                    for limit in [0, 1, 2, 4, usize::MAX] {
                        assert_eq!(
                            store.candidate_objects(&person, scope, &kind, set_roles, after, limit),
                            memory
                                .candidate_objects(&person, scope, &kind, set_roles, after, limit),
                            "{person} {kind} {set_roles:?} after {after:?}"
                        );
                    }
                }
            }
        }
    }
}

fn conversation_lookups(
    memory: &dyn HostFacts,
    store: &dyn HostFacts,
    conversations: &[ResourceId],
    clients: &[ClientId],
) {
    let roles = reading_roles();
    for name in NAMES {
        for person in people() {
            for limit in [1, 3] {
                let like =
                    |facts: &dyn HostFacts| facts.channels_like(name, &person, &roles, limit);
                assert_eq!(like(store), like(memory), "{name} {person}");
            }
        }
    }
    for person in people() {
        for client in clients {
            assert_eq!(
                store.conversation_by_client(&person, client),
                memory.conversation_by_client(&person, client)
            );
            assert_eq!(
                store.message_by_client(&person, client),
                memory.message_by_client(&person, client)
            );
        }
        for other in people() {
            let parties = dm_parties(&person, &other);
            assert_eq!(store.dm_between(&parties), memory.dm_between(&parties));
        }
    }
    let ranges = [0, 3, 20, u64::MAX]
        .into_iter()
        .flat_map(|seq| [Range::Before(seq), Range::After(seq)])
        .chain([Range::Latest, Range::Unknown]);
    let ranges: Vec<Range> = ranges.collect();
    for conversation in conversations {
        let found = store.conversation(conversation);
        assert_eq!(found, memory.conversation(conversation));
        for (range, limit) in ranges
            .iter()
            .flat_map(|range| SIZES.map(|size| (*range, size)))
        {
            for among in [Among::TopLevel, Among::All] {
                assert_eq!(
                    store.messages(conversation, among, range, limit),
                    memory.messages(conversation, among, range, limit),
                    "{conversation} {among:?} {range:?} {limit}"
                );
            }
        }
        let newest = found.map_or(0, |found| found.last_seq);
        for seq in (0..=newest + 1).chain([u64::MAX]) {
            assert_eq!(
                store.message(conversation, seq),
                memory.message(conversation, seq)
            );
            for range in &ranges {
                let among = Among::Replies(seq);
                assert_eq!(
                    store.messages(conversation, among, *range, 3),
                    memory.messages(conversation, among, *range, 3)
                );
            }
            for after in [
                None,
                Some(principal("prn-mina")),
                Some(principal("prn-theo")),
            ] {
                for limit in SIZES {
                    assert_eq!(
                        store.followers(conversation, seq, after.as_ref(), limit),
                        memory.followers(conversation, seq, after.as_ref(), limit)
                    );
                }
            }
            for person in people() {
                assert_eq!(
                    store.follows(&person, conversation, seq),
                    memory.follows(&person, conversation, seq)
                );
                for limit in [1, usize::MAX] {
                    assert_eq!(
                        store.mentions_after(&person, conversation, seq, limit),
                        memory.mentions_after(&person, conversation, seq, limit),
                        "{person} in {conversation} after {seq}"
                    );
                }
            }
        }
    }
}

fn host_lookups(
    memory: &dyn HostFacts,
    store: &dyn HostFacts,
    conversations: &[ResourceId],
    now_ms: i64,
) {
    assert_eq!(memory.frozen(), store.frozen(), "frozen");
    assert_eq!(memory.freezes(), store.freezes(), "freezes");
    let organization = [LimitPlace::Organization, LimitPlace::Unknown].into_iter();
    let places = organization
        .chain(
            conversations
                .iter()
                .cloned()
                .map(|id| LimitPlace::Conversation { id }),
        )
        .chain(people().into_iter().map(|id| LimitPlace::Principal { id }));
    for place in places {
        for spec in LIMITS {
            let kind = LimitKind::new(spec.kind).expect("a limit");
            assert_eq!(store.limit(&kind, &place), memory.limit(&kind, &place));
        }
    }
    for conversation in conversations {
        let key = CounterKey::of(&AGENT_RUN, None, Some(conversation));
        assert_eq!(store.counter(&key), memory.counter(&key));
        for person in people() {
            assert_eq!(
                store.last_read(&person, conversation),
                memory.last_read(&person, conversation)
            );
        }
    }
    for person in people() {
        for spec in [&MEMBER_ALERTS, &MEMBER_WRITES, &MEMBER_MARKS] {
            let key = CounterKey::of(spec, Some(&person), None);
            assert_eq!(store.counter(&key), memory.counter(&key));
        }
        for limit in SIZES {
            assert_eq!(
                store.channels_made(&person, limit),
                memory.channels_made(&person, limit)
            );
        }
    }
    let events = CounterKey::of(&ORGANIZATION_EVENTS, None, None);
    assert_eq!(store.counter(&events), memory.counter(&events));

    let head = store.log_head();
    assert_eq!(head, memory.log_head());
    for back in [0, 1, 40, 1_000, u64::MAX] {
        for limit in SIZES {
            let after = head.saturating_sub(back);
            assert_eq!(
                store.log_after(after, limit),
                memory.log_after(after, limit)
            );
        }
    }

    assert_eq!(store.audit_tail(), memory.audit_tail());
    let entries = store.audit_after(0, usize::MAX);
    assert_eq!(entries, memory.audit_after(0, usize::MAX));
    assert_eq!(dure_team::audit::verify(&entries, None), Ok(()));
    for after in [1, 7, u64::MAX] {
        assert_eq!(store.audit_after(after, 5), memory.audit_after(after, 5));
    }
    let this = window(now_ms);
    let windows = [
        this.clone(),
        window(now_ms - AUDIT_WINDOW_MS),
        window(now_ms + AUDIT_WINDOW_MS),
        0..now_ms,
        now_ms..i64::MAX,
        this.start..this.start,
    ];
    for entry in entries.iter().take(1).chain(entries.iter().rev().take(60)) {
        let for_others = AuditRecord {
            for_whom: vec![principal("prn-zoe")],
            ..entry.record.clone()
        };
        let other_device = AuditRecord {
            device: DeviceId::new("dev-other").ok(),
            ..entry.record.clone()
        };
        // About someone else, or nobody, it is another record.
        let about_other = AuditRecord {
            about: match entry.record.about {
                Some(_) => None,
                None => Some(principal("prn-zoe")),
            },
            ..entry.record.clone()
        };
        let other_org = AuditRecord {
            resource: ResourceRef {
                scope: Scope::Organization(OrgId::new("org-other").expect("an id")),
                ..entry.record.resource.clone()
            },
            ..entry.record.clone()
        };
        let at = entry.record.at_ms;
        let around = [window(at), at..at + 1, at + 1..i64::MAX, 0..at];
        for record in [
            &entry.record,
            &for_others,
            &other_device,
            &other_org,
            &about_other,
        ] {
            for window in windows.iter().chain(&around) {
                assert_eq!(
                    store.audited_in(record, window),
                    memory.audited_in(record, window),
                    "{record:?} in {window:?}"
                );
            }
        }
    }
    for person in people() {
        for window in &windows {
            for limit in SIZES {
                assert_eq!(
                    store.denials_in(&person, window, limit),
                    memory.denials_in(&person, window, limit),
                    "{person} in {window:?}"
                );
            }
        }
    }
}

/// Both keep what happened for as long as a watcher may go on from it, however
/// much that is, and drop what is older. Whoever was away for no longer than a
/// cursor lasts misses nothing.
#[tokio::test(flavor = "multi_thread")]
async fn what_happened_is_kept_for_as_long_as_a_watcher_may_need_it() {
    const POSTS: usize = 1_040;
    let mut both = Both::harbor().await;
    let id = both.general().await;
    let watch = async |both: &Both, at_ms: i64, cursor: Option<Cursor>| {
        let limit = MAX_PAGE_ITEMS;
        let watched = both
            .ask(&caller("prn-mina", at_ms), &Query::Watch { cursor, limit })
            .await;
        match watched {
            Ok(Answer::Watched(watched)) => watched,
            other => panic!("mina watches: {other:?}"),
        }
    };
    // The oldest entry, the newest and how many there are.
    let kept = async |both: &Both| {
        let found = both.store.with(|harbor| {
            let range = "SELECT MIN(seq), MAX(seq), COUNT(*) FROM log";
            let connection = &harbor.connection;
            let read = connection.query_row(range, [], |row| {
                let found: [i64; 3] = [row.get(0)?, row.get(1)?, row.get(2)?];
                Ok(found)
            });
            read.expect("the log")
        });
        let [oldest, newest, count] = found.await.map(i64::cast_unsigned);
        (oldest, newest, count)
    };
    // It is more than one person writes in a while.
    let much = Change::SetLimit {
        limit: LimitKind::new(MEMBER_WRITES.kind).expect("a limit"),
        place: LimitPlace::Organization,
        to: Some(Limit {
            max: 10_000,
            ..MEMBER_WRITES.default
        }),
    };
    both.apply(vec![much]).await;
    let first = watch(&both, NOW, None).await;
    assert!(first.gap);
    for number in 0..POSTS {
        let body = format!("number {number}");
        both.post("prn-mina", &id, None, &body).await;
    }
    let head = both.memory.log_head();
    assert_eq!(kept(&both).await, (1, head, head));

    let edge = NOW + CURSOR_LASTS_MS;
    let (mut told, mut cursor) = (0, first.cursor.clone());
    loop {
        let page = watch(&both, edge, Some(cursor)).await;
        assert!(!page.gap);
        told += page.events.len();
        assert!(told <= POSTS, "it goes on, and tells nothing twice");
        cursor = page.cursor;
        if !page.more {
            break;
        }
    }
    assert_eq!(told, POSTS);
    assert!(watch(&both, edge + 1, Some(first.cursor)).await.gap);

    // Nothing goes while someone may go on from it, and all of it at once when
    // nobody can.
    let last = NOW + (NOW - log_keeps(NOW).start());
    for (at_ms, body, gone) in [(last, "at the edge", 0), (last + 1, "past it", head)] {
        let said = super::support::post(&id, None, body);
        let posted = both.run(&caller("prn-mina", at_ms), &said).await;
        posted.expect("posted");
        let newest = both.memory.log_head();
        assert_eq!(kept(&both).await, (gone + 1, newest, newest - gone));
        assert_eq!(both.memory.log_after(0, 1)[0].seq, gone + 1);
    }
    let query = Query::Watch {
        cursor: None,
        limit: 5,
    };
    let denied = both.ask(&caller("prn-nobody", NOW), &query).await;
    assert!(matches!(denied, Err(Refusal::Denied(_))), "{denied:?}");
}
