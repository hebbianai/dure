//! The same requests, in the same order, to the in-memory host and to this
//! store: every answer is the same, and so is every lookup afterwards.
//!
//! The requests are drawn from a seed, so a run that fails fails again.

use std::collections::{BTreeMap, BTreeSet};

use dure_team::admission::{AGENT_RUN, CounterKey, LIMITS, Limit, LimitPlace, MEMBER_ALERTS};
use dure_team::audit::{AuditRecord, window_start};
use dure_team::conversation::{Range, Visibility, dm_parties};
use dure_team::host::{
    Answer, Caller, Change, Command, HostFacts, MAX_BEHIND, Query, Refusal, Reply, Settlement,
};
use dure_team::id::{
    AttachmentId, ClientId, DeliveryId, DeviceId, HomeId, LimitKind, OrgId, PrincipalId,
    ResourceId, RoleName,
};
use dure_team::policy::Context;
use dure_team::resource::{ResourceRef, Scope};

use super::support::{
    Both, HARBOR, NOW, caller, devices, look, org, people, person_row, principal, resource, set_row,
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

/// What the script knows of what it made so far, to ask about again.
struct Script {
    draw: Draw,
    now_ms: i64,
    clients: u64,
    conversations: Vec<ResourceId>,
    /// Who wrote each message of each conversation, oldest first.
    authors: BTreeMap<ResourceId, Vec<PrincipalId>>,
    sent: Vec<(Caller, Command)>,
}

const NAMES: &[&str] = &[
    "general", "General", "random", "plans", "ops", "a b", " ", "",
];
const EMOJI: &[&str] = &["+1", "🎉", "eyes", "ship_it", "❤️", "👀", "not one"];

impl Script {
    fn new(seed: u64) -> Self {
        Self {
            draw: Draw(seed),
            now_ms: NOW,
            clients: 0,
            conversations: vec![ResourceId::new("no-such").expect("an id")],
            authors: BTreeMap::new(),
            sent: Vec::new(),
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

    fn caller(&mut self) -> Caller {
        // Mostly those who are in, so that most of what is asked happens.
        let active = ["prn-mina", "prn-theo", "prn-zoe", "prn-vera"].map(principal);
        let who = if self.draw.one_in(12) {
            people()
        } else {
            active.to_vec()
        };
        let device = self
            .draw
            .one_in(4)
            .then(|| self.draw.of(&devices()).clone());
        let home = self
            .draw
            .one_in(6)
            .then(|| HomeId::new("home-theo").expect("a home"));
        Caller {
            principal: self.draw.of(&who).clone(),
            device,
            home,
            acting: None,
            context: Context {
                now_ms: self.now_ms,
                attested: !self.draw.one_in(5),
            },
        }
    }

    fn person(&mut self) -> PrincipalId {
        self.draw.of(&people()).clone()
    }

    /// Mostly one of the first few, so that something goes on there.
    fn conversation(&mut self) -> ResourceId {
        let busy = self.conversations.len().min(4);
        let all = self.conversations.len();
        let among = if self.draw.one_in(3) { all } else { busy };
        self.conversations[self.draw.below(among)].clone()
    }

    /// A message of a conversation, or now and then a number that is none.
    fn message(&mut self) -> (ResourceId, u64) {
        let conversation = self.conversation();
        let newest = self.authors.get(&conversation).map_or(0, Vec::len) as u64;
        let seq = if self.draw.one_in(15) {
            *self
                .draw
                .of(&[0, newest + 1, u64::MAX, i64::MAX as u64 + 1])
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
        let kind = LimitKind::new(self.draw.of(LIMITS).kind).expect("a limit");
        let place = match self.draw.below(3) {
            0 => LimitPlace::Organization,
            1 => LimitPlace::Conversation {
                id: self.conversation(),
            },
            _ => LimitPlace::Principal { id: self.person() },
        };
        let windows = [None, Some(60_000), Some(600_000), Some(5)];
        let to = (!self.draw.one_in(3)).then(|| Limit {
            max: self.draw.below(4) as u32,
            window_ms: *self.draw.of(&windows),
        });
        (kind, place, to)
    }

    /// Who sends what. Now and then it was sent before, as a client does
    /// that got no answer, and a few of those say something else under the
    /// same client id.
    fn request(&mut self) -> (Caller, Command) {
        if !self.sent.is_empty() && self.draw.one_in(12) {
            let (mut asks, mut command) = self.draw.of(&self.sent).clone();
            asks.context.now_ms = self.now_ms;
            if self.draw.one_in(3) {
                let elsewhere = self.conversation();
                match &mut command {
                    Command::Post { conversation, .. } => *conversation = elsewhere,
                    Command::CreateChannel { name, .. } => name.push('2'),
                    _ => {}
                }
            }
            return (asks, command);
        }
        let (mut asks, command) = (self.caller(), self.command());
        // What only one person may do is mostly asked by that person.
        let entitled = match &command {
            Command::Edit {
                conversation, seq, ..
            }
            | Command::Delete { conversation, seq } => self.author(conversation, *seq),
            Command::Moderate { .. } => Some(principal("prn-mina")),
            _ => None,
        };
        if let Some(entitled) = entitled.filter(|_| !self.draw.one_in(3)) {
            asks.principal = entitled;
            asks.device = None;
        }
        self.sent.push((asks.clone(), command.clone()));
        (asks, command)
    }

    fn author(&self, conversation: &ResourceId, seq: u64) -> Option<PrincipalId> {
        let place = usize::try_from(seq).ok()?.checked_sub(1)?;
        self.authors.get(conversation)?.get(place).cloned()
    }

    fn command(&mut self) -> Command {
        let (conversation, seq) = self.message();
        match self.draw.below(37) {
            0..3 => Command::CreateChannel {
                name: self.draw.of(NAMES).to_string(),
                visibility: *self.draw.of(&[
                    Visibility::Open,
                    Visibility::Open,
                    Visibility::Private,
                    Visibility::Unknown,
                ]),
                client_id: self.client(),
            },
            3..5 => Command::OpenDm {
                with: self.person(),
                via: conversation,
            },
            5..8 => Command::Join { conversation },
            8 => Command::Leave { conversation },
            9..11 => Command::AddMember {
                conversation,
                person: self.person(),
            },
            11..20 => {
                let thread = self.draw.one_in(2).then_some(seq);
                let named = self.draw.below(4);
                Command::Post {
                    conversation,
                    thread,
                    body: self
                        .draw
                        .of(&["hello", "Привет, 世界", "a\nb", "", "x\u{0}"])
                        .to_string(),
                    mentions: (0..named).map(|_| self.person()).collect(),
                    attachments: Vec::new(),
                    client_id: self.client(),
                }
            }
            20..22 => Command::Edit {
                conversation,
                seq,
                body: "said better".to_string(),
            },
            22 => Command::Delete { conversation, seq },
            23..27 => Command::Moderate { conversation, seq },
            27..31 => Command::React {
                conversation,
                seq,
                emoji: self.draw.of(EMOJI).to_string(),
                on: !self.draw.one_in(3),
            },
            31..33 => Command::MarkRead { conversation, seq },
            33 => Command::FollowThread {
                conversation,
                seq,
                on: self.draw.one_in(2),
            },
            34..36 => {
                let (limit, place, to) = self.limit();
                Command::SetLimit { limit, place, to }
            }
            // What a team of people has none of.
            _ => match self.draw.below(4) {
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

    fn query(&mut self) -> Query {
        let (conversation, seq) = self.message();
        let limit = self.size();
        match self.draw.below(9) {
            0..2 => Query::Conversations {
                after: self.draw.one_in(3).then_some(conversation),
                limit,
            },
            2..4 => Query::Timeline {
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
                    2 => resource("message", &format!("msg-{:06}", 1 + self.draw.below(400))),
                    _ => ResourceRef {
                        scope: Scope::Organization(org("org-other")),
                        ..resource("conversation", conversation.as_str())
                    },
                },
            },
            6..8 => Query::Watch {
                after: *self.draw.of(&[0, 1, 30, 200, 700, u64::MAX]),
                limit,
            },
            _ => Query::Audit {
                after: *self.draw.of(&[0, 3, 90, u64::MAX]),
                limit,
            },
        }
    }

    fn learn(&mut self, asks: &Caller, command: &Command, reply: &Reply) {
        match (command, reply) {
            (_, Reply::Conversation { id }) if !self.conversations.contains(id) => {
                self.conversations.push(id.clone());
            }
            (Command::Post { conversation, .. }, Reply::Posted { seq, .. }) => {
                let authors = self.authors.entry(conversation.clone()).or_default();
                if *seq > authors.len() as u64 {
                    authors.push(asks.principal.clone());
                }
            }
            _ => {}
        }
    }
}

/// How many commands each script sends. Each is followed by three queries.
const STEPS: usize = 350;

/// The name of a command, a query or a refusal: its first word as printed.
fn name_of(value: &impl std::fmt::Debug) -> String {
    let printed = format!("{value:?}");
    printed
        .split([' ', '(', '{'])
        .next()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_requests_get_the_same_answers() {
    let mut carried_out = BTreeSet::new();
    let mut refused = BTreeSet::new();
    let mut answered = BTreeSet::new();
    for seed in [7, 1_404, 90_210] {
        let mut both = Both::harbor().await;
        both.apply(odd_rows()).await;
        let mut script = Script::new(seed);
        for step in 0..STEPS {
            script.tick();
            let (asks, command) = script.request();
            match both.run(&asks, &command).await {
                Ok(reply) => {
                    carried_out.insert(name_of(&command));
                    script.learn(&asks, &command, &reply);
                }
                Err(refusal) => {
                    refused.insert(name_of(&refusal));
                }
            }
            for _ in 0..3 {
                let asks = script.caller();
                let query = script.query();
                if both.ask(&asks, &query).await.is_ok() {
                    answered.insert(name_of(&query));
                }
            }
            // Halfway, the host is stopped and started again.
            if step == STEPS / 2 {
                both.reopen().await;
                compare(&both, &script).await;
            }
        }
        compare(&both, &script).await;
    }
    // The scripts did what they are meant to compare.
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    let commands: BTreeSet<String> = names(&[
        "CreateChannel",
        "OpenDm",
        "Join",
        "Leave",
        "AddMember",
        "Post",
        "Edit",
        "Delete",
        "Moderate",
        "React",
        "MarkRead",
        "FollowThread",
        "SetLimit",
    ]);
    assert_eq!(carried_out, commands);
    let queries: BTreeSet<String> = names(&[
        "Conversations",
        "Timeline",
        "Thread",
        "Granted",
        "Watch",
        "Audit",
    ]);
    assert_eq!(answered, queries);
    for refusal in ["Denied", "NameTaken", "ClientIdReused", "UnknownMessage"] {
        assert!(refused.contains(refusal), "{refusal} in {refused:?}");
    }
}

/// Rows no command of people writes: one that ran out, one for a device,
/// one with a condition this build does not know, one for a set.
fn odd_rows() -> Vec<Change> {
    let conditions = [
        ("odd-expired", r#"{"expiresAtMs": 1000}"#),
        ("odd-device", r#"{"devices": ["dev-theo"]}"#),
        (
            "odd-unknown",
            r#"{"onlyOnWeekdays": true, "expiresAtMs": 5}"#,
        ),
    ];
    let mut rows: Vec<_> = conditions
        .iter()
        .map(|(id, condition)| {
            let on = resource("conversation", "cnv-odd");
            let mut row = person_row(id, "prn-theo", "conversation.member", on);
            row.condition = serde_json::from_str(condition).expect("a condition");
            row
        })
        .collect();
    let on = resource("conversation", "cnv-odd");
    rows.push(set_row(
        "odd-set",
        "organization.owner",
        "conversation.member",
        on,
    ));
    rows.into_iter().map(Change::AddRelation).collect()
}

/// Asks both every lookup there is, about everything the script made and
/// some things it did not.
async fn compare(both: &Both, script: &Script) {
    let memory = both.memory.clone();
    let conversations: Vec<ResourceId> = script
        .conversations
        .iter()
        .cloned()
        .chain([ResourceId::new("cnv-odd").expect("an id")])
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
    objects.extend((0..60).map(|id| resource("message", &format!("msg-{id:06}"))));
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
    for person in people() {
        for scope in &scopes {
            for kind in ["organization", "conversation", "message"] {
                let kind = resource(kind, "any").kind;
                let last = conversations.last();
                for after in [None, conversations.first(), last] {
                    for limit in [1, 4, usize::MAX] {
                        assert_eq!(
                            store.candidate_objects(&person, scope, &kind, after, limit),
                            memory.candidate_objects(&person, scope, &kind, after, limit),
                            "{person} {kind} after {after:?}"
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
    for name in NAMES {
        assert_eq!(store.channel_named(name), memory.channel_named(name));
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
        .chain([Range::Latest]);
    let ranges: Vec<Range> = ranges.collect();
    for conversation in conversations {
        let found = store.conversation(conversation);
        assert_eq!(found, memory.conversation(conversation));
        for (range, limit) in ranges
            .iter()
            .flat_map(|range| SIZES.map(|size| (*range, size)))
        {
            assert_eq!(
                store.timeline(conversation, range, limit),
                memory.timeline(conversation, range, limit),
                "{conversation} {range:?} {limit}"
            );
        }
        let newest = found.map_or(0, |found| found.last_seq);
        for seq in (0..=newest + 1).chain([u64::MAX]) {
            assert_eq!(
                store.message(conversation, seq),
                memory.message(conversation, seq)
            );
            for range in &ranges {
                assert_eq!(
                    store.replies(conversation, seq, *range, 3),
                    memory.replies(conversation, seq, *range, 3)
                );
            }
            for limit in SIZES {
                assert_eq!(
                    store.followers(conversation, seq, limit),
                    memory.followers(conversation, seq, limit)
                );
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
    let organization = std::iter::once(LimitPlace::Organization);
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
        let key = CounterKey::of(&MEMBER_ALERTS, Some(&person), None);
        assert_eq!(store.counter(&key), memory.counter(&key));
    }

    let head = store.log_head();
    assert_eq!(head, memory.log_head());
    for back in [0, 1, 40, MAX_BEHIND] {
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
    let window = window_start(now_ms);
    let times = [0, window, window - 300_000, now_ms, now_ms + 1, i64::MAX];
    for entry in entries.iter().rev().take(60) {
        let other_device = AuditRecord {
            device: DeviceId::new("dev-other").ok(),
            ..entry.record.clone()
        };
        let other_org = AuditRecord {
            resource: ResourceRef {
                scope: Scope::Organization(OrgId::new("org-other").expect("an id")),
                ..entry.record.resource.clone()
            },
            ..entry.record.clone()
        };
        for record in [&entry.record, &other_device, &other_org] {
            for since in times.into_iter().chain([entry.record.at_ms]) {
                assert_eq!(
                    store.audited_since(record, since),
                    memory.audited_since(record, since),
                    "{record:?} since {since}"
                );
            }
        }
    }
    for person in people() {
        for since in times {
            for limit in SIZES {
                assert_eq!(
                    store.denials_since(&person, since, limit),
                    memory.denials_since(&person, since, limit),
                    "{person} since {since}"
                );
            }
        }
    }
}

/// A watcher far behind is told so, by both, from where the store still has
/// the log.
#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_behind_what_is_kept_of_the_log_gets_the_same() {
    let mut both = Both::harbor().await;
    let mina = caller("prn-mina", NOW);
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-general").expect("an id"),
    };
    let made = both.run(&mina, &create).await;
    let Ok(Reply::Conversation { id }) = made else {
        panic!("general is made: {made:?}");
    };
    let posts = MAX_BEHIND + 40;
    for number in 0..posts {
        let post = Command::Post {
            conversation: id.clone(),
            thread: None,
            body: format!("number {number}"),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("p-{number}")).expect("an id"),
        };
        both.run(&mina, &post).await.expect("posted");
    }
    let kept: i64 = both
        .store
        .with(|harbor| {
            let count = "SELECT COUNT(*) FROM log";
            let connection = &harbor.connection;
            connection
                .query_row(count, [], |row| row.get(0))
                .expect("a count")
        })
        .await;
    assert_eq!(kept, MAX_BEHIND as i64);

    let head = both.memory.log_head();
    assert!(head > posts);
    for after in [0, head - MAX_BEHIND - 1, head - MAX_BEHIND, head - 3, head] {
        let watch = Query::Watch { after, limit: 50 };
        let Ok(Answer::Watched(watched)) = both.ask(&mina, &watch).await else {
            panic!("mina watches from {after}");
        };
        assert_eq!(watched.gap, after < head - MAX_BEHIND, "from {after}");
    }
    let denied = both
        .ask(
            &caller("prn-nobody", NOW),
            &Query::Watch { after: 0, limit: 5 },
        )
        .await;
    assert!(matches!(denied, Err(Refusal::Denied(_))), "{denied:?}");
}
