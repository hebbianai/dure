//! A small team organization built through the host's own commands, with
//! two people's backends linked to it.
//!
//! Harbor has Mina (owner), Theo and Zoe (members) and Vera (viewer). Mina's
//! backend runs `lead`, which manages `reviewer`; Theo's runs `bot`.

use std::sync::Arc;

use dure_team::admission::{Limit, LimitPlace};
use dure_team::conversation::Visibility;
use dure_team::frame::Cursor;
use dure_team::home::{HomeAgent, Moved, Observed, TurnCause, chain, for_person, observe};
use dure_team::host::feature::EVERY;
use dure_team::host::{
    Answer, Caller, Change, Command, CursorAt, CursorFor, Cursors, Event, HostFacts, Listed,
    MAX_PAGE_ITEMS, Query, Refusal, Reply, Watched,
};
use dure_team::id::{
    AgentRef, ClientId, DeviceId, HomeId, KeystoreClass, LimitKind, OrgId, PrincipalId,
    PrincipalKind, RelationId, ResourceId, RoleName, TurnId,
};
use dure_team::identity::Membership;
use dure_team::identity::RootName;
use dure_team::member::Charter;
use dure_team::memory::{Link, LinkRefusal, MemoryHome, MemoryHost, PlainCursors};
use dure_team::policy::{Attested, Condition, Context, Policy, RelationRow, Subject};
use dure_team::principal::{OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};

use super::app;
use super::keys::TestKeys;

pub const NOW: i64 = 1_000;
pub const HARBOR: &str = "org-harbor";

pub fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).expect("a principal id")
}

pub fn conversation(id: &str) -> ResourceId {
    ResourceId::new(id).expect("a conversation id")
}

pub fn agent(id: &str) -> AgentRef {
    AgentRef::new(id).expect("an agent ref")
}

pub fn home(id: &str) -> HomeId {
    HomeId::new(id).expect("a home id")
}

pub fn org(id: &str) -> OrgId {
    OrgId::new(id).expect("an organization id")
}

pub struct World {
    pub policy: Policy,
    pub host: MemoryHost,
    pub mina_home: MemoryHome,
    pub theo_home: MemoryHome,
    clients: u64,
    turns: u64,
}

/// The device each person of an organization made here has. Its keystore
/// lets only the app use its key, unless a test says otherwise
/// ([`put_on_device`]).
pub fn device_of(person: &str) -> DeviceId {
    DeviceId::new(format!("mdev-{person}")).expect("a device id")
}

/// Puts that device on record, with a keystore of this class.
pub fn put_on_device(host: &mut MemoryHost, person: &str, class: &str) {
    certify(host, person, &device_of(person), class);
}

/// Puts another device of someone's on record. All of them hold the same key.
pub fn certify(host: &mut MemoryHost, person: &str, device: &DeviceId, class: &str) {
    let organization = host.organization().clone();
    let certified = app::certify(&organization, &principal(person), device, class);
    host.apply(vec![certified]);
}

/// A person's caller on their device, which says that they are there.
pub fn caller(person: &str) -> Caller {
    Caller {
        principal: principal(person),
        device: Some(device_of(person)),
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::Present,
        },
    }
}

/// A person's caller at another time than [`NOW`].
pub fn caller_when(person: &str, now_ms: i64) -> Caller {
    Caller {
        context: Context {
            now_ms,
            attested: Attested::Present,
        },
        ..caller(person)
    }
}

/// A person's command that came through their own backend and was
/// confirmed on a device that holds the organization's key.
pub fn caller_at(person: &str, backend: &str) -> Caller {
    Caller {
        home: Some(home(backend)),
        ..caller(person)
    }
}

/// Takes down message `seq` of `id`, named as `host` has it, or by a name nobody
/// has when there is no such message.
pub fn take_down(host: &MemoryHost, id: &ResourceId, seq: u64) -> Command {
    let found = HostFacts::message(host, id, seq).map(|message| RootName::of(&message));
    let name = found.unwrap_or_else(|| RootName {
        principal: principal("prn-nobody"),
        device: None,
        client_id: ClientId::new("c-nobody").expect("an id"),
    });
    Command::Moderate {
        conversation: id.clone(),
        seq,
        name,
    }
}

/// An organization with its people and their roles in it, whom the first of
/// them let into a team. Their rows are written straight into the facts. Its
/// host offers every feature, so that the rules of each can be tested.
pub fn organization(id: &str, kind: OrganizationKind, people: &[(&str, &[&str])]) -> MemoryHost {
    let organization = org(id);
    let mut host = MemoryHost::empty(organization.clone())
        .with_keys(Arc::new(TestKeys::default()))
        .with_features(EVERY);
    let root = people[0].0;
    host.apply(vec![Change::Found(Charter {
        name: id.to_string(),
        kind,
        root: principal(root),
    })]);
    let scope = Scope::Organization(organization.clone());
    let on = ResourceRef::new(
        scope.clone(),
        dure_team::id::ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&organization),
    );
    for (name, roles) in people {
        if kind == OrganizationKind::Personal {
            let facts = PrincipalFacts {
                scope: scope.clone(),
                kind: PrincipalKind::new("person").expect("valid"),
                standing: Standing::Active,
                owner: None,
                expires_at_ms: None,
            };
            host.policy_facts().add_principal(principal(name), facts);
            put_on_device(&mut host, name, KeystoreClass::OS_BOUND);
        } else {
            let role = roles.first().unwrap_or(&"organization.member");
            let (by, person) = (principal(root), principal(name));
            let (changes, _) = app::let_in(&organization, host.head(), &by, &person, role);
            host.apply(changes);
            put_on_device(&mut host, name, KeystoreClass::OS_BOUND);
        }
        for role in *roles {
            host.policy_facts().add_row(RelationRow {
                id: RelationId::new(format!("r-{name}-{role}")).expect("valid"),
                subject: Subject::Principal {
                    id: principal(name),
                },
                role: RoleName::new(*role).expect("valid"),
                object: on.clone(),
                condition: Condition::default(),
            });
        }
    }
    host
}

/// A member row as a command would write it, for what no command writes
/// yet: entering a private channel.
pub fn member_row(id: &str, person: &str, channel: &str) -> RelationRow {
    row_on(id, &principal(person), "conversation.member", channel)
}

/// A row on a conversation, written straight into the facts: for what no
/// command writes yet, and for records no command would write at all.
pub fn row_on(id: &str, subject: &PrincipalId, role: &str, channel: &str) -> RelationRow {
    RelationRow {
        id: RelationId::new(id).expect("valid"),
        subject: Subject::Principal {
            id: subject.clone(),
        },
        role: RoleName::new(role).expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            dure_team::id::ResourceKind::new("conversation").expect("valid"),
            conversation(channel),
        ),
        condition: Condition::default(),
    }
}

impl World {
    /// The principal Theo's backend recorded for one of his agents.
    pub fn theo_principal(&self, name: &str) -> PrincipalId {
        use dure_team::home::HomeFacts;
        self.theo_home
            .principal_of(&agent(name))
            .expect("a registered agent")
    }

    /// The principal Mina's backend recorded for one of her agents.
    pub fn mina_home_principal(&self, name: &str) -> PrincipalId {
        use dure_team::home::HomeFacts;
        self.mina_home
            .principal_of(&agent(name))
            .expect("a registered agent")
    }

    pub fn harbor() -> Self {
        let host = organization(
            HARBOR,
            OrganizationKind::Team,
            &[
                ("prn-mina", &["organization.owner", "organization.member"]),
                ("prn-theo", &["organization.member"]),
                ("prn-zoe", &["organization.member"]),
                ("prn-vera", &["organization.viewer"]),
            ],
        );
        let mut mina_home = MemoryHome::new(home("home-mina"));
        mina_home.join(org(HARBOR), principal("prn-mina"));
        let mut theo_home = MemoryHome::new(home("home-theo"));
        theo_home.join(org(HARBOR), principal("prn-theo"));
        Self {
            policy: Policy::v1(),
            host,
            mina_home,
            theo_home,
            clients: 0,
            turns: 0,
        }
    }

    pub fn run(&mut self, person: &str, command: Command) -> Result<Reply, Refusal> {
        self.run_as(&caller(person), command)
    }

    /// Runs a command as the app of its caller sends it, with what they write
    /// signed.
    pub fn run_as(&mut self, caller: &Caller, command: Command) -> Result<Reply, Refusal> {
        let command = self.sign(caller, command);
        self.host.run(&self.policy, caller, &command)
    }

    pub fn sign(&self, caller: &Caller, command: Command) -> Command {
        let key = app::device_key(&caller.principal);
        app::sign(&self.host, self.host.organization(), caller, &key, command)
    }

    pub fn ask(&self, person: &str, query: Query) -> Result<Answer, Refusal> {
        self.host.ask(&self.policy, &caller(person), &query)
    }

    /// Where `person` goes on from after entry `seq` of the log, as the host
    /// wrote it at `at_ms`.
    pub fn cursor(&self, person: &str, seq: u64, at_ms: i64) -> Cursor {
        let caller = caller(person);
        let watcher = CursorFor::caller(self.host.organization(), &caller);
        PlainCursors.seal(&watcher, CursorAt { seq, at_ms })
    }

    /// The entry of the log after which `cursor` goes on, when it is
    /// `person`'s.
    pub fn place(&self, person: &str, cursor: &Cursor) -> Option<u64> {
        let caller = caller(person);
        let watcher = CursorFor::caller(self.host.organization(), &caller);
        PlainCursors.open(&watcher, cursor).map(|at| at.seq)
    }

    /// One page for `person`, after entry `seq` of the log.
    pub fn watch(&self, person: &str, seq: u64, limit: usize) -> Watched {
        self.watch_at(person, NOW, Some(self.cursor(person, seq, NOW)), limit)
    }

    pub fn watch_at(
        &self,
        person: &str,
        now_ms: i64,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Watched {
        let from = cursor.as_ref().and_then(|it| self.place(person, it));
        let query = Query::Watch { cursor, limit };
        let caller = caller_when(person, now_ms);
        let watched = match self.host.ask(&self.policy, &caller, &query) {
            Ok(Answer::Watched(watched)) => watched,
            other => panic!("{person} watches: {other:?}"),
        };
        // Whoever goes on while more wait comes to an end.
        let to = self.place(person, &watched.cursor);
        assert!(!watched.more || to > from, "from {from:?} to {to:?}");
        watched
    }

    /// Everything `person` is told that happened after entry `seq` of the
    /// log, page by page.
    pub fn told(&self, person: &str, seq: u64) -> Vec<Event> {
        let mut page = self.watch(person, seq, MAX_PAGE_ITEMS);
        let mut events = page.events;
        while page.more {
            page = self.watch_at(person, NOW, Some(page.cursor), MAX_PAGE_ITEMS);
            events.append(&mut page.events);
        }
        events
    }

    pub fn run_at(
        &mut self,
        person: &str,
        now_ms: i64,
        command: Command,
    ) -> Result<Reply, Refusal> {
        self.run_as(&caller_when(person, now_ms), command)
    }

    /// Sets, or with `None` removes, a limit as Mina, who manages Harbor.
    pub fn limit(&mut self, kind: &str, place: LimitPlace, to: Option<Limit>) {
        let command = Command::SetLimit {
            limit: LimitKind::new(kind).expect("a limit name"),
            place,
            to,
        };
        self.run("prn-mina", command).expect("the limit is set");
    }

    /// A name for a request that was not sent before.
    pub fn client_id(&mut self) -> ClientId {
        self.clients += 1;
        ClientId::new(format!("c-{}", self.clients)).expect("valid")
    }

    /// Lets everyone write as much at one moment as a test asks.
    pub fn without_hurry(&mut self) {
        for kind in ["member.changes", "member.writes", "organization.events"] {
            let much = Limit {
                max: 1_000_000,
                window_ms: Some(60_000),
            };
            self.limit(kind, LimitPlace::Organization, Some(much));
        }
        let many = Limit {
            max: 1_000_000,
            window_ms: None,
        };
        self.limit("member.channels", LimitPlace::Organization, Some(many));
    }

    /// Sends a command that `person` confirmed on their device, through
    /// their backend, which says what it knows of its own agents.
    pub fn confirmed(&mut self, person: &str, command: &Command) -> Result<Reply, LinkRefusal> {
        let backend = self.home_of(person);
        let at = caller_at(person, backend.id().as_str());
        let commands = for_person(&*backend, &org(HARBOR), command).map_err(LinkRefusal::Home)?;
        let mut reply = Reply::Done;
        for command in &commands {
            let ran = self.run_as(&at, command.clone());
            reply = ran.map_err(LinkRefusal::Host)?;
        }
        Ok(reply)
    }

    /// Sends a command as one of `owner`'s agents, through the owner's
    /// backend.
    pub fn as_agent(
        &mut self,
        owner: &str,
        name: &str,
        now_ms: i64,
        command: Command,
    ) -> Result<Reply, LinkRefusal> {
        self.link(owner).as_agent(&agent(name), &command, now_ms)
    }

    /// The agents a message was delivered to, in the order the deliveries
    /// were made.
    pub fn delivered(&self, id: &str, seq: u64) -> Vec<PrincipalId> {
        self.host
            .deliveries()
            .filter(|delivery| delivery.conversation == conversation(id) && delivery.seq == seq)
            .map(|delivery| delivery.principal.clone())
            .collect()
    }

    /// The conversations `person` lists, as they list them.
    pub fn listed(&self, person: &str) -> Vec<Listed> {
        let list = Query::Conversations {
            after: None,
            limit: 50,
        };
        match self.ask(person, list) {
            Ok(Answer::Conversations { items, .. }) => items,
            other => panic!("{person}'s conversations: {other:?}"),
        }
    }

    /// Makes a channel named `id`, and has the host give it `id` as its
    /// id too, so a test names it by what it is called.
    pub fn channel(&mut self, creator: &str, id: &str, visibility: Visibility) {
        self.clients += 1;
        let command = Command::CreateChannel {
            name: id.to_string(),
            visibility,
            client_id: ClientId::new(format!("c-{}", self.clients)).expect("valid"),
        };
        self.host
            .run_naming(&self.policy, &caller(creator), &command, &conversation(id))
            .expect("the channel is created");
    }

    /// Opens the direct conversation of `person` with `with`, as `id` if
    /// it is a new one.
    pub fn open_dm(
        &mut self,
        person: &str,
        id: &str,
        with: &PrincipalId,
        via: &str,
    ) -> Result<Reply, Refusal> {
        let command = Command::OpenDm {
            with: with.clone(),
            via: Some(conversation(via)),
        };
        self.host
            .run_naming(&self.policy, &caller(person), &command, &conversation(id))
    }

    pub fn join(&mut self, person: &str, id: &str) {
        self.run(
            person,
            Command::Join {
                conversation: conversation(id),
            },
        )
        .expect("joined");
    }

    fn home_of(&mut self, person: &str) -> &mut MemoryHome {
        match person {
            "prn-mina" => &mut self.mina_home,
            "prn-theo" => &mut self.theo_home,
            other => panic!("{other} has no backend in this world"),
        }
    }

    /// Makes one of `owner`'s agents known to the owner's backend and, with
    /// the agents that manage it, to the organization. Returns its
    /// principal. Managers are registered before those they manage.
    pub fn register(&mut self, owner: &str, name: &str, manager: Option<&str>) -> PrincipalId {
        let facts = HomeAgent {
            organization: org(HARBOR),
            manager: manager.map(agent),
            skips_prompts: false,
        };
        let backend = self.home_of(owner);
        backend.set_agent(agent(name), facts);
        let managers = chain(&*backend, &agent(name), &org(HARBOR)).expect("a chain to publish");
        let at = caller_at(owner, backend.id().as_str());
        let command = Command::RegisterAgent {
            agent: agent(name),
            managers,
        };
        let registered = self.host.run(&self.policy, &at, &command);
        let Ok(Reply::Agent { principal }) = registered else {
            panic!("{name} is registered: {registered:?}");
        };
        self.home_of(owner)
            .set_principal(agent(name), principal.clone());
        principal
    }

    pub fn seat(&mut self, owner: &str, id: &str, agent: &PrincipalId) -> Result<Reply, Refusal> {
        let command = Command::SeatAgent {
            conversation: conversation(id),
            agent: agent.clone(),
            with_managers: false,
        };
        self.run(owner, command)
    }

    /// The session host reports that a turn of one of `owner`'s agents
    /// began, and what waited for it is returned.
    pub fn turn_starts(&mut self, owner: &str, name: &str, cause: TurnCause) -> Moved {
        self.turns += 1;
        let turn = TurnId::new(format!("turn-{}", self.turns)).expect("valid");
        self.observe(owner, name, &Observed::Running { turn, cause })
    }

    /// The session host reports that the agent is waiting again.
    pub fn turn_ends(&mut self, owner: &str, name: &str) -> Moved {
        self.observe(owner, name, &Observed::Waiting)
    }

    pub fn observe(&mut self, owner: &str, name: &str, observed: &Observed) -> Moved {
        let backend = self.home_of(owner);
        let moved = observe(&*backend, &agent(name), observed);
        backend.apply(moved.changes.clone());
        // The backend tells the host what became of what waited.
        self.link(owner).report(&moved, NOW);
        moved
    }

    /// The link between `person`'s backend and the organization's host.
    pub fn link(&mut self, person: &str) -> Link<'_> {
        let home = match person {
            "prn-mina" => &mut self.mina_home,
            "prn-theo" => &mut self.theo_home,
            other => panic!("{other} has no backend in this world"),
        };
        Link {
            policy: &self.policy,
            host: &mut self.host,
            home,
            person: principal(person),
        }
    }

    /// A post command under a client id of its own.
    pub fn message(
        &mut self,
        id: &str,
        thread: Option<u64>,
        body: &str,
        mentions: &[&PrincipalId],
    ) -> Command {
        self.clients += 1;
        Command::Post {
            conversation: conversation(id),
            thread,
            body: body.to_string(),
            mentions: mentions.iter().map(|mention| (*mention).clone()).collect(),
            attachments: Vec::new(),
            client_id: ClientId::new(format!("c-{}", self.clients)).expect("valid"),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        }
    }

    /// Posts as a person and returns the message's sequence number.
    pub fn post(
        &mut self,
        person: &str,
        id: &str,
        thread: Option<u64>,
        body: &str,
        mentions: &[&PrincipalId],
    ) -> u64 {
        let command = self.message(id, thread, body, mentions);
        match self.run(person, command) {
            Ok(Reply::Posted { seq, .. }) => seq,
            other => panic!("{person} posts in {id}: {other:?}"),
        }
    }
}
