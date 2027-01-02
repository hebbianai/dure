//! Harbor, held twice: by the in-memory host, which is the contract, and by
//! this store.

use std::sync::{Arc, Mutex};

use dure_team::conversation::{PersonOrigin, Visibility};
use dure_team::host::feature::{EVERY, PERSONAL_FEATURES};
use dure_team::host::{
    Answer, Caller, Change, Command, Host, HostFacts, IdSource, Query, Refusal, Reply, Route,
    Served, found_personal, freeze, serve_command, serve_person_command,
};
use dure_team::id::KeystoreClass;
use dure_team::id::{
    ClientId, DeviceId, OrgId, PrincipalId, PrincipalKind, RelationId, ResourceId, ResourceKind,
    RoleName,
};
use dure_team::identity::LogHead;
use dure_team::member::Charter;
use dure_team::memory::{Ids, MemoryHost, NoKeys, PlainCursors};
use dure_team::names::action;
use dure_team::policy::{
    Attested, Condition, Context, Policy, RelationRow, SetRef, Subject, set_roles,
};
use dure_team::principal::{DeviceFacts, OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};
use rusqlite::params;
use tempfile::TempDir;

use super::app;
use super::keys::TestKeys;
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
    /// Whether the membership log let them in: a person who is here.
    fn is_member(&self) -> bool {
        self.owner.is_none() && self.standing == Standing::Active
    }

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
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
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
        features: EVERY,
        test_keys: false,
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
            keys: Box::new(TestKeys::default()),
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
    harbor_on(directory, runner.ports()).await
}

/// Harbor in one file, with its people, run with `ports`.
pub(super) async fn harbor_on(directory: &TempDir, ports: Ports) -> TeamStore {
    let made = TeamStore::found(directory.path(), org(HARBOR), ports, |_, _| Served {
        answer: Ok(()),
        changes: on_record(),
        effects: Vec::new(),
    });
    let (store, ()) = made.await.expect("stored").expect("Harbor is founded");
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

/// Harbor as Mina founded it: everyone who is in it, let in by her, and the
/// devices they have, each with its person's word.
fn on_record() -> Vec<Change> {
    let organization = org(HARBOR);
    let mina = principal("prn-mina");
    let mut changes = vec![Change::Found(Charter {
        name: "Harbor".to_string(),
        kind: OrganizationKind::Team,
        root: mina.clone(),
    })];
    let mut head = LogHead::START;
    for someone in EVERYONE.iter().filter(|someone| someone.is_member()) {
        let person = principal(someone.id);
        let (let_in, then) = app::let_in(&organization, head, &mina, &person, someone.roles[0]);
        changes.extend(let_in);
        head = then;
        let theirs = DEVICES.iter().filter(|(_, of, ..)| *of == someone.id);
        changes.extend(theirs.map(|(id, ..)| {
            let id = DeviceId::new(*id).expect("a device id");
            app::certify(&organization, &person, &id, KeystoreClass::OS_BOUND)
        }));
    }
    changes
}

/// Everyone and every device in the standing a test finds them in, straight
/// into the tables: what no change writes.
fn seed(connection: &rusqlite::Connection) {
    for someone in EVERYONE {
        let put = "INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
                   VALUES (?1, ?2, ?3, ?4, ?5)
                   ON CONFLICT (id) DO UPDATE SET standing = ?3, expires_at_ms = ?5";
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
        connection.execute(put, values).expect("someone");
    }
    for (id, of, standing, until_ms) in DEVICES {
        let put = "INSERT INTO device (id, principal, standing, expires_at_ms, keystore)
                   VALUES (?1, ?2, ?3, ?4, ?5)
                   ON CONFLICT (id) DO UPDATE SET standing = ?3, expires_at_ms = ?4";
        let standing = row::name(standing).expect("a name");
        let values = params![id, of, standing, until_ms, KeystoreClass::OS_BOUND];
        connection.execute(put, values).expect("a device");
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

/// `command` as the app of its caller sends it, with what they write signed.
pub(super) fn sign(facts: &dyn HostFacts, caller: &Caller, command: Command) -> Command {
    let key = app::device_key(&caller.principal);
    app::sign(facts, &org(HARBOR), caller, &key, command)
}

/// Sends a command to the store as the app of its caller does.
pub(super) async fn run(
    store: &TeamStore,
    caller: Caller,
    command: Command,
) -> Result<Result<Reply, Refusal>, StoreError> {
    let asks = caller.clone();
    let command = look(store, move |facts| sign(facts, &asks, command)).await?;
    store.run(caller, command).await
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
    /// What the host offers.
    features: &'static [&'static str],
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
        let mut memory = MemoryHost::empty(org(HARBOR))
            .with_keys(Arc::new(TestKeys::default()))
            .with_features(EVERY);
        memory.apply(on_record());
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
            features: EVERY,
        }
    }

    /// A personal workspace (#2651) in both, founded as its backend founds
    /// it, under Harbor's id. Says who its person is.
    pub(super) async fn personal() -> (Self, PrincipalId) {
        let directory = tempfile::tempdir().expect("a directory");
        let runner = Runner::default();
        let ports = Ports {
            features: PERSONAL_FEATURES,
            ..runner.ports()
        };
        let founding = |host: &Host<'_>, ids: &mut dyn IdSource| match found_personal(
            host, ids, NOW, "Personal",
        ) {
            Ok(founded) => Served {
                changes: founded.changes.clone(),
                answer: Ok(founded),
                effects: Vec::new(),
            },
            Err(refusal) => Served {
                answer: Err(refusal),
                changes: Vec::new(),
                effects: Vec::new(),
            },
        };
        let made = TeamStore::found(directory.path(), org(HARBOR), ports, founding);
        let (store, founded) = made.await.expect("stored").expect("founded");
        in_a_hurry(&store).await;
        runner.told();
        let ids = Ids::default();
        store.with(count_with(&ids)).await;
        let mut memory = MemoryHost::empty(org(HARBOR))
            .with_keys(Arc::new(TestKeys::default()))
            .with_features(PERSONAL_FEATURES);
        memory.apply(founded.changes);
        let both = Self {
            policy: Policy::v1(),
            memory,
            store,
            directory,
            runner,
            ids,
            alerted: 0,
            features: PERSONAL_FEATURES,
        };
        (both, founded.person)
    }

    /// Stores changes no command makes, in both.
    pub(super) async fn apply(&mut self, changes: Vec<Change>) {
        self.memory.apply(changes.clone());
        stored(&self.store, changes).await.expect("stored");
        self.runner.told();
    }

    /// Freezes the organization in both, as its host does by itself.
    pub(super) async fn freeze(&mut self) {
        let froze = self.memory.freeze(&self.policy);
        let stored = self.store.serve(|host, _| {
            let changes = freeze(host);
            let froze = !changes.is_empty();
            Served {
                answer: Ok(froze),
                changes,
                effects: Vec::new(),
            }
        });
        assert_eq!(stored.await.expect("served"), Ok(froze));
        self.runner.told();
    }

    /// Sends a command as the app of its caller does, with what they write
    /// signed.
    pub(super) async fn run(
        &mut self,
        caller: &Caller,
        command: &Command,
    ) -> Result<Reply, Refusal> {
        let command = &sign(&self.memory, caller, command.clone());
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

    /// Sends a command whose connection proved the person's client (`app` or
    /// `phone`), in both the in-memory host and the SQLite store.
    pub(super) async fn run_from_person(
        &mut self,
        caller: &Caller,
        command: &Command,
        origin: PersonOrigin,
    ) -> Result<Reply, Refusal> {
        let expected = self
            .memory
            .run_from_person(&self.policy, caller, command, origin);
        let caller_copy = caller.clone();
        let command_copy = command.clone();
        let answer = self
            .store
            .serve(move |host, ids| {
                serve_person_command(host, ids, &caller_copy, &command_copy, origin)
            })
            .await
            .unwrap_or_else(|error| panic!("{command:?} by {caller:?}: {error}"));
        assert_eq!(answer, expected, "{command:?} by {caller:?}");
        self.runner.told();
        self.alerted = self.memory.alerts().len();
        expected
    }

    /// Uploads `bytes` as `name` for `conversation`, in both: the store
    /// keeps the bytes that came in, and the in-memory host what they are
    /// said to be.
    pub(super) async fn upload(
        &mut self,
        caller: &Caller,
        conversation: &ResourceId,
        name: &str,
        bytes: &[u8],
        client_id: &str,
    ) -> Result<Reply, Refusal> {
        let mut incoming = self.store.incoming().expect("bytes come in");
        incoming.write(bytes).expect("written");
        let staged = incoming.finish().expect("on the disk");
        let command = Command::Upload {
            conversation: conversation.clone(),
            name: name.to_string(),
            received: staged.received().clone(),
            client_id: ClientId::new(client_id).expect("a client id"),
        };
        let expected = self.memory.run(&self.policy, caller, &command);
        let (asked, uploaded) = (caller.clone(), command.clone());
        let answer = self
            .store
            .serve_home_keeping(staged, move |host, _, ids| {
                (serve_command(host, ids, &asked, &uploaded), Vec::new())
            })
            .await
            .unwrap_or_else(|error| panic!("{command:?} by {caller:?}: {error}"));
        assert_eq!(answer, expected, "{command:?} by {caller:?}");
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
        self.reopen_altered("").await;
    }

    /// Opens the file again as a version before step 13 had left it: what
    /// step 13 made is taken away, then `sql` takes it further back.
    pub(super) async fn reopen_before_13(&mut self, sql: &str) {
        self.reopen_altered(&format!("{UNDO_13}{sql}")).await;
    }

    /// Opens the file again after `sql` changed it while it was closed, as
    /// another build of the store had left it.
    pub(super) async fn reopen_altered(&mut self, sql: &str) {
        self.store.clone().close().await.expect("closed");
        let file = rusqlite::Connection::open(self.directory.path().join("team.sqlite3"));
        let file = file.expect("the file opens");
        file.execute_batch(sql).expect("the file is changed");
        drop(file);
        let ports = Ports {
            features: self.features,
            ..self.runner.ports()
        };
        self.store = TeamStore::open(self.directory.path(), org(HARBOR), ports)
            .await
            .expect("opened again");
        in_a_hurry(&self.store).await;
        self.store.with(count_with(&self.ids)).await;
    }
}

/// The roles by which a set's row lets someone read a conversation.
pub(super) fn reading_roles() -> Vec<RoleName> {
    set_roles(&Policy::v1(), &action::of(action::CONVERSATION_READ))
}

/// The channel whose name looks like `name` among what Mina may read, who
/// makes the channels of these tests, if there is one.
pub(super) fn named(facts: &dyn HostFacts, name: &str) -> Option<ResourceId> {
    let mina = principal("prn-mina");
    facts.channels_like(name, &mina, &reading_roles(), 1).pop()
}

/// What step 13 (#2651) and the steps after it made, taken away again:
/// first in what takes a file back to any version before it. Step 14's
/// indexes go with the table they are on, after the local deadlines, offers and
/// local use time and step 15's decisions are removed.
pub(super) const UNDO_13: &str = "
    DROP TABLE quote;
    ALTER TABLE message DROP COLUMN person_origin;
    ALTER TABLE delivery DROP COLUMN message_update;
    DROP INDEX message_replaced;
    DROP INDEX message_version;
    ALTER TABLE message DROP COLUMN replaced_by;
    ALTER TABLE message DROP COLUMN replaces;
    DROP INDEX untold_secret_cards;
    DROP INDEX waiting_secret_cards;
    ALTER TABLE message DROP COLUMN secret_wait;
    ALTER TABLE message DROP COLUMN secret_offer;
    DROP INDEX used_secret_cards;
    ALTER TABLE message DROP COLUMN secret_used_at_ms;
    ALTER TABLE organization DROP COLUMN decided;
    DROP TABLE decision;
    DROP TABLE open_ask;
    ALTER TABLE message DROP COLUMN answers;
    ALTER TABLE message DROP COLUMN ask;
    DROP TABLE home_agent_name;
    ALTER TABLE delivery DROP COLUMN reason;
    DROP TABLE upload;
    DROP INDEX conversation_newest;
    ALTER TABLE conversation DROP COLUMN last_at_ms;
";
