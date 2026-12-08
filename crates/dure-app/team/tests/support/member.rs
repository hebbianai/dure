//! People with keys, and a team organization they founded and joined the way
//! their apps do.

use std::collections::BTreeMap;
use std::rc::Rc;

use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Caller, Challenge, Command, Founded, Founding, HostFacts, HostFrame, JoinerFrame,
    ListedMember, Newcomer, Outcome, PendingJoin, Query, Refusal, Reply, Reveal,
};
use dure_team::id::{
    ClientId, DeviceId, DeviceKind, InviteId, KeystoreClass, OrgId, PrincipalId, ResourceId,
    RoleName,
};
use dure_team::identity::{
    Departed, Departure, DepartureKind, DeviceCertificate, Invitation, InviteStatement,
    JoinRequest, Joiner, JoinerKeys, Member, MemberCertificate, MemberDevice, PublicKey, Random,
    Signed, Statement,
};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy, PolicyFacts};
use dure_team::principal::Standing;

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

pub fn founding(name: &str, owner: Newcomer) -> Founding {
    Founding {
        name: name.to_string(),
        owner,
    }
}

/// Signs anything with the key that goes by `name`, as whoever holds it
/// would.
pub fn signed<T: Statement>(organization: &OrgId, name: &str, statement: T) -> Signed<T> {
    let mut keys = TestKeys::default();
    let key = keys.make(name);
    Signed::sign(statement, organization, &keys, &key).expect("a key that was just made")
}

/// The certificate an owner signs for themselves when they seal.
pub fn owner_certificate(founded: &Founded, owner: &Newcomer, key: &str) -> MemberCertificate {
    signed(
        &org(HARBOR),
        key,
        Member {
            principal: founded.principal.clone(),
            person_key: owner.person_key,
            role: role("organization.owner"),
            handle: founded.handle.clone(),
            display_name: owner.display_name.clone(),
            serial: 1,
        },
    )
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

/// Someone joining with an invite: what their app generated, and the key
/// that came in the link.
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
            invite: self.invite.clone(),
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

    /// The third frame, signed over the ids the host named.
    pub fn reveal(&self, challenge: &Challenge) -> Reveal {
        let request: JoinRequest = signed(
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
        );
        let certificate = device_certificate(
            &challenge.principal,
            &challenge.device,
            &self.newcomer,
            &format!("{} person", self.name),
        );
        Reveal {
            joiner: self.newcomer.clone(),
            random: self.random,
            device_certificate: certificate.signature,
            join_request: request.signature,
        }
    }
}

/// Harbor, founded and sealed by one person, whose people each have one
/// device with keys of their own.
pub struct Team {
    pub policy: Policy,
    pub host: MemoryHost,
    pub owner: String,
    pub people: BTreeMap<String, (PrincipalId, DeviceId)>,
    /// The owner's app's own record of what it invited people to be.
    invited: BTreeMap<InviteId, RoleName>,
    made: u64,
}

impl Team {
    pub fn founded(owner: &str) -> Self {
        let policy = Policy::v1();
        let mut host = MemoryHost::empty(org(HARBOR)).with_keys(Rc::new(TestKeys::default()));
        let mina = newcomer(owner, owner);
        let founded = host
            .found(&policy, NOW, &founding("Harbor", mina.clone()))
            .expect("the organization is founded");
        let key = format!("{owner} person");
        let seal = Command::Seal {
            owner_certificate: Box::new(owner_certificate(&founded, &mina, &key)),
            device_certificate: Box::new(device_certificate(
                &founded.principal,
                &founded.device,
                &mina,
                &key,
            )),
        };
        let caller = on_device(&founded.principal, &founded.device, Attested::Present);
        assert_eq!(host.run(&policy, &caller, &seal), Ok(Reply::Done));
        Self {
            policy,
            host,
            owner: owner.to_string(),
            people: BTreeMap::from([(owner.to_string(), (founded.principal, founded.device))]),
            invited: BTreeMap::new(),
            made: 0,
        }
    }

    fn next(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    pub fn owner_key(&self) -> PublicKey {
        TestKeys::public(&format!("{} person", self.owner))
    }

    /// What the owner's app signs for an invite whose key goes by `key`.
    pub fn invitation(&self, key: &str, as_role: &str, to: &[&str]) -> InviteStatement {
        self.signed_by_owner(Invitation {
            key: TestKeys::public(key),
            role: role(as_role),
            conversations: to.iter().map(|id| conversation(id)).collect(),
            expires_at_ms: (NOW + DAY) as u64,
        })
    }

    pub fn signed_by_owner<T: Statement>(&self, statement: T) -> Signed<T> {
        signed(&org(HARBOR), &format!("{} person", self.owner), statement)
    }

    /// Invites someone, and returns them as their app stands before it
    /// sends anything.
    pub fn invite(&mut self, name: &str, as_role: &str, to: &[&str]) -> Joining {
        let invite_key = format!("invite {}", self.next());
        let statement = self.invitation(&invite_key, as_role, to);
        let owner = self.owner.clone();
        match self.run(&owner, &Command::Invite { statement }) {
            Ok(Reply::Invited { invite }) => {
                self.invited.insert(invite.clone(), role(as_role));
                Joining {
                    name: name.to_string(),
                    newcomer: newcomer(name, name),
                    invite,
                    invite_key,
                    random: random(self.made as u8),
                }
            }
            other => panic!("{name} is invited: {other:?}"),
        }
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

    /// Sends all the frames of a join, after which the joiner waits.
    pub fn join(&mut self, joining: &Joining) -> Challenge {
        let challenge = self.challenge(joining);
        let reveal = JoinerFrame::Reveal(Box::new(joining.reveal(&challenge)));
        let joined = self.send(joining, &reveal);
        assert!(matches!(joined, Ok(HostFrame::Joined { .. })), "{joined:?}");
        let ids = (challenge.principal.clone(), challenge.device.clone());
        self.people.insert(joining.name.clone(), ids);
        challenge
    }

    /// Whoever waits to be confirmed, as the owner's app reads them.
    pub fn waiting(&self) -> Vec<PendingJoin> {
        let query = Query::PendingJoins {
            after: None,
            limit: 100,
        };
        match self.ask(&self.owner, &query) {
            Ok(Answer::PendingJoins(page)) => page.joins,
            other => panic!("the owner reads who waits: {other:?}"),
        }
    }

    /// The certificate the owner's app signs for someone who waits.
    pub fn certificate(&self, name: &str) -> MemberCertificate {
        let id = self.id(name);
        let pending = self
            .waiting()
            .into_iter()
            .find(|join| join.request.statement.principal == id)
            .unwrap_or_else(|| panic!("{name} waits"));
        // What her app wrote down of the invite says what they become.
        let as_role = self.invited[&pending.invite].clone();
        self.signed_by_owner(pending.member(as_role))
    }

    pub fn confirm(&mut self, name: &str) -> Result<Reply, Refusal> {
        let certificate = Box::new(self.certificate(name));
        let owner = self.owner.clone();
        self.run(&owner, &Command::ConfirmMember { certificate })
    }

    /// Puts someone in the organization with `as_role` in it.
    pub fn add(&mut self, name: &str, as_role: &str) {
        self.add_to(name, as_role, &[]);
    }

    pub fn add_to(&mut self, name: &str, as_role: &str, to: &[&str]) {
        let joining = self.invite(name, as_role, to);
        self.join(&joining);
        assert_eq!(self.confirm(name), Ok(Reply::Done));
    }

    /// Puts someone in the organization whose keystore is of another class.
    pub fn add_with_keystore(&mut self, name: &str, as_role: &str, class: &str) {
        let mut joining = self.invite(name, as_role, &[]);
        joining.newcomer.keystore_class = KeystoreClass::new(class).expect("a class");
        self.join(&joining);
        assert_eq!(self.confirm(name), Ok(Reply::Done));
    }

    /// The proof that someone is gone, signed with the key that goes by
    /// `key`.
    pub fn departure(&self, kind: DepartureKind, name: &str, key: &str) -> Departure {
        signed(
            &org(HARBOR),
            key,
            Departed {
                kind,
                principal: self.id(name),
                person_key: TestKeys::public(&format!("{name} person")),
                at_ms: NOW as u64,
            },
        )
    }

    /// The owner's command that removes someone.
    pub fn removal(&self, name: &str) -> Command {
        let key = format!("{} person", self.owner);
        Command::RemoveMember {
            statement: self.departure(DepartureKind::Removal, name, &key),
        }
    }

    /// The owner's command that turns away someone who waits.
    pub fn refusal(&self, name: &str) -> Command {
        Command::RefuseJoin {
            principal: self.id(name),
        }
    }

    /// Someone's command to leave.
    pub fn leaving(&self, name: &str) -> Command {
        let key = format!("{name} person");
        Command::LeaveOrganization {
            statement: self.departure(DepartureKind::Leave, name, &key),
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
        let person = self.host.person(&self.id(name)).expect("someone known");
        person.handle.to_string()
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
        self.host.run(&self.policy, &caller, command)
    }

    pub fn run_at(&mut self, name: &str, now_ms: i64, command: &Command) -> Result<Reply, Refusal> {
        let mut caller = self.caller(name, Attested::Present);
        caller.context.now_ms = now_ms;
        self.host.run(&self.policy, &caller, command)
    }

    /// What a command would do, without doing it.
    pub fn decide(&self, name: &str, command: &Command) -> Result<Outcome, Refusal> {
        let caller = self.caller(name, Attested::Present);
        self.host.decide(&self.policy, &caller, command)
    }

    pub fn ask(&self, name: &str, query: &Query) -> Result<Answer, Refusal> {
        let caller = self.caller(name, Attested::No);
        self.host.ask(&self.policy, &caller, query)
    }

    /// The members as someone reads them.
    pub fn members(&self, name: &str) -> Vec<ListedMember> {
        let everyone = Query::Members {
            after: None,
            limit: 100,
        };
        match self.ask(name, &everyone) {
            Ok(Answer::Members(page)) => page.members,
            other => panic!("{name} reads the members: {other:?}"),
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
