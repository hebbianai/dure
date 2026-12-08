//! People with keys, for what only someone with a device of their own does:
//! making an organization, joining one and leaving it.

use std::collections::BTreeMap;

use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Caller, Change, Command, Founding, Member, NewDevice, Newcomer, Outcome, Query,
    Refusal, Reply,
};
use dure_team::id::{
    ClientId, DeviceId, DeviceKind, Handle, KeystoreClass, PrincipalId, PrincipalKind, RelationId,
    ResourceId, ResourceKind, RoleName,
};
use dure_team::identity::PublicKey;
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Condition, Context, Policy, PolicyFacts, RelationRow, Subject};
use dure_team::principal::{Device, Person, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};

use super::world::{HARBOR, NOW, conversation, org, principal};

/// A key of its own for each `name`. Nothing here signs with it.
pub fn key(name: &str) -> PublicKey {
    let mut bytes = [0; 32];
    for (index, byte) in name.bytes().enumerate() {
        bytes[index % 32] ^= byte.rotate_left((index / 32) as u32);
    }
    PublicKey::new(bytes)
}

pub fn handle(name: &str) -> Handle {
    Handle::new(name).expect("a handle")
}

/// Someone on a desktop app whose keystore binds its keys.
pub fn newcomer(name: &str, display_name: &str) -> Newcomer {
    Newcomer {
        handle: handle(name),
        display_name: display_name.to_string(),
        key: key(&format!("{name} person")),
        device: NewDevice {
            key: key(&format!("{name} device")),
            kind: DeviceKind::new(DeviceKind::DESKTOP).expect("valid"),
            keystore: KeystoreClass::new(KeystoreClass::OS_BOUND).expect("valid"),
        },
    }
}

pub fn founding(name: &str, owner: Newcomer) -> Founding {
    Founding {
        name: name.to_string(),
        owner,
    }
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

/// A team organization founded by one person, whose people each have one
/// device with keys of their own.
pub struct Team {
    pub policy: Policy,
    pub host: MemoryHost,
    people: BTreeMap<String, (PrincipalId, DeviceId)>,
    clients: u64,
}

impl Team {
    pub fn founded(owner: &str) -> Self {
        let policy = Policy::v1();
        let mut host = MemoryHost::empty(org(HARBOR));
        let context = Context {
            now_ms: NOW,
            attested: Attested::Present,
        };
        let founded = host
            .found(
                &policy,
                &context,
                &founding("Harbor", newcomer(owner, owner)),
            )
            .expect("the organization is founded");
        let people = BTreeMap::from([(owner.to_string(), (founded.owner, founded.device))]);
        Self {
            policy,
            host,
            people,
            clients: 0,
        }
    }

    /// Puts someone in the organization with `role` in it.
    pub fn add(&mut self, name: &str, role: &str) {
        let device = newcomer(name, name).device;
        self.add_on(name, role, device.kind, device.keystore);
    }

    /// Puts someone in the organization on a device of another sort.
    pub fn add_on(&mut self, name: &str, role: &str, kind: DeviceKind, keystore: KeystoreClass) {
        let newcomer = newcomer(name, name);
        let id = principal(&format!("prn-{name}"));
        let device = DeviceId::new(format!("mdev-{name}")).expect("valid");
        self.host.apply(vec![
            Change::AddPerson {
                facts: PrincipalFacts {
                    scope: Scope::Organization(org(HARBOR)),
                    kind: PrincipalKind::new("person").expect("valid"),
                    standing: Standing::Active,
                    owner: None,
                    expires_at_ms: None,
                },
                person: Person {
                    id: id.clone(),
                    handle: newcomer.handle,
                    display_name: newcomer.display_name,
                    key: newcomer.key,
                },
            },
            Change::AddDevice(Device {
                id: device.clone(),
                principal: id.clone(),
                key: newcomer.device.key,
                kind,
                keystore,
                standing: Standing::Active,
                added_at_ms: NOW,
            }),
        ]);
        self.people.insert(name.to_string(), (id, device));
        self.give(name, role);
    }

    /// Gives someone another role in the organization, for what no command
    /// does yet.
    pub fn give(&mut self, name: &str, role: &str) {
        let organization = org(HARBOR);
        let row = RelationRow {
            id: RelationId::new(format!("r-{name}-{role}")).expect("valid"),
            subject: Subject::Principal { id: self.id(name) },
            role: RoleName::new(role).expect("valid"),
            object: ResourceRef::new(
                Scope::Organization(organization.clone()),
                ResourceKind::new("organization").expect("valid"),
                ResourceId::of_organization(&organization),
            ),
            condition: Condition::default(),
        };
        self.host.policy_facts().add_row(row);
    }

    pub fn id(&self, name: &str) -> PrincipalId {
        self.people[name].0.clone()
    }

    pub fn device(&self, name: &str) -> DeviceId {
        self.people[name].1.clone()
    }

    pub fn standing(&self, name: &str) -> Standing {
        self.host
            .principal(&self.id(name))
            .expect("a person of the team")
            .standing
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

    /// What a command would do, without doing it.
    pub fn decide(&self, name: &str, command: &Command) -> Result<Outcome, Refusal> {
        self.decide_attested(name, Attested::Present, command)
    }

    pub fn decide_attested(
        &self,
        name: &str,
        attested: Attested,
        command: &Command,
    ) -> Result<Outcome, Refusal> {
        let caller = self.caller(name, attested);
        self.host.decide(&self.policy, &caller, command)
    }

    pub fn ask(&self, name: &str, query: &Query) -> Result<Answer, Refusal> {
        let caller = self.caller(name, Attested::No);
        self.host.ask(&self.policy, &caller, query)
    }

    /// The directory as someone reads it.
    pub fn people(&self, name: &str) -> Vec<Member> {
        let everyone = Query::People {
            after: None,
            limit: 100,
        };
        match self.ask(name, &everyone) {
            Ok(Answer::People(page)) => page.people,
            other => panic!("{name} reads the directory: {other:?}"),
        }
    }

    fn client_id(&mut self) -> ClientId {
        self.clients += 1;
        ClientId::new(format!("c-{}", self.clients)).expect("valid")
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

    pub fn post(&mut self, author: &str, id: &str, body: &str) {
        let command = Command::Post {
            conversation: conversation(id),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: self.client_id(),
        };
        self.run(author, &command).expect("posted");
    }
}
