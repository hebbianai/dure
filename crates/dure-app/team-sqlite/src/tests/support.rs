//! Harbor, held twice: by the in-memory host, which is the contract, and by
//! this store.

use std::sync::{Arc, Mutex, MutexGuard};

use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Caller, Change, Command, HostFacts, IdSource, Query, Refusal, Reply, Served,
};
use dure_team::id::{
    AttachmentId, ClientId, DeliveryId, DeviceId, OrgId, PrincipalId, PrincipalKind, RelationId,
    ResourceId, ResourceKind, RoleName,
};
use dure_team::memory::{Ids, MemoryHost};
use dure_team::policy::{Condition, Context, Policy, RelationRow, SetRef, Subject};
use dure_team::principal::{
    DeviceFacts, OrganizationFacts, OrganizationKind, PrincipalFacts, Standing,
};
use dure_team::resource::{ResourceRef, Scope};
use rusqlite::params;
use tempfile::TempDir;

use crate::error::StoreError;
use crate::row;
use crate::store::{Organization, TeamStore};

pub(super) const HARBOR: &str = "org-harbor";
pub(super) const NOW: i64 = 1_700_000_000_000;

/// Who is in Harbor, in what standing, and as what.
const PEOPLE: &[(&str, Standing, &[&str])] = &[
    (
        "prn-mina",
        Standing::Active,
        &["organization.owner", "organization.member"],
    ),
    ("prn-theo", Standing::Active, &["organization.member"]),
    ("prn-zoe", Standing::Active, &["organization.member"]),
    ("prn-vera", Standing::Active, &["organization.viewer"]),
    ("prn-pat", Standing::Pending, &["organization.member"]),
    ("prn-rex", Standing::Removed, &["organization.member"]),
];
const DEVICES: &[(&str, &str, Standing)] = &[
    ("dev-mina", "prn-mina", Standing::Active),
    ("dev-theo", "prn-theo", Standing::Active),
    ("dev-zoe-old", "prn-zoe", Standing::Removed),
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
    PEOPLE
        .iter()
        .map(|(id, ..)| principal(id))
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

pub(super) fn caller(person: &str, now_ms: i64) -> Caller {
    Caller {
        principal: principal(person),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms,
            attested: true,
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

fn client(of: &str, named: &str) -> ClientId {
    ClientId::new(format!("{of}-{}", named.replace(' ', "-"))).expect("a client id")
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

/// Ids that go on counting when the store they are for is opened again.
#[derive(Clone, Default)]
pub(super) struct SharedIds(Arc<Mutex<Ids>>);

impl SharedIds {
    fn ids(&self) -> MutexGuard<'_, Ids> {
        self.0.lock().expect("no id was half made")
    }
}

impl IdSource for SharedIds {
    fn relation(&mut self) -> RelationId {
        self.ids().relation()
    }

    fn conversation(&mut self) -> ResourceId {
        self.ids().conversation()
    }

    fn principal(&mut self) -> PrincipalId {
        self.ids().principal()
    }

    fn message(&mut self) -> ResourceId {
        self.ids().message()
    }

    fn delivery(&mut self) -> DeliveryId {
        self.ids().delivery()
    }

    fn attachment(&mut self) -> AttachmentId {
        self.ids().attachment()
    }
}

/// Harbor in one file, with its people.
pub(super) async fn harbor(directory: &TempDir) -> TeamStore {
    harbor_with(directory, SharedIds::default()).await
}

async fn harbor_with(directory: &TempDir, ids: SharedIds) -> TeamStore {
    let facts = OrganizationFacts {
        kind: OrganizationKind::Team,
        person: None,
    };
    let store = TeamStore::create(directory.path(), org(HARBOR), facts, Box::new(ids))
        .await
        .expect("Harbor is created");
    in_a_hurry(&store).await;
    store.with(|harbor| seed(&harbor.connection)).await;
    stored(&store, founding()).await.expect("the first rows");
    store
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
    for (id, standing, _) in PEOPLE {
        let insert = "INSERT INTO principal (id, kind, standing) VALUES (?1, 'person', ?2)";
        let standing = row::name(standing).expect("a name");
        connection
            .execute(insert, params![id, standing])
            .expect("a person");
    }
    for (id, of, standing) in DEVICES {
        let insert = "INSERT INTO device (id, principal, standing) VALUES (?1, ?2, ?3)";
        let standing = row::name(standing).expect("a name");
        connection
            .execute(insert, params![id, of, standing])
            .expect("a device");
    }
}

/// What each person is in the organization.
fn founding() -> Vec<Change> {
    PEOPLE
        .iter()
        .flat_map(|(person, _, roles)| roles.iter().map(move |role| (person, role)))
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
    });
    written.await.map(|_| ())
}

/// Looks at the store through the core's own lookups.
pub(super) async fn look<T: Send + 'static>(
    store: &TeamStore,
    at: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
) -> Result<T, StoreError> {
    let served = store
        .serve(move |host, _| Served {
            answer: Ok(at(host.facts)),
            changes: Vec::new(),
        })
        .await?;
    Ok(served.answer.expect("looking is not refused"))
}

/// Both hosts. Everything asked of one is asked of the other, and they
/// answer alike.
pub(super) struct Both {
    pub(super) policy: Policy,
    pub(super) memory: MemoryHost,
    pub(super) store: TeamStore,
    pub(super) directory: TempDir,
    ids: SharedIds,
    alerted: usize,
}

impl Both {
    pub(super) async fn harbor() -> Self {
        let directory = tempfile::tempdir().expect("a directory");
        let ids = SharedIds::default();
        let store = harbor_with(&directory, ids.clone()).await;
        let organization = OrganizationFacts {
            kind: OrganizationKind::Team,
            person: None,
        };
        let mut memory = MemoryHost::new(org(HARBOR), organization);
        for (id, standing, _) in PEOPLE {
            let facts = PrincipalFacts {
                scope: Scope::Organization(org(HARBOR)),
                kind: PrincipalKind::new("person").expect("a kind"),
                standing: *standing,
                owner: None,
                expires_at_ms: None,
            };
            memory.policy_facts().add_principal(principal(id), facts);
        }
        for (id, of, standing) in DEVICES {
            let facts = DeviceFacts {
                principal: principal(of),
                standing: *standing,
                expires_at_ms: None,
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
            ids,
            alerted: 0,
        }
    }

    /// Stores changes no command makes, in both.
    pub(super) async fn apply(&mut self, changes: Vec<Change>) {
        self.memory.apply(changes.clone());
        stored(&self.store, changes).await.expect("stored");
    }

    pub(super) async fn run(
        &mut self,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        let expected = self.memory.run(&self.policy, caller, command);
        let served = self
            .store
            .run(caller.clone(), command.clone())
            .await
            .unwrap_or_else(|error| panic!("{command:?} by {caller:?}: {error}"));
        assert_eq!(served.answer, expected, "{command:?} by {caller:?}");
        // The alerts a request raised come back with it.
        let raised: Vec<_> = served
            .changes
            .iter()
            .filter_map(|change| match change {
                Change::Alert(alert) => Some(alert),
                _ => None,
            })
            .collect();
        let expected_alerts: Vec<_> = self.memory.alerts()[self.alerted..].iter().collect();
        assert_eq!(raised, expected_alerts, "{command:?} by {caller:?}");
        self.alerted = self.memory.alerts().len();
        expected
    }

    pub(super) async fn ask(&self, caller: &Caller, query: &Query) -> Result<Answer, Refusal> {
        let expected = self.memory.ask(&self.policy, caller, query);
        let served = self
            .store
            .ask(caller.clone(), query.clone())
            .await
            .unwrap_or_else(|error| panic!("{query:?} by {caller:?}: {error}"));
        assert_eq!(served.answer, expected, "{query:?} by {caller:?}");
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
        let ids = Box::new(self.ids.clone());
        self.store = TeamStore::open(self.directory.path(), org(HARBOR), ids)
            .await
            .expect("opened again");
        in_a_hurry(&self.store).await;
    }
}
