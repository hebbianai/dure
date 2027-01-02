//! The membership rows (#1402): what the store writes of people, devices,
//! the membership log and invites, and what it answers of them, held to the
//! in-memory host, which is the contract.

use dure_team::host::{Change, Founding, HostFacts, Newcomer, Served, found};
use dure_team::id::{
    DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, PrincipalId, PrincipalKind, ResourceId,
    RoleName,
};
use dure_team::identity;
use dure_team::identity::{
    Commitment, Departed, DeviceCertificate, Entry, EntryHash, Gone, Invitation, JoinAnswer,
    Joiner, LogEntry, Member, MemberDevice, PublicKey, Random, Signature, Signed,
};
use dure_team::member::{Attempt, Charter, Device, Invite, Join, MAX_INVITE_HELLOS, Person};
use dure_team::memory::MemoryHost;
use dure_team::names::role;
use dure_team::principal::{OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::Scope;

use super::support::{HARBOR, NOW, look, org, principal, quiet_ports, stored};
use crate::error::StoreError;
use crate::store::TeamStore;

const DAY: i64 = 24 * 60 * 60 * 1_000;

/// A key no other test value has: canonical, and of no small order.
fn key(of: u8) -> PublicKey {
    let mut bytes = [of; 32];
    bytes[31] = 0x21;
    PublicKey::from_bytes(bytes).expect("a key like any other")
}

fn signed<T>(statement: T) -> Signed<T> {
    Signed {
        statement,
        signature: Signature::new([7; 64]),
    }
}

fn device_id(id: &str) -> DeviceId {
    DeviceId::new(id).expect("a device id")
}

fn invite_id(id: &str) -> InviteId {
    InviteId::new(id).expect("an invite id")
}

fn owner() -> RoleName {
    RoleName::new(role::ORGANIZATION_OWNER).expect("a role")
}

fn member_role() -> RoleName {
    RoleName::new(role::ORGANIZATION_MEMBER).expect("a role")
}

fn keystore() -> KeystoreClass {
    KeystoreClass::new(KeystoreClass::OS_BOUND).expect("a class")
}

fn desktop() -> DeviceKind {
    DeviceKind::new("desktop").expect("a kind")
}

fn waiting() -> PrincipalFacts {
    PrincipalFacts {
        scope: Scope::Organization(org(HARBOR)),
        kind: PrincipalKind::new(PrincipalKind::PERSON).expect("a kind"),
        standing: Standing::Pending,
        owner: None,
        expires_at_ms: Some(NOW + DAY),
    }
}

/// Someone on record who waits, by name, with their key's number.
fn person(id: &str, of: u8, role: RoleName, join: Option<Join>) -> Change {
    Change::AddPerson {
        facts: waiting(),
        person: Box::new(Person {
            id: principal(id),
            key: key(of),
            handle: Handle::new(id.trim_start_matches("prn-")).expect("a handle"),
            display_name: id.trim_start_matches("prn-").to_uppercase(),
            role,
            came: None,
            gone: None,
            join,
        }),
    }
}

fn device(id: &str, of: &str, key_of: u8) -> Device {
    Device {
        id: device_id(id),
        principal: principal(of),
        key: key(key_of),
        kind: desktop(),
        keystore: keystore(),
        added_at_ms: NOW,
        certificate: None,
        uses: 0,
    }
}

fn certificate(device: &Device) -> DeviceCertificate {
    signed(MemberDevice {
        principal: device.principal.clone(),
        device: device.id.clone(),
        device_key: device.key,
        device_kind: device.kind.clone(),
        keystore_class: device.keystore.clone(),
    })
}

fn hash(of: u8) -> EntryHash {
    EntryHash::new([of; 32])
}

fn entry(seq: u64, change: identity::Change) -> LogEntry {
    signed(Entry {
        seq,
        prev: hash(seq as u8 - 1),
        change,
    })
}

fn let_in(seq: u64, id: &str, of: u8, role: RoleName) -> Change {
    let member = Member {
        principal: principal(id),
        person_key: key(of),
        role,
        handle: Handle::new(id.trim_start_matches("prn-")).expect("a handle"),
        display_name: id.trim_start_matches("prn-").to_uppercase(),
    };
    let change = identity::Change::Member {
        by: principal("prn-mina"),
        member,
    };
    Change::Record {
        entry: Box::new(entry(seq, change)),
        hash: hash(seq as u8),
    }
}

fn departed(id: &str, of: u8) -> Departed {
    Departed {
        principal: principal(id),
        person_key: key(of),
        at_ms: NOW as u64,
    }
}

fn invite(id: &str, of: u8, expires_at_ms: i64) -> Invite {
    Invite {
        id: invite_id(id),
        statement: signed(Invitation {
            by: principal("prn-mina"),
            key: key(of),
            role: member_role(),
            conversations: vec![ResourceId::new("cnv-general").expect("an id")],
            expires_at_ms: expires_at_ms as u64,
        }),
        hellos: 0,
        cancelled: false,
        attempt: None,
    }
}

fn add_invite(invite: Invite) -> Change {
    Change::AddInvite {
        facts: PrincipalFacts {
            kind: PrincipalKind::new(PrincipalKind::INVITE).expect("a kind"),
            standing: Standing::Active,
            expires_at_ms: Some(invite.expires_at_ms()),
            ..waiting()
        },
        invite,
    }
}

fn join(invite: &str, joiner: &str, of: u8, answered: bool) -> Join {
    let request = signed(Joiner {
        principal: principal(joiner),
        device: device_id(&format!("mdev-{}", joiner.trim_start_matches("prn-"))),
        person_key: key(of),
        device_key: key(of + 100),
        display_name: joiner.to_string(),
        device_kind: desktop(),
        keystore_class: keystore(),
    });
    let answer = answered.then(|| JoinAnswer {
        by: principal("prn-mina"),
        device: certificate(&device("mdev-mina", "prn-mina", 101)),
        random: Random::new([5; 32]),
        signature: Signature::new([9; 64]),
    });
    Join {
        invite: invite_id(invite),
        commitment: Commitment::new([3; 32]),
        request,
        answer,
        random: answered.then(|| Random::new([4; 32])),
        left_out: if answered {
            vec![ResourceId::new("cnv-ops").expect("an id")]
        } else {
            Vec::new()
        },
    }
}

/// Harbor as it comes to be, one transition at a time: founded and sealed,
/// an invite used by Theo, who joins and is let in; Eve who is turned
/// away; Zed who is forgotten and whose key comes again with someone new;
/// an entry kept beside the log; Theo taken out and his device's id given to
/// Ada; an invite cancelled, and one that runs out; Mina who leaves.
fn transitions() -> Vec<Vec<Change>> {
    let mina_device = device("mdev-mina", "prn-mina", 101);
    let theo_device = device("mdev-theo", "prn-theo", 102);
    let mut sealed = mina_device.clone();
    sealed.certificate = Some(certificate(&mina_device));
    let charter = Charter {
        name: "Harbor".to_string(),
        kind: OrganizationKind::Team,
        root: principal("prn-mina"),
    };
    let mut used = invite("inv-theo", 50, NOW + DAY);
    used.hellos = 2;
    used.attempt = Some(Attempt {
        commitment: Commitment::new([3; 32]),
        principal: principal("prn-theo"),
        device: device_id("mdev-theo"),
    });
    let mut cancelled = invite("inv-cancelled", 51, NOW + DAY);
    cancelled.cancelled = true;
    let mut greeted = invite("inv-greeted", 53, NOW + DAY);
    greeted.hellos = MAX_INVITE_HELLOS;
    // A host that went back to an older copy may have given one key to two
    // devices: the one first by its id answers for it. It comes back on
    // record with the hellos it had counted.
    let restored = Device {
        id: device_id("mdev-aaa"),
        uses: 4,
        ..device("mdev-zoe", "prn-zoe", 103)
    };
    let removal = identity::Change::Removal {
        by: principal("prn-mina"),
        departed: departed("prn-theo", 2),
    };
    let leave = identity::Change::Leave {
        departed: departed("prn-mina", 1),
    };
    let ada_on_theo_s_device = Device {
        principal: principal("prn-ada"),
        key: key(105),
        ..theo_device.clone()
    };
    vec![
        vec![
            Change::Found(charter),
            person("prn-mina", 1, owner(), None),
            Change::AddDevice(mina_device),
        ],
        vec![
            Change::CertifyDevice(certificate(&sealed)),
            let_in(1, "prn-mina", 1, owner()),
        ],
        vec![
            add_invite(invite("inv-theo", 50, NOW + DAY)),
            add_invite(invite("inv-cancelled", 51, NOW + DAY)),
            add_invite(invite("inv-short", 52, NOW + 1_000)),
        ],
        vec![
            Change::PutInvite(used),
            person(
                "prn-theo",
                2,
                member_role(),
                Some(join("inv-theo", "prn-theo", 2, false)),
            ),
            Change::AddDevice(theo_device.clone()),
        ],
        vec![Change::SetJoin {
            principal: principal("prn-theo"),
            join: Box::new(join("inv-theo", "prn-theo", 2, true)),
        }],
        vec![
            let_in(2, "prn-theo", 2, member_role()),
            // Theo's device said hello three times.
            Change::UseDevice {
                device: device_id("mdev-theo"),
                uses: 3,
            },
        ],
        vec![
            person("prn-eve", 3, member_role(), None),
            Change::AddDevice(device("mdev-eve", "prn-eve", 103)),
            Change::TurnAway(principal("prn-eve")),
        ],
        vec![
            person("prn-zed", 4, member_role(), None),
            Change::AddDevice(device("mdev-zed", "prn-zed", 104)),
        ],
        vec![
            Change::Forget(principal("prn-zed")),
            person("prn-zoe", 4, member_role(), None),
        ],
        vec![Change::Supersede {
            by: principal("prn-theo"),
            entry: Box::new(entry(2, identity::Change::Unknown)),
            hash: hash(40),
        }],
        vec![Change::Record {
            entry: Box::new(entry(3, removal)),
            hash: hash(3),
        }],
        vec![
            Change::PutInvite(cancelled),
            add_invite(greeted),
            Change::AddDevice(restored),
            person("prn-ada", 5, owner(), None),
            Change::AddDevice(ada_on_theo_s_device),
            let_in(4, "prn-ada", 5, owner()),
        ],
        vec![Change::Record {
            entry: Box::new(entry(5, leave)),
            hash: hash(5),
        }],
    ]
}

const PEOPLE: [&str; 7] = [
    "prn-mina",
    "prn-theo",
    "prn-eve",
    "prn-zed",
    "prn-zoe",
    "prn-ada",
    "prn-nobody",
];
const DEVICES: [&str; 6] = [
    "mdev-mina",
    "mdev-theo",
    "mdev-eve",
    "mdev-zed",
    "mdev-aaa",
    "mdev-none",
];
const INVITES: [&str; 5] = [
    "inv-theo",
    "inv-cancelled",
    "inv-short",
    "inv-greeted",
    "inv-none",
];

/// Everything the rules may ask of who is where, asked of both.
fn same_membership(memory: &dyn HostFacts, store: &dyn HostFacts) {
    assert_eq!(store.charter(), memory.charter());
    assert_eq!(store.head(), memory.head());
    let organization = org(HARBOR);
    assert_eq!(
        store.organization(&organization),
        memory.organization(&organization)
    );
    for seq in 0..7 {
        assert_eq!(store.hash_at(seq), memory.hash_at(seq), "{seq}");
        for limit in [0, 1, 2, 50] {
            let after = (
                store.membership_after(seq, limit),
                memory.membership_after(seq, limit),
            );
            assert_eq!(after.0, after.1, "{seq}, {limit}");
            let kept = (
                store.superseded_after(seq, limit),
                memory.superseded_after(seq, limit),
            );
            assert_eq!(kept.0, kept.1, "{seq}, {limit}");
        }
    }
    for of in [2, 3, 40, 41] {
        assert_eq!(
            store.superseded(&hash(of)),
            memory.superseded(&hash(of)),
            "{of}"
        );
    }
    for id in PEOPLE.map(principal) {
        assert_eq!(store.person_record(&id), memory.person_record(&id), "{id}");
        assert_eq!(store.person(&id), memory.person(&id), "{id}");
        assert_eq!(store.principal(&id), memory.principal(&id), "{id}");
        assert_eq!(store.superseded_by(&id), memory.superseded_by(&id), "{id}");
        assert_eq!(
            store.has_other_owner(&id),
            memory.has_other_owner(&id),
            "{id}"
        );
        let handle = Handle::new(id.as_str().trim_start_matches("prn-")).expect("a handle");
        assert_eq!(
            store.person_called(&handle),
            memory.person_called(&handle),
            "{handle}"
        );
        for limit in [0, 1, 3, 50] {
            let after = Some(&id);
            assert_eq!(
                store.uncertified(after, limit),
                memory.uncertified(after, limit),
                "{id}, {limit}"
            );
            assert_eq!(
                store.devices_of(&id, NOW, limit),
                memory.devices_of(&id, NOW, limit)
            );
        }
    }
    for limit in [0, 1, 3, 50] {
        assert_eq!(
            store.uncertified(None, limit),
            memory.uncertified(None, limit)
        );
    }
    for of in [1, 2, 3, 4, 5, 50, 51, 52, 53, 101, 102, 103, 104, 105, 99] {
        let key = key(of);
        assert_eq!(store.key_holder(&key), memory.key_holder(&key), "{of}");
        assert_eq!(
            store.key_was_given(&key),
            memory.key_was_given(&key),
            "{of}"
        );
        assert_eq!(
            store.invite_by_key(&key),
            memory.invite_by_key(&key),
            "{of}"
        );
    }
    for id in DEVICES.map(device_id) {
        assert_eq!(store.device_record(&id), memory.device_record(&id), "{id}");
        assert_eq!(store.device(&id), memory.device(&id), "{id}");
    }
    for id in INVITES.map(invite_id) {
        assert_eq!(store.invite(&id), memory.invite(&id), "{id}");
        let as_principal = PrincipalId::of_invite(&id);
        assert_eq!(
            store.principal(&as_principal),
            memory.principal(&as_principal)
        );
    }
    for now_ms in [NOW, NOW + 2_000, NOW + 2 * DAY] {
        for limit in [0, 1, 2, 50] {
            assert_eq!(
                store.open_invites(now_ms, limit),
                memory.open_invites(now_ms, limit),
                "{now_ms}, {limit}"
            );
        }
    }
}

/// Every membership change is written as the in-memory host applies it, and
/// every lookup answers alike after each transition: also once the store was
/// closed and opened again.
#[tokio::test]
async fn the_store_keeps_the_membership_as_the_contract_does() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut transitions = transitions().into_iter();
    let founding = transitions.next().expect("a founding");
    let mut memory = MemoryHost::empty(org(HARBOR));
    memory.apply(founding.clone());
    let made = TeamStore::found(directory.path(), org(HARBOR), quiet_ports(), move |_, _| {
        Served {
            answer: Ok(()),
            changes: founding,
            effects: Vec::new(),
        }
    });
    let (mut store, ()) = made.await.expect("stored").expect("founded");
    for (step, changes) in transitions.enumerate() {
        memory.apply(changes.clone());
        stored(&store, changes).await.expect("stored");
        let contract = memory.clone();
        look(&store, move |store| same_membership(&contract, store))
            .await
            .unwrap_or_else(|error| panic!("after step {step}: {error}"));
        if step == 5 {
            store.close().await.expect("closed");
            store = TeamStore::open(directory.path(), org(HARBOR), quiet_ports())
                .await
                .expect("opened again");
        }
    }
    assert_eq!(
        memory
            .person_record(&principal("prn-theo"))
            .and_then(|theo| theo.gone),
        Some(Gone::Removed { seq: 3 })
    );
}

/// Each person's key is theirs alone, and the membership log has one entry
/// at each number: a change that would break either fails whole, and
/// nothing of its transition is kept.
#[tokio::test]
async fn a_change_that_does_not_fit_keeps_nothing_of_its_transition() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut transitions = transitions().into_iter();
    let founding = transitions.next().expect("a founding");
    let made = TeamStore::found(directory.path(), org(HARBOR), quiet_ports(), move |_, _| {
        Served {
            answer: Ok(()),
            changes: founding,
            effects: Vec::new(),
        }
    });
    let (store, ()) = made.await.expect("stored").expect("founded");
    for changes in transitions.by_ref().take(1) {
        stored(&store, changes).await.expect("stored");
    }
    let same_key = vec![
        person("prn-other", 9, member_role(), None),
        person("prn-twin", 1, member_role(), None),
    ];
    let taken_number = vec![
        person("prn-other", 9, member_role(), None),
        let_in(1, "prn-other", 9, member_role()),
    ];
    for changes in [same_key, taken_number] {
        let failed = stored(&store, changes).await;
        assert!(matches!(failed, Err(StoreError::Sqlite(_))), "{failed:?}");
        let other = look(&store, |store| store.person_record(&principal("prn-other")));
        assert_eq!(other.await.expect("looked"), None);
    }
}

/// An organization founded by the rules holds what they decided from the
/// start. A founding they refuse keeps nothing, and the directory takes a
/// founding again; one that holds an organization never takes another.
#[tokio::test]
async fn an_organization_is_founded_whole_or_not_at_all() {
    let directory = tempfile::tempdir().expect("a directory");
    let founding = |name: &str| Founding {
        name: dure_team::host::FoundingName::Team(name.to_string()),
        root: Newcomer {
            display_name: "Mina".to_string(),
            person_key: key(1),
            device_key: key(101),
            device_kind: desktop(),
            keystore_class: keystore(),
        },
    };
    let decide = |founding: Founding| {
        move |host: &dure_team::host::Host<'_>, ids: &mut dyn dure_team::host::IdSource| match found(
            host, ids, NOW, &founding,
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
        }
    };

    let refused = TeamStore::found(
        directory.path(),
        org(HARBOR),
        quiet_ports(),
        decide(founding("")),
    );
    assert!(refused.await.expect("asked").is_err());

    let made = TeamStore::found(
        directory.path(),
        org(HARBOR),
        quiet_ports(),
        decide(founding("Harbor")),
    );
    let (store, founded) = made.await.expect("stored").expect("founded");
    let held = look(&store, move |store| {
        (
            store.charter(),
            store.organization(&org(HARBOR)),
            store.person_record(&founded.principal),
            store.device_record(&founded.device),
            founded,
        )
    });
    let (charter, organization, person, device, founded) = held.await.expect("looked");
    assert_eq!(
        charter,
        Some(Charter {
            name: "Harbor".to_string(),
            kind: OrganizationKind::Team,
            root: founded.principal.clone(),
        })
    );
    assert_eq!(
        organization.map(|facts| facts.kind),
        Some(OrganizationKind::Team)
    );
    let person = person.expect("the founder is on record");
    assert_eq!(
        (person.key, person.came, person.handle),
        (key(1), None, founded.handle)
    );
    assert_eq!(device.map(|device| device.key), Some(key(101)));
    store.close().await.expect("closed");

    let again = TeamStore::found(
        directory.path(),
        org(HARBOR),
        quiet_ports(),
        decide(founding("Quay")),
    );
    assert!(matches!(again.await, Err(StoreError::Exists)));
}

/// A personal organization is its one person's, as its charter names them,
/// and the store says so as the contract does: the charter makes them, with
/// no record beside it (#2651).
#[tokio::test]
async fn a_personal_organization_is_its_person_s() {
    let directory = tempfile::tempdir().expect("a directory");
    let founding = vec![Change::Found(Charter {
        name: "Mina's".to_string(),
        kind: OrganizationKind::Personal,
        root: principal("prn-mina"),
    })];
    let mut memory = MemoryHost::empty(org(HARBOR));
    memory.apply(founding.clone());
    let made = TeamStore::found(directory.path(), org(HARBOR), quiet_ports(), move |_, _| {
        Served {
            answer: Ok(()),
            changes: founding,
            effects: Vec::new(),
        }
    });
    let (store, ()) = made.await.expect("stored").expect("founded");
    let held = look(&store, |store| store.organization(&org(HARBOR)));
    let expected = dure_team::policy::PolicyFacts::organization(&memory, &org(HARBOR));
    assert_eq!(held.await.expect("looked"), expected);
    assert_eq!(
        expected.and_then(|facts| facts.person),
        Some(principal("prn-mina"))
    );
    let mina = look(&store, |store| store.principal(&principal("prn-mina")));
    let expected = dure_team::policy::PolicyFacts::principal(&memory, &principal("prn-mina"));
    assert_eq!(mina.await.expect("looked"), expected);
    assert_eq!(expected.map(|it| it.standing), Some(Standing::Active));
    let record = look(&store, |store| store.person_record(&principal("prn-mina")));
    assert_eq!(record.await.expect("looked"), None);
}

/// What is to be done once a request is stored reaches whoever runs the
/// organization, with what was stored: when it is founded, and after, also
/// when nothing was changed. That is how a removed member's connections
/// are closed.
#[tokio::test]
async fn whoever_runs_the_organization_is_told_what_to_do() {
    let directory = tempfile::tempdir().expect("a directory");
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let ports = crate::store::Ports {
        stored: Box::new({
            let told = told.clone();
            move |stored| told.lock().expect("told").push(stored)
        }),
        ..quiet_ports()
    };
    let close = |device: &str| dure_team::host::Effect::CloseConnections {
        devices: vec![device_id(device)],
    };
    let founding = transitions().remove(0);
    let made = TeamStore::found(directory.path(), org(HARBOR), ports, {
        let (changes, effects) = (founding.clone(), vec![close("mdev-one")]);
        move |_, _| Served {
            answer: Ok(()),
            changes,
            effects,
        }
    });
    let (store, ()) = made.await.expect("stored").expect("founded");
    let served = store.serve(move |_, _| Served {
        answer: Ok(()),
        changes: Vec::new(),
        effects: vec![close("mdev-two")],
    });
    served.await.expect("served").expect("answered");
    let stored = crate::store::Stored {
        changes: founding,
        effects: vec![close("mdev-one")],
    };
    let closed = crate::store::Stored {
        changes: Vec::new(),
        effects: vec![close("mdev-two")],
    };
    assert_eq!(*told.lock().expect("told"), vec![stored, closed]);
}

/// Harbor as founded by the first transition, in the store and in memory.
async fn founded(directory: &tempfile::TempDir) -> (TeamStore, MemoryHost) {
    let founding = transitions().into_iter().next().expect("a founding");
    let mut memory = MemoryHost::empty(org(HARBOR));
    memory.apply(founding.clone());
    let made = TeamStore::found(directory.path(), org(HARBOR), quiet_ports(), move |_, _| {
        Served {
            answer: Ok(()),
            changes: founding,
            effects: Vec::new(),
        }
    });
    let (store, ()) = made.await.expect("stored").expect("founded");
    (store, memory)
}

/// The rules change a row only after reading it in the same state, so a
/// change to a row that is not there is a fault. The store and the
/// in-memory host both refuse it, and the store keeps nothing of its
/// transition.
#[tokio::test]
async fn a_change_to_a_row_that_is_not_there_is_refused_by_both() {
    let directory = tempfile::tempdir().expect("a directory");
    let (store, memory) = founded(&directory).await;
    let nobody = device("mdev-nobody", "prn-nobody", 77);
    let missing = [
        Change::UseDevice {
            device: nobody.id.clone(),
            uses: 1,
        },
        Change::CertifyDevice(certificate(&nobody)),
        Change::PutInvite(invite("inv-nobody", 78, NOW + DAY)),
        Change::SetJoin {
            principal: principal("prn-nobody"),
            join: Box::new(join("inv-nobody", "prn-nobody", 79, false)),
        },
    ];
    for change in missing {
        let transition = vec![person("prn-kept", 80, member_role(), None), change.clone()];
        let refused = stored(&store, transition).await;
        assert!(
            matches!(refused, Err(StoreError::Conflict(_))),
            "{refused:?}"
        );
        let kept = look(&store, |store| store.person_record(&principal("prn-kept")));
        assert_eq!(kept.await.expect("looked"), None, "{change:?}");

        let mut contract = memory.clone();
        let applied = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            contract.apply(vec![change]);
        }));
        assert!(applied.is_err(), "the in-memory host took it");
    }
}

/// A key numbered `number`, canonical and of no small order.
fn numbered_key(number: u16) -> PublicKey {
    let mut bytes = [0x33; 32];
    bytes[..2].copy_from_slice(&number.to_le_bytes());
    bytes[31] = 0x21;
    PublicKey::from_bytes(bytes).expect("a key like any other")
}

/// The core counts an invite spent at its tenth hello, and so do the index
/// of open invites and the count that reads it: a query that named another
/// number could not read that index.
#[test]
fn an_invite_is_spent_where_the_core_says() {
    let spent = format!("hellos < {MAX_INVITE_HELLOS}");
    let schema = include_str!("../member/schema.sql");
    assert!(schema.contains(&spent), "the index says another number");
    let counted = crate::member::statement::OPEN_INVITES.sql();
    assert!(counted.contains(&spent), "the count says another number");
}

/// Counting the open invites costs the same however many spent ones are
/// kept: an invite that met its hellos is out of the index the count reads.
#[tokio::test]
async fn counting_open_invites_costs_the_same_however_many_are_spent() {
    let directory = tempfile::tempdir().expect("a directory");
    let (store, _) = founded(&directory).await;
    let spent = |from: u16, to: u16| -> Vec<Change> {
        (from..to)
            .map(|number| {
                let mut invite = invite(&format!("inv-spent-{number:05}"), 0, NOW + DAY);
                invite.statement.statement.key = numbered_key(number);
                invite.hellos = MAX_INVITE_HELLOS;
                add_invite(invite)
            })
            .collect()
    };
    let work = || {
        store.with(|harbor| {
            let values = rusqlite::params![NOW, 1_000];
            let counted = crate::member::statement::OPEN_INVITES;
            counted.work(&harbor.connection, values).expect("counted")
        })
    };
    stored(&store, spent(0, 10)).await.expect("stored");
    let few = work().await;
    stored(&store, spent(10, 2_000)).await.expect("stored");
    assert_eq!(work().await, few);
}
