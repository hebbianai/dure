//! The host with real stores, in disposable homes, under the real host lock.

use std::fs;
use std::ops::Deref;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dure_team::conversation::Visibility;
use dure_team::host::{Command, Founding, Newcomer, Query, Refusal, Route};
use dure_team::id::{ClientId, DeviceKind, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::PublicKey;
use dure_team::memory::{MemoryHost, NoKeys};
use dure_team::policy::{Attested, Context, Policy};
use dure_team_sqlite::{Ports, StoreError, TeamStore};

use super::home::TeamHome;
use super::host::{Proven, TeamHost, TeamHostError};
use super::ports::Clock;
use crate::phone_hub::HostLock;
use crate::phone_hub::test_support::host_lock;

const NOW: i64 = 1_700_000_000_000;

fn fixed(now_ms: i64) -> Clock {
    Arc::new(move || now_ms)
}

/// A key like any other: canonical, and of no small order.
fn key(of: u8) -> PublicKey {
    let mut bytes = [of; 32];
    bytes[31] = 0x21;
    PublicKey::from_bytes(bytes).expect("a key")
}

/// What Mina's app sends to found an organization.
fn founding() -> Founding {
    Founding {
        name: "Harbor".to_string(),
        root: Newcomer {
            display_name: "Mina".to_string(),
            person_key: key(1),
            device_key: key(2),
            device_kind: DeviceKind::new("desktop").expect("a kind"),
            keystore_class: KeystoreClass::new(KeystoreClass::OS_BOUND).expect("a class"),
        },
    }
}

/// How the tests' members reach the host.
fn route() -> Route {
    Route {
        server_id: "team-hub".to_string(),
        relay: "relay.example:443".to_string(),
    }
}

/// A request of the home owner's app no other test step sent.
fn client() -> ClientId {
    static SENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let sent = SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ClientId::new(format!("c-create-{sent}")).expect("a client id")
}

/// A new organization, founded as Mina's app asks for one.
async fn organization(host: &TeamHost) -> OrgId {
    let created = host.create(client(), founding()).await;
    created.expect("hosted").expect("founded").organization
}

fn mina() -> PrincipalId {
    PrincipalId::new("prn-mina").unwrap()
}

fn proven(attested: Attested) -> Proven {
    Proven {
        principal: mina(),
        device: None,
        attested,
    }
}

fn create_channel() -> Command {
    Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-general").unwrap(),
    }
}

fn conversations() -> Query {
    Query::Conversations {
        after: None,
        limit: 10,
    }
}

/// A host and the host lock it was opened under, held until both go.
struct Held {
    host: TeamHost,
    _lock: HostLock,
}

impl Deref for Held {
    type Target = TeamHost;

    fn deref(&self) -> &TeamHost {
        &self.host
    }
}

async fn host(dure_home: &Path, clock: Clock) -> Held {
    let lock = host_lock(dure_home);
    let host = TeamHost::open(TeamHome::in_dure_home(dure_home), &lock, clock);
    host.set_route(Some(route())).await;
    Held { host, _lock: lock }
}

/// Where the organizations of `dure_home` are kept.
fn hosted(dure_home: &Path) -> PathBuf {
    dure_home.join("team").join("hosted")
}

/// That the host served a request, whatever the rules answered it.
fn served<T>(outcome: Result<Result<T, Refusal>, TeamHostError>, why: &str) {
    if let Err(error) = outcome {
        panic!("{why}: {error}");
    }
}

fn quiet_ports() -> Ports {
    Ports {
        stored: Box::new(|_| {}),
        keys: Box::new(NoKeys),
        route: route(),
    }
}

/// A new organization gets an id nothing had, and a directory of its own
/// that only its owner can read, named for that id.
#[tokio::test]
async fn a_new_organization_has_a_new_id_and_an_owner_only_directory() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;

    let first = organization(&host).await;
    let second = organization(&host).await;
    assert_ne!(first, second);
    for organization in [&first, &second] {
        assert!(organization.as_str().starts_with("org-"), "{organization}");
        let directory = hosted(dure_home.path()).join(organization.as_str());
        let mode = fs::metadata(&directory).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{organization}");
        assert!(directory.join("team.sqlite3").is_file());
    }
    for parent in [dure_home.path().join("team"), hosted(dure_home.path())] {
        let mode = fs::metadata(&parent).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{}", parent.display());
    }
    host.close().await;
}

/// What the host answers is what the rules decide: the in-memory host,
/// which is their contract, answers the same command and query alike. Only
/// a stranger can ask yet: who is in an organization comes with its
/// founding, in the host operations.
#[tokio::test]
async fn the_host_answers_a_stranger_as_the_rules_decide() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&host).await;
    let policy = Policy::v1();
    let mut contract = MemoryHost::empty(organization.clone());
    contract.found(&policy, NOW, &founding()).expect("founded");
    let caller = proven(Attested::Signed);
    let as_contract = dure_team::host::Caller {
        principal: caller.principal.clone(),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::Signed,
        },
    };

    let ran = host
        .run(&organization, caller.clone(), create_channel())
        .await
        .unwrap();
    assert_eq!(ran, contract.run(&policy, &as_contract, &create_channel()));
    let asked = host
        .ask(&organization, caller, conversations())
        .await
        .unwrap();
    assert_eq!(asked, contract.ask(&policy, &as_contract, &conversations()));
    host.close().await;
}

/// The time a request is decided at is the host's, read on the
/// organization's own thread when its turn comes.
#[tokio::test]
async fn a_request_takes_the_hosts_time_on_its_organizations_thread() {
    let dure_home = tempfile::tempdir().unwrap();
    let read_on = Arc::new(Mutex::new(Vec::new()));
    let clock: Clock = Arc::new({
        let read_on = Arc::clone(&read_on);
        move || {
            let thread = std::thread::current().name().map(str::to_string);
            read_on.lock().unwrap().push(thread);
            NOW
        }
    });
    let host = host(dure_home.path(), clock).await;
    let organization = organization(&host).await;
    // Founding it read the time once, for when it was asked for.
    read_on.lock().unwrap().clear();

    served(
        host.run(&organization, proven(Attested::No), create_channel())
            .await,
        "the host serves it",
    );
    served(
        host.ask(&organization, proven(Attested::No), conversations())
            .await,
        "the host serves it",
    );
    let store_thread = Some("team-store".to_string());
    assert_eq!(
        *read_on.lock().unwrap(),
        vec![store_thread.clone(), store_thread]
    );
    host.close().await;
}

/// The next host opens every organization the last one kept, and each is
/// open only while one host has it: another opener is refused until the
/// host closes it.
#[tokio::test]
async fn organizations_are_held_while_hosted_and_found_by_the_next_host() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&first).await;
    let directory = hosted(dure_home.path()).join(organization.as_str());

    let second_opener = TeamStore::open(&directory, organization.clone(), quiet_ports()).await;
    assert!(
        matches!(second_opener, Err(StoreError::InUse)),
        "{second_opener:?}"
    );

    first.close().await;
    assert!(matches!(
        first
            .ask(&organization, proven(Attested::No), conversations())
            .await,
        Err(TeamHostError::Closed)
    ));
    assert!(matches!(
        first.create(client(), founding()).await,
        Err(TeamHostError::Closed)
    ));
    drop(first);

    let next = host(dure_home.path(), fixed(NOW)).await;
    served(
        next.ask(&organization, proven(Attested::No), conversations())
            .await,
        "the next host serves what the last one kept",
    );
    next.close().await;
    TeamStore::open(&directory, organization, quiet_ports())
        .await
        .expect("a closed organization is free")
        .close()
        .await
        .unwrap();
}

/// A directory is opened only as the organization it is named for. One
/// that holds another organization's file is refused, and the others are
/// served beside it.
#[tokio::test]
async fn a_directory_is_pinned_to_the_organization_it_is_named_for() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let harbor = organization(&first).await;
    let quay = organization(&first).await;
    first.close().await;
    drop(first);

    let team_home = hosted(dure_home.path());
    let impostor = OrgId::new("org-impostor").unwrap();
    fs::create_dir(team_home.join(impostor.as_str())).unwrap();
    fs::set_permissions(
        team_home.join(impostor.as_str()),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    fs::copy(
        team_home.join(harbor.as_str()).join("team.sqlite3"),
        team_home.join(impostor.as_str()).join("team.sqlite3"),
    )
    .unwrap();
    // Neither an organization's name nor one it could be.
    fs::create_dir(team_home.join(".scratch")).unwrap();

    let host = host(dure_home.path(), fixed(NOW)).await;
    let refused = host
        .ask(&impostor, proven(Attested::No), conversations())
        .await
        .unwrap_err();
    let TeamHostError::Unavailable(why) = refused else {
        panic!("{refused:?}");
    };
    assert!(why.contains(harbor.as_str()), "{why}");
    for organization in [&harbor, &quay] {
        served(
            host.ask(organization, proven(Attested::No), conversations())
                .await,
            "an organization beside a refused one is served",
        );
    }
    let never_made = OrgId::new("org-never-made").unwrap();
    assert!(matches!(
        host.ask(&never_made, proven(Attested::No), conversations())
            .await,
        Err(TeamHostError::Unknown)
    ));
    host.close().await;
}

/// An organization's directory is its owner's alone and never a link: one
/// that is either is refused, not followed.
#[tokio::test]
async fn a_directory_others_can_read_or_a_link_is_refused() {
    let dure_home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let open = organization(&first).await;
    let shared = organization(&first).await;
    let moved = organization(&first).await;
    first.close().await;
    drop(first);

    let team_home = hosted(dure_home.path());
    fs::set_permissions(
        team_home.join(shared.as_str()),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let target = elsewhere.path().join(moved.as_str());
    fs::rename(team_home.join(moved.as_str()), &target).unwrap();
    symlink(&target, team_home.join(moved.as_str())).unwrap();

    let host = host(dure_home.path(), fixed(NOW)).await;
    for refused in [&shared, &moved] {
        let answer = host
            .ask(refused, proven(Attested::No), conversations())
            .await;
        assert!(
            matches!(answer, Err(TeamHostError::Unavailable(_))),
            "{refused}: {answer:?}"
        );
    }
    served(
        host.ask(&open, proven(Attested::No), conversations()).await,
        "the owner-only directory is served",
    );
    host.close().await;
}

/// The home of every organization is the owner's alone too. One that others
/// can read is not read: nothing in it is served, and nothing is made in it.
#[tokio::test]
async fn a_team_home_others_can_read_serves_nothing() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&first).await;
    first.close().await;
    drop(first);
    fs::set_permissions(
        dure_home.path().join("team"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let host = host(dure_home.path(), fixed(NOW)).await;
    assert!(matches!(
        host.ask(&organization, proven(Attested::No), conversations())
            .await,
        Err(TeamHostError::Unavailable(_))
    ));
    assert!(matches!(
        host.create(client(), founding()).await,
        Err(TeamHostError::Storage(_))
    ));
    host.close().await;
}

/// The transport says who asks; the host says when. A member's device is
/// no backend and acts for no agent.
#[test]
fn a_caller_is_what_the_transport_proved_at_the_hosts_time() {
    let device = dure_team::id::DeviceId::new("mdev-mina").unwrap();
    let signed_in = Proven {
        principal: mina(),
        device: Some(device.clone()),
        attested: Attested::Present,
    };
    assert_eq!(
        signed_in.at(NOW),
        dure_team::host::Caller {
            principal: mina(),
            device: Some(device),
            home: None,
            acting: None,
            context: Context {
                now_ms: NOW,
                attested: Attested::Present,
            },
        }
    );
    assert_eq!(proven(Attested::No).at(NOW).context.attested, Attested::No);
}

/// An organization another process still had when hosting began costs one
/// try, not the organization: it is opened when it is next asked for.
#[tokio::test]
async fn an_organization_that_could_not_be_opened_is_opened_when_next_asked_for() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&first).await;
    first.close().await;
    drop(first);
    let directory = hosted(dure_home.path()).join(organization.as_str());
    let elsewhere = TeamStore::open(&directory, organization.clone(), quiet_ports())
        .await
        .unwrap();

    let host = host(dure_home.path(), fixed(NOW)).await;
    let answer = host
        .ask(&organization, proven(Attested::No), conversations())
        .await;
    assert!(
        matches!(&answer, Err(TeamHostError::Unavailable(why)) if why.contains("open elsewhere")),
        "{answer:?}"
    );
    elsewhere.close().await.unwrap();
    served(
        host.ask(&organization, proven(Attested::No), conversations())
            .await,
        "an organization let go of is opened",
    );
    host.close().await;
}

/// The desktop app keeps what it holds as a member beside the hosted
/// organizations (#1422). None of it is taken for an organization, and
/// nothing of it is touched.
#[tokio::test]
async fn what_the_app_keeps_as_a_member_is_no_hosted_organization() {
    let dure_home = tempfile::tempdir().unwrap();
    let team_home = dure_home.path().join("team");
    for (name, mode) in [("", 0o700), ("organizations", 0o700), ("qa-keys", 0o700)] {
        let directory = team_home.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::write(team_home.join("organizations").join("record"), b"kept").unwrap();

    let host = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&host).await;
    for name in ["organizations", "qa-keys"] {
        let not_one = OrgId::new(name).unwrap();
        assert!(matches!(
            host.ask(&not_one, proven(Attested::No), conversations())
                .await,
            Err(TeamHostError::Unknown)
        ));
    }
    served(
        host.ask(&organization, proven(Attested::No), conversations())
            .await,
        "the hosted organization is served",
    );
    host.close().await;
    assert_eq!(
        fs::read(team_home.join("organizations").join("record")).unwrap(),
        b"kept"
    );
}

/// A directory is made only for an organization that never had one: one
/// that is there is never taken over.
#[test]
fn a_directory_is_never_made_twice() {
    let dure_home = tempfile::tempdir().unwrap();
    let home = TeamHome::in_dure_home(dure_home.path());
    let organization = OrgId::new("org-harbor").unwrap();
    let directory = home.make(&organization).unwrap();
    fs::write(directory.join("team.sqlite3"), b"kept").unwrap();

    assert!(home.make(&organization).is_err());
    assert_eq!(fs::read(directory.join("team.sqlite3")).unwrap(), b"kept");
}
