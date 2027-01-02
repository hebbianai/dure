//! People with keys, and a team organization they found, join and leave the
//! way their apps do: each app checks what the host carries with the
//! identity module's own checks, and signs only over what it checked.

use std::collections::BTreeMap;
use std::sync::Arc;

use dure_team::admission::{Limit, LimitPlace};
use dure_team::conversation::Visibility;
use dure_team::frame::Cursor;
use dure_team::host::{
    Answer, Caller, Challenge, Command, Founded, Founding, FoundingName, Hello, HostFrame,
    JoinerFrame, MAX_PAGE_ITEMS, Newcomer, Outcome, PendingJoin, Query, Refusal, Reply,
    RequestFrame, Watched,
};
use dure_team::id::{
    ClientId, DeviceId, DeviceKind, InviteId, KeystoreClass, LimitKind, PrincipalId, ResourceId,
    RoleName,
};
use dure_team::identity::{
    BesideRead, Change, CommittedJoin, Departed, DeviceCertificate, Entry, HostFingerprint,
    Invitation, InviteStatement, JoinAnswer, JoinCode, JoinRequest, Joiner, JoinerKeys, LogEntry,
    LogHead, Member, MemberDevice, Membership, MembershipLog, PublicKey, Random, Seen,
};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy, PolicyFacts};
use dure_team::principal::Standing;

use super::app::sign;
pub use super::app::signed;
use super::keys::TestKeys;
use super::world::{HARBOR, NOW, conversation, org};

pub const DAY: i64 = 24 * 60 * 60 * 1_000;

pub fn role(name: &str) -> RoleName {
    RoleName::new(name).expect("a role")
}

/// A random value that is another one for each `seed`.
pub fn random(seed: u8) -> Random {
    Random::new([seed; 32])
}

/// The fingerprint every app pinned.
pub fn fingerprint() -> HostFingerprint {
    HostFingerprint::new([7; 32])
}

/// Someone on a desktop app whose keystore binds its keys. Their keys go by
/// their name.
pub fn newcomer(name: &str, display_name: &str) -> Newcomer {
    Newcomer {
        display_name: display_name.to_string(),
        person_key: TestKeys::public(&format!("{name} person")),
        device_key: TestKeys::public(&format!("{name} device")),
        device_kind: DeviceKind::new(DeviceKind::DESKTOP).expect("valid"),
        keystore_class: KeystoreClass::new(KeystoreClass::OS_BOUND).expect("valid"),
    }
}

pub fn founding(name: &str, root: Newcomer) -> Founding {
    Founding {
        name: FoundingName::Team(name.to_string()),
        root,
    }
}

/// The entry a log begins with, as the key that goes by `key` signed it.
pub fn first_entry(founded: &Founded, root: &Newcomer, key: &str) -> LogEntry {
    entry(
        key,
        LogHead::START,
        Change::Member {
            by: founded.principal.clone(),
            member: Member {
                principal: founded.principal.clone(),
                person_key: root.person_key,
                role: role("organization.owner"),
                handle: founded.handle.clone(),
                display_name: root.display_name.clone(),
            },
        },
    )
}

/// What follows `head`, as the key that goes by `key` signed it.
pub fn entry(key: &str, head: LogHead, change: Change) -> LogEntry {
    let next = Entry {
        seq: head.seq + 1,
        prev: head.hash,
        change,
    };
    signed(&org(HARBOR), key, next)
}

pub fn device_certificate(
    principal: &PrincipalId,
    device: &DeviceId,
    newcomer: &Newcomer,
    key: &str,
) -> DeviceCertificate {
    signed(
        &org(HARBOR),
        key,
        MemberDevice {
            principal: principal.clone(),
            device: device.clone(),
            device_key: newcomer.device_key,
            device_kind: newcomer.device_kind.clone(),
            keystore_class: newcomer.keystore_class.clone(),
        },
    )
}

/// A person's caller on a device of theirs, and what it proved.
pub fn on_device(person: &PrincipalId, device: &DeviceId, attested: Attested) -> Caller {
    Caller {
        principal: person.clone(),
        device: Some(device.clone()),
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested,
        },
    }
}

/// Someone joining with an invite: what their app made, and the key that
/// came in the link.
#[derive(Clone, Debug)]
pub struct Joining {
    pub name: String,
    pub newcomer: Newcomer,
    pub invite: InviteId,
    /// The name of the invite's key.
    pub invite_key: String,
    pub random: Random,
}

impl Joining {
    pub fn keys(&self) -> JoinerKeys {
        JoinerKeys {
            invite_key: TestKeys::public(&self.invite_key),
            person_key: self.newcomer.person_key,
            device_key: self.newcomer.device_key,
            random: self.random,
        }
    }

    pub fn commit(&self) -> JoinerFrame {
        JoinerFrame::Commit {
            commitment: self.keys().commitment(),
        }
    }

    /// What they ask with, under the ids the host named.
    pub fn asks(&self, challenge: &Challenge) -> JoinRequest {
        signed(
            &org(HARBOR),
            &self.invite_key,
            Joiner {
                principal: challenge.principal.clone(),
                device: challenge.device.clone(),
                person_key: self.newcomer.person_key,
                device_key: self.newcomer.device_key,
                display_name: self.newcomer.display_name.clone(),
                device_kind: self.newcomer.device_kind.clone(),
                keystore_class: self.newcomer.keystore_class.clone(),
            },
        )
    }

    pub fn request(&self, challenge: &Challenge) -> RequestFrame {
        let certificate = device_certificate(
            &challenge.principal,
            &challenge.device,
            &self.newcomer,
            &format!("{} person", self.name),
        );
        RequestFrame {
            joiner: self.newcomer.clone(),
            device_certificate: certificate.signature,
            join_request: self.asks(challenge).signature,
        }
    }

    /// The command that shows what they committed to.
    pub fn reveal(&self) -> Command {
        Command::RevealJoin {
            random: self.random,
        }
    }
}

/// Harbor, founded and sealed by one person, whose people each have one
/// device with keys of their own.
pub struct Team {
    pub policy: Policy,
    pub host: MemoryHost,
    pub root: String,
    pub people: BTreeMap<String, (PrincipalId, DeviceId)>,
    /// Each inviting app's own record: the name of the invite's key, what
    /// the invite is for, and the random value drawn for the one join under
    /// it.
    pub invites: BTreeMap<InviteId, (String, RoleName, Option<Random>)>,
    made: u64,
}

impl Team {
    pub fn founded(root: &str) -> Self {
        Self::named(root, FoundingName::Team("Harbor".into()))
    }

    pub fn named(root: &str, name: FoundingName) -> Self {
        let policy = Policy::v1();
        let mut host = MemoryHost::empty(org(HARBOR)).with_keys(Arc::new(TestKeys::default()));
        let newcomer = newcomer(root, root);
        let founded = host
            .found(
                &policy,
                NOW,
                &Founding {
                    name,
                    root: newcomer.clone(),
                },
            )
            .expect("the organization is founded");
        let key = format!("{root} person");
        let seal = Command::Seal {
            certificate: Box::new(first_entry(&founded, &newcomer, &key)),
            device_certificate: Box::new(device_certificate(
                &founded.principal,
                &founded.device,
                &newcomer,
                &key,
            )),
        };
        let caller = on_device(&founded.principal, &founded.device, Attested::Present);
        assert_eq!(host.run(&policy, &caller, &seal), Ok(Reply::Done));
        Self {
            policy,
            host,
            root: root.to_string(),
            people: BTreeMap::from([(root.to_string(), (founded.principal, founded.device))]),
            invites: BTreeMap::new(),
            made: 0,
        }
    }

    /// Lets its people change as much at one moment as a test asks.
    pub fn without_hurry(&mut self) {
        let command = Command::SetLimit {
            limit: LimitKind::new("member.changes").expect("a limit"),
            place: LimitPlace::Organization,
            to: Some(Limit {
                max: 10_000,
                window_ms: Some(60_000),
            }),
        };
        let root = self.root.clone();
        assert_eq!(self.run(&root, &command), Ok(Reply::Done));
    }

    pub fn next(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    pub fn root_key(&self) -> PublicKey {
        TestKeys::public(&format!("{} person", self.root))
    }

    /// The membership log as the app of `name` reads and checks it, from its
    /// first entry.
    pub fn log_read_by(&self, name: &str) -> MembershipLog {
        self.membership_read_by(name).0
    }

    /// The log, and after it what the host keeps beside it.
    pub fn membership_read_by(&self, name: &str) -> (MembershipLog, Vec<LogEntry>) {
        let mut log = MembershipLog::read_by(self.departed(name).person_key, Seen::default());
        let mut superseded = Vec::new();
        loop {
            let query = Query::Members {
                after: log.head().seq,
                superseded_after: superseded.len() as u64,
                limit: 2,
            };
            let page = match self.ask(name, &query) {
                Ok(Answer::Members(page)) => page,
                other => panic!("{name} reads the log: {other:?}"),
            };
            let entries = page.entries.iter().map(|logged| &logged.entry);
            log.extend(
                &org(HARBOR),
                &self.root_key(),
                &TestKeys::default(),
                entries,
            )
            .expect("the host's log holds");
            superseded.extend(page.superseded.into_iter().map(|logged| logged.entry));
            if !page.more {
                // An app finds no fault with what an honest host kept.
                let read = log.clone().read_beside(
                    &org(HARBOR),
                    &self.root_key(),
                    &TestKeys::default(),
                    &superseded,
                );
                assert_eq!(read, BesideRead::All);
                return (log, superseded);
            }
        }
    }

    pub fn log(&self) -> MembershipLog {
        self.log_read_by(&self.root)
    }

    /// The next entry of the log, as `signer` signs it.
    pub fn next_entry(&self, signer: &str, change: Change) -> LogEntry {
        let head = self.host.head();
        entry(&format!("{signer} person"), head, change)
    }

    /// What `owner`'s app signs for an invite whose key goes by `key`.
    pub fn invitation(
        &self,
        owner: &str,
        key: &str,
        as_role: &str,
        to: &[&str],
    ) -> InviteStatement {
        self.sign_invitation(
            owner,
            Invitation {
                by: self.id(owner),
                key: TestKeys::public(key),
                role: role(as_role),
                conversations: to.iter().map(|id| conversation(id)).collect(),
                expires_at_ms: (NOW + DAY) as u64,
            },
        )
    }

    pub fn sign_invitation(&self, owner: &str, invitation: Invitation) -> InviteStatement {
        signed(&org(HARBOR), &format!("{owner} person"), invitation)
    }

    /// `owner` invites someone, who is returned as their app stands before
    /// it sends anything.
    pub fn invite_by(&mut self, owner: &str, name: &str, as_role: &str, to: &[&str]) -> Joining {
        let invite_key = format!("invite {}", self.next());
        let statement = self.invitation(owner, &invite_key, as_role, to);
        self.invited(owner, name, &invite_key, statement)
            .unwrap_or_else(|refusal| panic!("{name} is invited: {refusal:?}"))
    }

    /// Sends an invite's statement, and writes the invite down as the app
    /// that made it does.
    pub fn invited(
        &mut self,
        owner: &str,
        name: &str,
        invite_key: &str,
        statement: InviteStatement,
    ) -> Result<Joining, Refusal> {
        let as_role = statement.statement.role.clone();
        match self.run(owner, &Command::Invite { statement })? {
            Reply::Invited { invite } => {
                let record = (invite_key.to_string(), as_role, None);
                self.invites.insert(invite.clone(), record);
                Ok(Joining {
                    name: name.to_string(),
                    newcomer: newcomer(name, name),
                    invite,
                    invite_key: invite_key.to_string(),
                    random: random(self.made as u8),
                })
            }
            other => panic!("{name} is invited: {other:?}"),
        }
    }

    pub fn invite(&mut self, name: &str, as_role: &str, to: &[&str]) -> Joining {
        let root = self.root.clone();
        self.invite_by(&root, name, as_role, to)
    }

    pub fn send(&mut self, joining: &Joining, frame: &JoinerFrame) -> Result<HostFrame, Refusal> {
        self.send_at(joining, NOW, frame)
    }

    pub fn send_at(
        &mut self,
        joining: &Joining,
        now_ms: i64,
        frame: &JoinerFrame,
    ) -> Result<HostFrame, Refusal> {
        self.host.join(&self.policy, &joining.invite, now_ms, frame)
    }

    /// The host's answer to a first frame it takes.
    pub fn challenge(&mut self, joining: &Joining) -> Challenge {
        match self.send(joining, &joining.commit()) {
            Ok(HostFrame::Challenge(challenge)) => *challenge,
            other => panic!("{} is answered: {other:?}", joining.name),
        }
    }

    /// Sends the joiner's frames, after which they wait.
    pub fn ask_to_join(&mut self, joining: &Joining) -> Challenge {
        let challenge = self.challenge(joining);
        let request = JoinerFrame::Request(Box::new(joining.request(&challenge)));
        let joined = self.send(joining, &request);
        assert!(matches!(joined, Ok(HostFrame::Joined { .. })), "{joined:?}");
        let ids = (challenge.principal.clone(), challenge.device.clone());
        self.people.insert(joining.name.clone(), ids);
        challenge
    }

    /// Whoever waits to be confirmed under the invites of `owner`.
    pub fn waiting(&self, owner: &str) -> Vec<PendingJoin> {
        let query = Query::PendingJoins {
            after: None,
            limit: 100,
        };
        match self.ask(owner, &query) {
            Ok(Answer::PendingJoins(page)) => page.joins,
            other => panic!("{owner} reads who waits: {other:?}"),
        }
    }

    pub fn waiting_join(&self, owner: &str, name: &str) -> PendingJoin {
        let id = self.id(name);
        self.waiting(owner)
            .into_iter()
            .find(|join| join.request.statement.principal == id)
            .unwrap_or_else(|| panic!("{name} waits for {owner}"))
    }

    /// The certificate of the device `name` is on.
    pub fn device_certificate(&self, name: &str) -> DeviceCertificate {
        device_certificate(
            &self.id(name),
            &self.device(name),
            &newcomer(name, name),
            &format!("{name} person"),
        )
    }

    /// What `owner`'s app answers a join with: it checks that the join was
    /// made with its own invite, draws a random value and signs.
    pub fn answer(&mut self, owner: &str, name: &str) -> JoinAnswer {
        let pending = self.waiting_join(owner, name);
        let drawn = random((self.next() as u8).wrapping_add(100));
        let record = self.invites.get_mut(&pending.invite).expect("its own");
        record.2 = Some(drawn);
        let invite_key = TestKeys::public(&record.0);
        let mut keys = TestKeys::default();
        assert!(pending.request.holds_with(
            &pending.device_certificate,
            &org(HARBOR),
            &invite_key,
            &keys
        ));
        keys.make(&format!("{owner} device"));
        let join = CommittedJoin {
            invite_key: &invite_key,
            commitment: &pending.commitment,
            joiner: &pending.request.statement,
        };
        let device = self.device_certificate(owner);
        JoinAnswer::sign(&join, drawn, device, &org(HARBOR), &keys).expect("its own device")
    }

    pub fn answering(&mut self, owner: &str, name: &str) -> Command {
        let answer = self.answer(owner, name);
        Command::AnswerJoin {
            principal: self.id(name),
            answer: Box::new(answer),
        }
    }

    /// The two steps between the two apps, and the code both come to.
    pub fn meet(&mut self, owner: &str, joining: &Joining, challenge: &Challenge) -> JoinCode {
        let answering = self.answering(owner, &joining.name);
        assert_eq!(
            self.run_attested(owner, Attested::Signed, &answering),
            Ok(Reply::Done)
        );
        // The joiner takes an answer only to what they themselves asked.
        let hello = self.hello(&joining.name).expect("a pending device is told");
        let answer = hello.join.expect("a join that waits").answer;
        let asked = joining.asks(challenge);
        let committed = joining.keys().commitment();
        let organization = org(HARBOR);
        let keys = TestKeys::default();
        let inviter = challenge
            .introduction()
            .inviter(
                &organization,
                &self.root_key(),
                &TestKeys::public(&joining.invite_key),
                &keys,
            )
            .expect("an owner invited them");
        let join = CommittedJoin {
            invite_key: &TestKeys::public(&joining.invite_key),
            commitment: &committed,
            joiner: &asked.statement,
        };
        assert!(answer.holds(&join, inviter, &organization, &keys));
        assert_eq!(
            self.run_attested(&joining.name, Attested::No, &joining.reveal()),
            Ok(Reply::Done)
        );
        let theirs = JoinCode::of(
            &fingerprint(),
            &organization,
            &self.root_key(),
            &joining.keys(),
            &answer.random,
        );

        // The owner's app opens what the joiner committed to.
        let pending = self.waiting_join(owner, &joining.name);
        let (invite_key, _, drawn) = &self.invites[&pending.invite];
        let shown = JoinerKeys {
            invite_key: TestKeys::public(invite_key),
            person_key: pending.request.statement.person_key,
            device_key: pending.request.statement.device_key,
            random: pending.random.expect("the joiner showed it"),
        };
        assert_eq!(shown.commitment(), pending.commitment);
        let hers = JoinCode::of(
            &fingerprint(),
            &organization,
            &self.root_key(),
            &shown,
            &drawn.expect("she drew one"),
        );
        assert_eq!(hers, theirs);
        hers
    }

    /// What `owner`'s app certifies of someone who waits: what they asked
    /// with, and what its own invite says. Only the handle is the host's.
    pub fn member(&self, owner: &str, name: &str) -> Member {
        let pending = self.waiting_join(owner, name);
        let joiner = &pending.request.statement;
        Member {
            principal: joiner.principal.clone(),
            person_key: joiner.person_key,
            role: self.invites[&pending.invite].1.clone(),
            handle: pending.handle.clone(),
            display_name: joiner.display_name.clone(),
        }
    }

    pub fn certificate(&self, owner: &str, name: &str) -> LogEntry {
        let by = self.id(owner);
        let member = self.member(owner, name);
        self.next_entry(owner, Change::Member { by, member })
    }

    pub fn confirming(&self, owner: &str, name: &str) -> Command {
        Command::ConfirmMember {
            certificate: Box::new(self.certificate(owner, name)),
        }
    }

    /// Confirms someone who waits, and says where they could not be put.
    pub fn confirm(&mut self, owner: &str, name: &str) -> Vec<ResourceId> {
        let confirming = self.confirming(owner, name);
        match self.run(owner, &confirming) {
            Ok(Reply::Confirmed { left_out }) => left_out,
            other => panic!("{owner} confirms {name}: {other:?}"),
        }
    }

    /// Puts someone in the organization with `as_role` in it.
    pub fn add(&mut self, name: &str, as_role: &str) {
        self.add_to(name, as_role, &[]);
    }

    pub fn add_to(&mut self, name: &str, as_role: &str, to: &[&str]) {
        let root = self.root.clone();
        let joining = self.invite(name, as_role, to);
        let challenge = self.ask_to_join(&joining);
        self.meet(&root, &joining, &challenge);
        assert!(self.confirm(&root, name).is_empty());
    }

    /// Puts someone in the organization whose keystore is of another class.
    pub fn add_with_keystore(&mut self, name: &str, as_role: &str, class: &str) {
        let root = self.root.clone();
        let mut joining = self.invite(name, as_role, &[]);
        joining.newcomer.keystore_class = KeystoreClass::new(class).expect("a class");
        self.ask_to_join(&joining);
        assert!(self.confirm(&root, name).is_empty());
    }

    pub fn departed(&self, name: &str) -> Departed {
        Departed {
            principal: self.id(name),
            person_key: TestKeys::public(&format!("{name} person")),
            at_ms: NOW as u64,
        }
    }

    /// `owner`'s command that removes someone.
    pub fn removal(&self, owner: &str, name: &str) -> Command {
        let change = Change::Removal {
            by: self.id(owner),
            departed: self.departed(name),
        };
        Command::RemoveMember {
            statement: Box::new(self.next_entry(owner, change)),
        }
    }

    pub fn remove(&mut self, owner: &str, name: &str) {
        let removal = self.removal(owner, name);
        assert_eq!(self.run(owner, &removal), Ok(Reply::Done), "{name}");
    }

    /// The owner's command that turns away someone who waits.
    pub fn refusal(&self, name: &str) -> Command {
        Command::RefuseJoin {
            principal: self.id(name),
        }
    }

    /// Someone's command to leave.
    pub fn leaving(&self, name: &str) -> Command {
        let change = Change::Leave {
            departed: self.departed(name),
        };
        Command::LeaveOrganization {
            statement: Box::new(self.next_entry(name, change)),
        }
    }

    pub fn id(&self, name: &str) -> PrincipalId {
        self.people[name].0.clone()
    }

    pub fn device(&self, name: &str) -> DeviceId {
        self.people[name].1.clone()
    }

    pub fn standing(&self, name: &str) -> Option<Standing> {
        self.host
            .principal(&self.id(name))
            .map(|facts| facts.standing)
    }

    pub fn handle(&self, name: &str) -> String {
        use dure_team::host::HostFacts;
        let person = self.host.person_record(&self.id(name));
        person.expect("someone known").handle.to_string()
    }

    pub fn caller(&self, name: &str, attested: Attested) -> Caller {
        on_device(&self.id(name), &self.device(name), attested)
    }

    /// Runs a command of someone who is there.
    pub fn run(&mut self, name: &str, command: &Command) -> Result<Reply, Refusal> {
        self.run_attested(name, Attested::Present, command)
    }

    pub fn run_attested(
        &mut self,
        name: &str,
        attested: Attested,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        let caller = self.caller(name, attested);
        let command = self.sign(name, &caller, command);
        self.host.run(&self.policy, &caller, &command)
    }

    /// `command` as the app of `name` sends it, with what they write signed.
    fn sign(&self, name: &str, caller: &Caller, command: &Command) -> Command {
        let key = format!("{name} device");
        let organization = self.host.organization();
        sign(&self.host, organization, caller, &key, command.clone())
    }

    pub fn run_at(&mut self, name: &str, now_ms: i64, command: &Command) -> Result<Reply, Refusal> {
        let mut caller = self.caller(name, Attested::Present);
        caller.context.now_ms = now_ms;
        let command = self.sign(name, &caller, command);
        self.host.run(&self.policy, &caller, &command)
    }

    /// What a command would do, without doing it.
    pub fn decide(&self, name: &str, command: &Command) -> Result<Outcome, Refusal> {
        let caller = self.caller(name, Attested::Present);
        self.host.decide(&self.policy, &caller, command)
    }

    /// One page of what `name` is told after `cursor`, or, with none, where
    /// they start.
    pub fn watch(&self, name: &str, cursor: Option<Cursor>) -> Watched {
        let query = Query::Watch {
            cursor,
            limit: MAX_PAGE_ITEMS,
        };
        match self.ask(name, &query) {
            Ok(Answer::Watched(watched)) => watched,
            other => panic!("{name} watches: {other:?}"),
        }
    }

    pub fn ask(&self, name: &str, query: &Query) -> Result<Answer, Refusal> {
        self.ask_at(name, NOW, query)
    }

    pub fn ask_at(&self, name: &str, now_ms: i64, query: &Query) -> Result<Answer, Refusal> {
        let mut caller = self.caller(name, Attested::No);
        caller.context.now_ms = now_ms;
        self.host.ask(&self.policy, &caller, query)
    }

    pub fn hello(&self, name: &str) -> Result<Hello, Refusal> {
        match self.ask(name, &Query::Hello)? {
            Answer::Hello(hello) => Ok(*hello),
            other => panic!("{name} says hello: {other:?}"),
        }
    }

    pub fn client_id(&mut self) -> ClientId {
        ClientId::new(format!("c-{}", self.next())).expect("valid")
    }

    /// Makes a channel called `id` whose id is `id` too.
    pub fn channel(&mut self, creator: &str, id: &str, visibility: Visibility) {
        let command = Command::CreateChannel {
            name: id.to_string(),
            visibility,
            client_id: self.client_id(),
        };
        let caller = self.caller(creator, Attested::Present);
        self.host
            .run_naming(&self.policy, &caller, &command, &conversation(id))
            .expect("the channel is created");
    }

    pub fn post(&mut self, author: &str, id: &str, body: &str) -> Result<Reply, Refusal> {
        let command = Command::Post {
            conversation: conversation(id),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: self.client_id(),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        };
        self.run(author, &command)
    }

    /// The conversations someone lists.
    pub fn conversations(&self, name: &str) -> Vec<ResourceId> {
        let query = Query::Conversations {
            after: None,
            limit: 100,
        };
        match self.ask(name, &query) {
            Ok(Answer::Conversations { items, .. }) => items
                .into_iter()
                .map(|listed| listed.conversation.id)
                .collect(),
            other => panic!("{name} lists their conversations: {other:?}"),
        }
    }
}
