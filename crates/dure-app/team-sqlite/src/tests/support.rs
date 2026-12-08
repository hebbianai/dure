//! Harbor, held twice: by the in-memory host, which is the contract, and by
//! this store.

use std::sync::{Arc, Mutex};

use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Caller, Change, Command, HostFacts, Query, Refusal, Reply, Route, Served,
};
use dure_team::id::KeystoreClass;
use dure_team::id::{
    ClientId, DeviceId, OrgId, PrincipalId, PrincipalKind, RelationId, ResourceId, ResourceKind,
    RoleName,
};
use dure_team::memory::{Ids, MemoryHost, NoKeys, PlainCursors};
use dure_team::policy::{Attested, Condition, Context, Policy, RelationRow, SetRef, Subject};
use dure_team::principal::{
    DeviceFacts, OrganizationFacts, OrganizationKind, PrincipalFacts, Standing,
};
use dure_team::resource::{ResourceRef, Scope};
use rusqlite::params;
use tempfile::TempDir;

use crate::error::StoreError;
use crate::row;
use crate::store::{Organization, Ports, TeamStore};

pub(super) const HARBOR: &str = "org-harbor";
pub(super) const NOW: i64 = 1_700_000_000_000;

/// When the one who is here for a while, and one of the devices, stop
/// counting.
const EVE_UNTIL: i64 = NOW + 3_000_000;
pub(super) const DEVICE_UNTIL: i64 = NOW + 2_000_000;

/// Someone in Harbor: in what standing and until when, whose, and as what.
struct Someone {
    id: &'static str,
    standing: Standing,
    until_ms: Option<i64>,
    /// The person an agent belongs to.
    owner: Option<&'static str>,
    roles: &'static [&'static str],
}

const fn person(id: &'static str, standing: Standing, roles: &'static [&'static str]) -> Someone {
    Someone {
        id,
        standing,
        until_ms: None,
        owner: None,
        roles,
    }
}

const EVERYONE: &[Someone] = &[
    person(
        "prn-mina",
        Standing::Active,
        &["organization.owner", "organization.member"],
    ),
    person("prn-theo", Standing::Active, &["organization.member"]),
    person("prn-zoe", Standing::Active, &["organization.member"]),
    person("prn-vera", Standing::Active, &["organization.viewer"]),
    person("prn-pat", Standing::Pending, &["organization.member"]),
    person("prn-rex", Standing::Removed, &["organization.member"]),
    Someone {
        until_ms: Some(EVE_UNTIL),
        ..person("prn-eve", Standing::Active, &["organization.member"])
    },
    Someone {
        owner: Some("prn-theo"),
        ..person("prn-bot", Standing::Active, &[])
    },
];

impl Someone {
    fn facts(&self) -> PrincipalFacts {
        let kind = match self.owner {
            Some(_) => PrincipalKind::AGENT,
            None => PrincipalKind::PERSON,
        };
        PrincipalFacts {
            scope: Scope::Organization(org(HARBOR)),
            kind: PrincipalKind::new(kind).expect("a kind"),
            standing: self.standing,
            owner: self.owner.map(principal),
            expires_at_ms: self.until_ms,
        }
    }
}

/// The devices of people in Harbor, in what standing, and until when. Each
/// person has one of their own, so that no test passes by what a caller
/// claims: only a device that is on record proves anything.
const DEVICES: &[(&str, &str, Standing, Option<i64>)] = &[
    ("dev-mina", "prn-mina", Standing::Active, None),
    ("dev-theo", "prn-theo", Standing::Active, None),
    ("dev-theo-2", "prn-theo", Standing::Active, None),
    ("dev-theo-1", "prn-theo", Standing::Pending, None),
    ("dev-zoe", "prn-zoe", Standing::Active, Some(DEVICE_UNTIL)),
    ("dev-zoe-old", "prn-zoe", Standing::Removed, None),
    ("dev-vera", "prn-vera", Standing::Active, None),
    ("dev-pat", "prn-pat", Standing::Pending, None),
    ("dev-rex", "prn-rex", Standing::Removed, None),
    ("dev-eve", "prn-eve", Standing::Active, None),
];

pub(super) fn org(id: &str) -> OrgId {
    OrgId::new(id).expect("an organization id")
}

pub(super) fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).expect("a principal id")
}

pub(super) fn resource(kind: &str, id: &str) -> ResourceRef {
    ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new(kind).expect("a kind"),
        ResourceId::new(id).expect("a resource id"),
    )
}

/// Everyone in Harbor, and one who is not.
pub(super) fn people() -> Vec<PrincipalId> {
    EVERYONE
        .iter()
        .map(|someone| principal(someone.id))
        .chain([principal("prn-nobody")])
        .collect()
}

pub(super) fn devices() -> Vec<DeviceId> {
    DEVICES
        .iter()
        .map(|(id, ..)| DeviceId::new(*id).expect("a device id"))
        .chain([DeviceId::new("dev-none").expect("a device id")])
        .collect()
}

/// The device a person calls from: the first of theirs on record, in the
/// standing they have. Someone with none calls from no device, and so
/// proves nothing.
pub(super) fn device_of(person: &PrincipalId) -> Option<DeviceId> {
    let (id, ..) = DEVICES.iter().find(|(_, of, ..)| *of == person.as_str())?;
    Some(DeviceId::new(*id).expect("a device id"))
}

/// A person's caller on their own device, which says they are there.
pub(super) fn caller(person: &str, now_ms: i64) -> Caller {
    Caller {
        principal: principal(person),
        device: device_of(&principal(person)),
        home: None,
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::Signed,
        },
    }
}

pub(super) fn row(id: &str, subject: Subject, role: &str, object: ResourceRef) -> RelationRow {
    RelationRow {
        id: RelationId::new(id).expect("a relation id"),
        subject,
        role: RoleName::new(role).expect("a role"),
        object,
        condition: Condition::default(),
    }
}

pub(super) fn person_row(id: &str, person: &str, role: &str, object: ResourceRef) -> RelationRow {
    let subject = Subject::Principal {
        id: principal(person),
    };
    row(id, subject, role, object)
}

pub(super) fn set_row(id: &str, of: &str, role: &str, object: ResourceRef) -> RelationRow {
    let subject = Subject::Set(SetRef {
        object: resource("organization", HARBOR),
        role: RoleName::new(of).expect("a role"),
    });
    row(id, subject, role, object)
}

/// One client id for one text, whatever is in it.
fn client(of: &str, text: &str) -> ClientId {
    let letters = text.chars().filter(char::is_ascii_alphanumeric);
    let start: String = letters.take(40).collect();
    ClientId::new(format!("{of}-{}-{start}", text.len())).expect("a client id")
}

/// Makes an open channel.
pub(super) fn channel(name: &str) -> Command {
    Command::CreateChannel {
        name: name.to_string(),
        visibility: Visibility::Open,
        client_id: client("channel", name),
    }
}

/// Posts `body`, once however often it is sent.
pub(super) fn post(conversation: &ResourceId, thread: Option<u64>, body: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client("post", body),
    }
}

/// Ports that tell nobody, check no signature, and route as the in-memory
/// host does, so that both answer alike.
pub(super) fn quiet_ports() -> Ports {
    Ports {
        stored: Box::new(|_| {}),
        keys: Box::new(NoKeys),
        cursors: Box::new(PlainCursors),
        route: Route {
            server_id: "team-hub".to_string(),
            relay: "relay.example:443".to_string(),
        },
    }
}

/// Whoever runs Harbor, and what they were told was stored.
#[derive(Clone, Default)]
pub(super) struct Runner {
    told: Arc<Mutex<Vec<Change>>>,
}

impl Runner {
    pub(super) fn ports(&self) -> Ports {
        let told = self.told.clone();
        Ports {
            stored: Box::new(move |stored| {
                let told = &mut told.lock().expect("no test fails here");
                told.extend(stored.changes);
            }),
            ..quiet_ports()
        }
    }

    /// What was stored since this was last asked.
    pub(super) fn told(&self) -> Vec<Change> {
        std::mem::take(&mut self.told.lock().expect("no test fails here"))
    }
}

/// Harbor in one file, with its people.
pub(super) async fn harbor(directory: &TempDir) -> TeamStore {
    harbor_run_by(directory, &Runner::default()).await
}

pub(super) async fn harbor_run_by(directory: &TempDir, runner: &Runner) -> TeamStore {
    let facts = OrganizationFacts {
        kind: OrganizationKind::Team,
        person: None,
    };
    let store = TeamStore::create(directory.path(), org(HARBOR), facts, runner.ports())
        .await
        .expect("Harbor is created");
    in_a_hurry(&store).await;
    store.with(|harbor| seed(&harbor.connection)).await;
    stored(&store, founding()).await.expect("the first rows");
    store
}

/// Has a store count its ids. Each copy of `ids` goes on from the same
/// count.
fn count_with(ids: &Ids) -> impl FnOnce(&mut Organization) + Send + use<> {
    let ids = Box::new(ids.clone());
    move |harbor| harbor.ids = ids
}

/// Lets a test that stores thousands of things not wait for the disk.
async fn in_a_hurry(store: &TeamStore) {
    let set = |harbor: &mut Organization| {
        let connection = &harbor.connection;
        connection.pragma_update(None, "synchronous", "OFF")
    };
    store.with(set).await.expect("a pragma");
}

/// The people and devices no change writes yet, straight into the tables.
fn seed(connection: &rusqlite::Connection) {
    for someone in EVERYONE {
        let insert = "INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
                      VALUES (?1, ?2, ?3, ?4, ?5)";
        let facts = someone.facts();
        let standing = row::name(&facts.standing).expect("a name");
        let owner = facts.owner.as_ref().map(PrincipalId::as_str);
        let values = params![
            someone.id,
            facts.kind.as_str(),
            standing,
            owner,
            facts.expires_at_ms
        ];
        connection.execute(insert, values).expect("someone");
    }
    for (id, of, standing, until_ms) in DEVICES {
        let insert = "INSERT INTO device (id, principal, standing, expires_at_ms, keystore)
                      VALUES (?1, ?2, ?3, ?4, ?5)";
        let standing = row::name(standing).expect("a name");
        let values = params![id, of, standing, until_ms, KeystoreClass::OS_BOUND];
        connection.execute(insert, values).expect("a device");
    }
}

/// What each person is in the organization.
fn founding() -> Vec<Change> {
    EVERYONE
        .iter()
        .flat_map(|someone| someone.roles.iter().map(move |role| (someone.id, role)))
        .map(|(person, role)| {
            let on = resource("organization", HARBOR);
            Change::AddRelation(person_row(&format!("r-{person}-{role}"), person, role, on))
        })
        .collect()
}

/// Stores changes no command makes.
pub(super) async fn stored(store: &TeamStore, changes: Vec<Change>) -> Result<(), StoreError> {
    let written = store.serve(move |_, _| Served {
        answer: Ok(()),
        changes,
        effects: Vec::new(),
    });
    written
        .await
        .map(|answer| answer.expect("not asked of the rules"))
}

/// Looks at the store through the core's own lookups.
pub(super) async fn look<T: Send + 'static>(
    store: &TeamStore,
    at: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
) -> Result<T, StoreError> {
    let seen = store.serve(move |host, _| Served {
        answer: Ok(at(host.facts)),
        changes: Vec::new(),
        effects: Vec::new(),
    });
    Ok(seen.await?.expect("not asked of the rules"))
}

/// Both hosts. Everything asked of one is asked of the other, and they
/// answer alike.
pub(super) struct Both {
    pub(super) policy: Policy,
    pub(super) memory: MemoryHost,
    pub(super) store: TeamStore,
    pub(super) directory: TempDir,
    runner: Runner,
    ids: Ids,
    alerted: usize,
}

impl Both {
    pub(super) async fn harbor() -> Self {
        let directory = tempfile::tempdir().expect("a directory");
        let runner = Runner::default();
        let store = harbor_run_by(&directory, &runner).await;
        runner.told();
        // Both count their ids alike, so that what they make can be
        // compared.
        let ids = Ids::default();
        store.with(count_with(&ids)).await;
        let organization = OrganizationFacts {
            kind: OrganizationKind::Team,
            person: None,
        };
        let mut memory = MemoryHost::new(org(HARBOR), organization);
        for someone in EVERYONE {
            let policy = memory.policy_facts();
            policy.add_principal(principal(someone.id), someone.facts());
        }
        for (id, of, standing, until_ms) in DEVICES {
            let facts = DeviceFacts {
                principal: principal(of),
                standing: *standing,
                expires_at_ms: *until_ms,
                keystore: KeystoreClass::new(KeystoreClass::OS_BOUND).expect("a class"),
            };
            let id = DeviceId::new(*id).expect("a device id");
            memory.policy_facts().add_device(id, facts);
        }
        memory.apply(founding());
        Self {
            policy: Policy::v1(),
            memory,
            store,
            directory,
            runner,
            ids,
            alerted: 0,
        }
    }

    /// Stores changes no command makes, in both.
    pub(super) async fn apply(&mut self, changes: Vec<Change>) {
        self.memory.apply(changes.clone());
        stored(&self.store, changes).await.expect("stored");
        self.runner.told();
    }

    pub(super) async fn run(
        &mut self,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        let expected = self.memory.run(&self.policy, caller, command);
        let answer = self
            .store
            .run(caller.clone(), command.clone())
            .await
            .unwrap_or_else(|error| panic!("{command:?} by {caller:?}: {error}"));
        assert_eq!(answer, expected, "{command:?} by {caller:?}");
        // Whoever sends alerts is told of each.
        let told = self.runner.told().into_iter();
        let raised: Vec<_> = told
            .filter_map(|change| match change {
                Change::Alert(alert) => Some(alert),
                _ => None,
            })
            .collect();
        let expected_alerts = &self.memory.alerts()[self.alerted..];
        assert_eq!(raised, expected_alerts, "{command:?} by {caller:?}");
        self.alerted = self.memory.alerts().len();
        expected
    }

    pub(super) async fn ask(&self, caller: &Caller, query: &Query) -> Result<Answer, Refusal> {
        let expected = self.memory.ask(&self.policy, caller, query);
        let answer = self
            .store
            .ask(caller.clone(), query.clone())
            .await
            .unwrap_or_else(|error| panic!("{query:?} by {caller:?}: {error}"));
        assert_eq!(answer, expected, "{query:?} by {caller:?}");
        expected
    }

    /// Makes the open channel `general` as Mina.
    pub(super) async fn general(&mut self) -> ResourceId {
        let made = self
            .run(&caller("prn-mina", NOW), &channel("general"))
            .await;
        match made {
            Ok(Reply::Conversation { id }) => id,
            other => panic!("general is made: {other:?}"),
        }
    }

    /// Posts as `person`, who is in the conversation.
    pub(super) async fn post(
        &mut self,
        person: &str,
        conversation: &ResourceId,
        thread: Option<u64>,
        body: &str,
    ) {
        let post = post(conversation, thread, body);
        let posted = self.run(&caller(person, NOW), &post).await;
        posted.expect("posted");
    }

    /// Closes the file and opens it again.
    pub(super) async fn reopen(&mut self) {
        self.store.clone().close().await.expect("closed");
        let ports = self.runner.ports();
        self.store = TeamStore::open(self.directory.path(), org(HARBOR), ports)
            .await
            .expect("opened again");
        in_a_hurry(&self.store).await;
        self.store.with(count_with(&self.ids)).await;
    }
}
