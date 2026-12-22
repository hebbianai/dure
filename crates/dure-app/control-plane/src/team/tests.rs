//! The host with real stores, in disposable homes, under the real host lock.

use std::fs;
use std::ops::Deref;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dure_team::conversation::Visibility;
use dure_team::host::{Command, FEATURES, Founding, Newcomer, Query, Refusal, Route};
use dure_team::id::{ClientId, DeviceKind, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::PublicKey;
use dure_team::memory::{MemoryHost, NoKeys, PlainCursors};
use dure_team::policy::{Attested, Context, Policy};
use dure_team_sqlite::{Ports, StoreError, TeamStore};

use super::home::TeamHome;
use super::host::{Proven, TeamHost, TeamHostError};
use super::ports::Clock;
use crate::phone_hub::HostLock;
use crate::phone_hub::test_support::host_lock;

mod gate;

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

fn proven() -> Proven {
    Proven {
        principal: mina(),
        device: None,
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
        cursors: Box::new(PlainCursors),
        route: route(),
        features: FEATURES,
        test_keys: false,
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
    let caller = proven();
    let as_contract = dure_team::host::Caller {
        principal: caller.principal.clone(),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    };

    let ran = host
        .run(&organization, caller.clone(), create_channel())
        .await
        .unwrap();
    assert_eq!(ran, contract.run(&policy, &as_contract, &create_channel()));
    let asked = host
        .ask(&organization, caller, &[], conversations())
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
        host.run(&organization, proven(), create_channel()).await,
        "the host serves it",
    );
    served(
        host.ask(&organization, proven(), &[], conversations())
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
            .ask(&organization, proven(), &[], conversations())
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
        next.ask(&organization, proven(), &[], conversations())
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
    let impostor = OrgId::new(format!("org-{}", "1f".repeat(16))).unwrap();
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
        .ask(&impostor, proven(), &[], conversations())
        .await
        .unwrap_err();
    let TeamHostError::Unopened(error) = refused else {
        panic!("{refused:?}");
    };
    let why = error.to_string();
    assert!(why.contains(harbor.as_str()), "{why}");
    for organization in [&harbor, &quay] {
        served(
            host.ask(organization, proven(), &[], conversations()).await,
            "an organization beside a refused one is served",
        );
    }
    let never_made = OrgId::new(format!("org-{}", "0e".repeat(16))).unwrap();
    assert!(matches!(
        host.ask(&never_made, proven(), &[], conversations()).await,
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
        let answer = host.ask(refused, proven(), &[], conversations()).await;
        assert!(
            matches!(answer, Err(TeamHostError::Unavailable(_))),
            "{refused}: {answer:?}"
        );
    }
    served(
        host.ask(&open, proven(), &[], conversations()).await,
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
        host.ask(&organization, proven(), &[], conversations())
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
/// no backend and acts for no agent, and what it sends unsigned is never
/// attested, whoever it is.
#[test]
fn a_caller_is_what_the_transport_proved_at_the_hosts_time() {
    let device = dure_team::id::DeviceId::new("mdev-mina").unwrap();
    let signed_in = Proven {
        principal: mina(),
        device: Some(device.clone()),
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
                attested: Attested::No,
            },
        }
    );
    assert_eq!(proven().at(NOW).context.attested, Attested::No);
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
        .ask(&organization, proven(), &[], conversations())
        .await;
    assert!(
        matches!(&answer, Err(TeamHostError::Unopened(StoreError::InUse))),
        "{answer:?}"
    );
    // The backend's log tells this from a store that is broken.
    let told = crate::backend_log::take_recorded();
    let opening = told
        .iter()
        .find(|event| event.name() == "team_store_failed");
    let opening = opening.expect("a store that did not open is in the log");
    assert_eq!(opening.field("step"), Some(&"open".into()));
    assert_eq!(opening.field("reason"), Some(&"in_use".into()));
    elsewhere.close().await.unwrap();
    served(
        host.ask(&organization, proven(), &[], conversations())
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
            host.ask(&not_one, proven(), &[], conversations()).await,
            Err(TeamHostError::Unknown)
        ));
    }
    served(
        host.ask(&organization, proven(), &[], conversations())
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
    let organization = OrgId::new(format!("org-{}", "5a".repeat(16))).unwrap();
    let directory = home.make(&organization).unwrap();
    fs::write(directory.join("team.sqlite3"), b"kept").unwrap();

    assert!(home.make(&organization).is_err());
    assert_eq!(fs::read(directory.join("team.sqlite3")).unwrap(), b"kept");
}

/// Only an id spelled as this host makes them names an organization kept
/// here. On a disk that does not tell letter cases apart, another spelling
/// of a kept id would otherwise find it.
#[test]
fn only_an_id_this_host_makes_is_looked_for() {
    let dure_home = tempfile::tempdir().unwrap();
    let home = TeamHome::in_dure_home(dure_home.path());
    let (made, _) = home.make_new().unwrap();
    assert!(super::home::minted(&made));
    let spelled = OrgId::new(made.as_str().to_uppercase().replacen("ORG", "org", 1)).unwrap();
    let named = OrgId::new("org-harbor").unwrap();
    assert!(!super::home::minted(&spelled));
    assert!(!super::home::minted(&named));
    // Made by hand, as any program of the owner's could.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(hosted(dure_home.path()).join(named.as_str()))
        .unwrap();
    assert!(home.make(&named).is_err());
    for other in [&spelled, &named] {
        assert!(matches!(
            home.directory_of(other),
            Err(super::home::NotKept::Missing)
        ));
    }
    assert_eq!(home.kept().unwrap(), vec![made]);
}

/// What a deleted organization's directory leaves while it is removed.
fn tombstones(dure_home: &Path) -> Vec<String> {
    fs::read_dir(hosted(dure_home))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(".deleted-"))
        .collect()
}

/// A delete that stopped right after its rename leaves the store in a
/// tombstone: no host opens, lists or serves it as an organization, and
/// the next host takes it away when hosting opens and when it lists.
#[tokio::test]
async fn a_delete_that_stopped_half_way_leaves_nothing_to_open() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&first).await;
    first.close().await;
    drop(first);
    let home = TeamHome::in_dure_home(dure_home.path());
    let directory = home.directory_of(&organization).unwrap();
    let tombstone = home.retire(&directory, &organization).unwrap();
    assert!(
        tombstone.join("team.sqlite3").exists(),
        "the store is in it"
    );

    let next = host(dure_home.path(), fixed(NOW)).await;
    assert!(
        tombstones(dure_home.path()).is_empty(),
        "opening took it away"
    );
    assert!(next.list().await.unwrap().is_empty());
    assert!(matches!(
        next.ask(&organization, proven(), &[], conversations())
            .await,
        Err(TeamHostError::Unknown)
    ));
    // One left while this host runs goes when it next lists.
    let later = hosted(dure_home.path()).join(".deleted-org-later-00");
    fs::DirBuilder::new().mode(0o700).create(&later).unwrap();
    fs::write(later.join("team.sqlite3"), b"kept").unwrap();
    assert!(next.list().await.unwrap().is_empty());
    assert!(
        tombstones(dure_home.path()).is_empty(),
        "listing took it away"
    );
    next.close().await;
}

/// Keys that sign with Ed25519, as a member's app does. The host checks
/// them with `ring`, as it checks every member's.
#[derive(Default)]
struct Seeds(std::collections::BTreeMap<PublicKey, [u8; 32]>);

impl Seeds {
    fn make(&mut self, seed: u8) -> PublicKey {
        use ring::signature::KeyPair as _;
        let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
        let key = PublicKey::from_bytes(public).expect("a key like any other");
        self.0.insert(key, [seed; 32]);
        key
    }
}

impl dure_team::identity::IdentityKeys for Seeds {
    fn verify(
        &self,
        _: &PublicKey,
        _: &dure_team::identity::SigningInput,
        _: &dure_team::identity::Signature,
    ) -> bool {
        unreachable!("only the host checks")
    }

    fn sign(
        &self,
        key: &PublicKey,
        input: &dure_team::identity::SigningInput,
    ) -> Result<dure_team::identity::Signature, dure_team::identity::KeyUnavailable> {
        let seed = self.0.get(key).ok_or(dure_team::identity::KeyUnavailable)?;
        let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(seed).unwrap();
        let signed: [u8; 64] = pair.sign(input.as_bytes()).as_ref().try_into().unwrap();
        Ok(dure_team::identity::Signature::new(signed))
    }
}

/// What Mina's app sends to seal what was created, signed by her keys, with
/// her there, and the attestation of the command frame it travels in.
fn sealing(
    created: &super::host::Created,
    founding: &Founding,
    seeds: &Seeds,
    presence: bool,
) -> super::attested::SignedCommand {
    let (certificate, device_certificate) = founder_certificates(created, founding, seeds);
    let command = Command::Seal {
        certificate: Box::new(certificate),
        device_certificate: Box::new(device_certificate),
    };
    let device_key = &founding.root.device_key;
    signed_command(created, command, seeds, device_key, presence)
}

/// The first entry of the membership log that Mina's keys sign, and her
/// word on her device. Ed25519 signs alike every time, so these are what
/// sealed the organization.
fn founder_certificates(
    created: &super::host::Created,
    founding: &Founding,
    seeds: &Seeds,
) -> (
    dure_team::identity::LogEntry,
    dure_team::identity::DeviceCertificate,
) {
    use dure_team::identity::{Entry, LogHead, Member, MemberDevice, Signed};
    let organization = &created.organization;
    let root = &founding.root;
    let certificate = Signed::sign(
        Entry {
            seq: 1,
            prev: LogHead::START.hash,
            change: dure_team::identity::Change::Member {
                by: created.principal.clone(),
                member: Member {
                    principal: created.principal.clone(),
                    person_key: root.person_key,
                    role: dure_team::id::RoleName::new("organization.owner").unwrap(),
                    handle: created.handle.clone(),
                    display_name: root.display_name.clone(),
                },
            },
        },
        organization,
        seeds,
        &root.person_key,
    )
    .expect("signed");
    let device_certificate = Signed::sign(
        MemberDevice {
            principal: created.principal.clone(),
            device: created.device.clone(),
            device_key: root.device_key,
            device_kind: root.device_kind.clone(),
            keystore_class: root.keystore_class.clone(),
        },
        organization,
        seeds,
        &root.person_key,
    )
    .expect("signed");
    (certificate, device_certificate)
}

/// A command frame carrying `command`, attested by the founder's device.
fn signed_command(
    created: &super::host::Created,
    command: Command,
    seeds: &Seeds,
    device_key: &PublicKey,
    presence: bool,
) -> super::attested::SignedCommand {
    use dure_team::identity::{Attestation, SentCommand};
    let organization = &created.organization;
    let frame = serde_json::to_vec(&serde_json::json!({
        "frame": "command",
        "requires": ["members.v1"],
        "document": command,
    }))
    .unwrap();
    let client_id = client();
    let sent = SentCommand {
        organization,
        client_id: &client_id,
        bytes: &frame,
    };
    let attestation = Attestation::sign(&sent, created.device.clone(), presence, seeds, device_key)
        .expect("signed");
    super::attested::SignedCommand::read(client_id, frame, attestation).expect("a command")
}

fn signing_founding(seeds: &mut Seeds) -> Founding {
    let mut founding = founding();
    founding.root.person_key = seeds.make(11);
    founding.root.device_key = seeds.make(12);
    founding
}

fn states(listed: &[super::host::Listed]) -> Vec<super::host::State> {
    listed.iter().map(|listed| listed.state.clone()).collect()
}

/// Mina founds Harbor and seals it from her device with real signatures,
/// which the host checks with Ed25519 in the transaction that decides the
/// seal. A seal whose attestation was changed after it was signed is
/// refused, and leaves Harbor unsealed.
#[tokio::test]
async fn an_organization_is_founded_and_sealed_by_what_its_founder_signed() {
    use super::host::State;
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    assert_eq!(states(&host.list().await.unwrap()), vec![State::Unsealed]);

    let mut changed = sealing(&created, &founding, &seeds, false);
    changed.attestation.presence = true;
    let refused = host.seal(&created.organization, changed).await.unwrap();
    assert!(
        matches!(refused, Err(Refusal::InvalidSignature(_))),
        "{refused:?}"
    );
    let without_her = sealing(&created, &founding, &seeds, false);
    let refused = host.seal(&created.organization, without_her).await.unwrap();
    assert!(matches!(refused, Err(Refusal::Denied(_))), "{refused:?}");
    assert_eq!(states(&host.list().await.unwrap()), vec![State::Unsealed]);

    let sealed = sealing(&created, &founding, &seeds, true);
    let sealed = host.seal(&created.organization, sealed).await.unwrap();
    assert_eq!(sealed, Ok(dure_team::host::Reply::Done));
    let listed = host.list().await.unwrap();
    assert_eq!(states(&listed), vec![State::Active]);
    assert_eq!(listed[0].name.as_deref(), Some("Harbor"));
    host.close().await;
}

/// An organization hosted here does for its members what the contract offers
/// them, and nothing else: its owner asks for the audit, which is theirs to
/// read, and is told that this host does not offer it.
#[tokio::test]
async fn an_organization_hosted_here_offers_what_the_contract_does() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    let sealed = sealing(&created, &founding, &seeds, true);
    let sealed = host.seal(&created.organization, sealed).await.unwrap();
    assert_eq!(sealed, Ok(dure_team::host::Reply::Done));

    let ask = async |query| {
        let mina = Proven {
            principal: created.principal.clone(),
            device: Some(created.device.clone()),
        };
        host.ask(&created.organization, mina, &[], query)
            .await
            .unwrap()
    };
    let hello = match ask(Query::Hello).await {
        Ok(dure_team::host::Answer::Hello(hello)) => hello,
        other => panic!("greeted: {other:?}"),
    };
    assert_eq!(hello.features, FEATURES);
    let audit = ask(Query::Audit { after: 0, limit: 1 }).await;
    let feature = "audit.v1".to_string();
    assert_eq!(audit, Err(Refusal::FeatureMissing { feature }));
    host.close().await;
}

/// The same request of the app founds one organization, however often it
/// is sent; another founds another.
#[tokio::test]
async fn the_same_request_founds_one_organization() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let asked = client();
    let first = host
        .create(asked.clone(), founding())
        .await
        .unwrap()
        .unwrap();
    let again = host.create(asked, founding()).await.unwrap().unwrap();
    assert_eq!(again, first);
    let other = host.create(client(), founding()).await.unwrap().unwrap();
    assert_ne!(other.organization, first.organization);
    assert_eq!(host.list().await.unwrap().len(), 2);
    host.close().await;
}

/// Any program of the home owner can ask for an organization, so a host
/// keeps a bounded number of them.
#[tokio::test]
async fn a_host_keeps_a_bounded_number_of_organizations() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    for _ in 0..super::host::MAX_HOSTED {
        organization(&host).await;
    }
    assert!(matches!(
        host.create(client(), founding()).await,
        Err(TeamHostError::TooMany)
    ));
    host.close().await;
}

/// An organization nobody sealed within ten minutes of asking is deleted
/// before the next is made or the list is read, and the home audit says
/// so. A sealed one stays.
#[tokio::test]
async fn an_unsealed_organization_that_waited_too_long_is_deleted() {
    use std::sync::atomic::{AtomicI64, Ordering};
    let dure_home = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(NOW));
    let clock: Clock = Arc::new({
        let now = Arc::clone(&now);
        move || now.load(Ordering::Relaxed)
    });
    let host = host(dure_home.path(), clock).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let kept = host
        .create(client(), founding.clone())
        .await
        .unwrap()
        .unwrap();
    let sealed = sealing(&kept, &founding, &seeds, true);
    host.seal(&kept.organization, sealed)
        .await
        .unwrap()
        .unwrap();
    let waiting = organization(&host).await;

    now.store(NOW + dure_team::host::SEAL_WITHIN_MS, Ordering::Relaxed);
    assert_eq!(host.list().await.unwrap().len(), 2);
    now.store(NOW + dure_team::host::SEAL_WITHIN_MS + 1, Ordering::Relaxed);
    let listed = host.list().await.unwrap();
    let organizations: Vec<_> = listed.iter().map(|listed| &listed.organization).collect();
    assert_eq!(organizations, vec![&kept.organization]);
    assert!(!hosted(dure_home.path()).join(waiting.as_str()).exists());
    let audit = fs::read_to_string(dure_home.path().join("team/home-audit.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let said: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row["operation"].as_str().unwrap(),
                row["organization"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        said,
        vec![
            ("create", kept.organization.as_str()),
            ("seal", kept.organization.as_str()),
            ("create", waiting.as_str()),
            ("expire", waiting.as_str()),
        ]
    );
    host.close().await;
}

/// Members reach an organization only through the hub. Without a route
/// none is served and none is made; with one again, each is served.
#[tokio::test]
async fn without_a_route_nothing_is_hosted_or_made() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&host).await;

    host.set_route(None).await;
    assert!(matches!(
        host.ask(&organization, proven(), &[], conversations())
            .await,
        Err(TeamHostError::NoRoute)
    ));
    assert!(matches!(
        host.create(client(), founding()).await,
        Err(TeamHostError::NoRoute)
    ));
    host.set_route(Some(route())).await;
    served(
        host.ask(&organization, proven(), &[], conversations())
            .await,
        "served again",
    );
    host.close().await;
}

/// Deleting takes an organization away whole, needs no key, and says so in
/// the home audit. Then it is no longer hosted.
#[tokio::test]
async fn delete_takes_an_organization_away() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&host).await;
    host.delete(&organization).await.unwrap();
    assert!(
        !hosted(dure_home.path())
            .join(organization.as_str())
            .exists()
    );
    assert!(
        tombstones(dure_home.path()).is_empty(),
        "the tombstone went too"
    );
    assert!(matches!(
        host.ask(&organization, proven(), &[], conversations())
            .await,
        Err(TeamHostError::Unknown)
    ));
    assert!(matches!(
        host.delete(&organization).await,
        Err(TeamHostError::Unknown)
    ));
    let audit = fs::read_to_string(dure_home.path().join("team/home-audit.jsonl")).unwrap();
    assert_eq!(audit.lines().count(), 2, "{audit}");
    assert!(audit.lines().last().unwrap().contains("\"delete\""));
    host.close().await;
}

/// A sealed organization whose store does not open now (another process
/// still has it, or it is newer or broken) is never taken for one whose
/// making stopped, however long ago it was asked for.
#[tokio::test]
async fn a_sealed_organization_that_does_not_open_is_never_swept() {
    use std::sync::atomic::{AtomicI64, Ordering};
    let dure_home = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(NOW));
    let clock: Clock = Arc::new({
        let now = Arc::clone(&now);
        move || now.load(Ordering::Relaxed)
    });
    let first = host(dure_home.path(), Arc::clone(&clock)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = first
        .create(client(), founding.clone())
        .await
        .unwrap()
        .unwrap();
    let sealed = sealing(&created, &founding, &seeds, true);
    first
        .seal(&created.organization, sealed)
        .await
        .unwrap()
        .unwrap();
    first.close().await;
    drop(first);
    let directory = hosted(dure_home.path()).join(created.organization.as_str());
    let elsewhere = TeamStore::open(&directory, created.organization.clone(), quiet_ports())
        .await
        .unwrap();

    now.store(NOW + 2 * dure_team::host::SEAL_WITHIN_MS, Ordering::Relaxed);
    let host = host(dure_home.path(), clock).await;
    let listed = host.list().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(
        matches!(listed[0].state, super::host::State::Unavailable(_)),
        "{listed:?}"
    );
    assert!(directory.join("team.sqlite3").is_file());
    host.close().await;
    elsewhere.close().await.unwrap();
}

/// The app asked, and the backend stopped before the organization held
/// anything, so nobody was answered. Asked again, it is made again.
#[tokio::test]
async fn a_creation_that_stopped_half_way_is_made_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let asked = client();
    let home = TeamHome::in_dure_home(dure_home.path());
    let (stopped, directory) = home.make_new().unwrap();
    let created = super::home::Created {
        client_id: asked.clone(),
        at_ms: NOW,
    };
    home.record_created(&directory, &created).unwrap();

    let made = host.create(asked, founding()).await.unwrap().unwrap();
    assert_ne!(made.organization, stopped);
    assert!(!directory.exists());
    assert_eq!(host.list().await.unwrap().len(), 1);
    host.close().await;
}

/// The local socket carries a seal and nothing else: another command a
/// device signed goes through the hub, where members are.
#[tokio::test]
async fn only_a_seal_is_carried_as_one() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host
        .create(client(), founding.clone())
        .await
        .unwrap()
        .unwrap();
    let sealed = sealing(&created, &founding, &seeds, true);
    host.seal(&created.organization, sealed)
        .await
        .unwrap()
        .unwrap();

    let other = signed_command(
        &created,
        create_channel(),
        &seeds,
        &founding.root.device_key,
        true,
    );
    assert!(matches!(
        host.seal(&created.organization, other).await,
        Err(TeamHostError::NotThe("seal"))
    ));
    host.close().await;
}

/// The home owner freezes Harbor with no key, as often as they like, and the
/// home audit says so each time. While it is frozen a command its owner's
/// device signed is refused `frozen` and a question is answered. Only an
/// unfreeze is carried as one, and only with Mina there does it open Harbor
/// again (D0 6).
#[tokio::test]
async fn the_home_owner_freezes_and_an_owner_who_is_there_unfreezes() {
    use super::host::State;
    use dure_team::host::Reply;
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    let sealed = sealing(&created, &founding, &seeds, true);
    let sealed = host.seal(&created.organization, sealed).await.unwrap();
    assert_eq!(sealed, Ok(Reply::Done));
    let organization = &created.organization;
    let key = &founding.root.device_key;
    let mina = || Proven {
        principal: created.principal.clone(),
        device: Some(created.device.clone()),
    };

    host.freeze(organization).await.unwrap();
    host.freeze(organization).await.unwrap();
    let frozen = || vec![State::Frozen { freeze: 1 }];
    assert_eq!(states(&host.list().await.unwrap()), frozen());
    let leave = Command::Leave {
        conversation: dure_team::id::ResourceId::new("cnv-general").unwrap(),
    };
    let signed = signed_command(&created, leave.clone(), &seeds, key, true);
    let refused = host.run_signed(organization, signed).await.unwrap();
    assert_eq!(refused, Err(Refusal::Frozen));
    let asked = host.ask(organization, mina(), &[], conversations()).await;
    assert!(matches!(asked, Ok(Ok(_))), "{asked:?}");

    let other = signed_command(&created, leave.clone(), &seeds, key, true);
    assert!(matches!(
        host.unfreeze(organization, other).await,
        Err(TeamHostError::NotThe("unfreeze"))
    ));
    let unfreeze = Command::Unfreeze { freeze: 1 };
    let without_her = signed_command(&created, unfreeze.clone(), &seeds, key, false);
    let refused = host.unfreeze(organization, without_her).await.unwrap();
    assert!(matches!(refused, Err(Refusal::Denied(_))), "{refused:?}");
    assert_eq!(states(&host.list().await.unwrap()), frozen());

    let with_her = signed_command(&created, unfreeze, &seeds, key, true);
    let unfrozen = host.unfreeze(organization, with_her).await.unwrap();
    assert_eq!(unfrozen, Ok(Reply::Done));
    assert_eq!(states(&host.list().await.unwrap()), vec![State::Active]);

    let audit = fs::read_to_string(dure_home.path().join("team/home-audit.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let operations: Vec<&str> = rows
        .iter()
        .map(|row| row["operation"].as_str().unwrap())
        .collect();
    assert_eq!(
        operations,
        ["create", "seal", "freeze", "freeze", "unfreeze"],
        "{audit}"
    );
    // What her device signed names it, and her, as the store has them.
    let by = serde_json::json!({ "device": created.device, "principal": created.principal });
    for row in [&rows[1], &rows[4]] {
        assert_eq!(row["by"], by, "{row}");
    }
    for row in [&rows[0], &rows[2], &rows[3]] {
        assert!(row.get("by").is_none(), "{row}");
    }
    let unknown = OrgId::new(format!("org-{}", "0".repeat(32))).unwrap();
    assert!(matches!(
        host.freeze(&unknown).await,
        Err(TeamHostError::Unknown)
    ));
    host.close().await;
}

/// An unfreeze answers one freeze. Mina's unfreeze of the first, sent again
/// after the home owner froze Harbor a second time, opens nothing: Harbor
/// stays frozen, and only an unfreeze of the second opens it (lead review
/// of #1514).
#[tokio::test]
async fn an_unfreeze_sent_again_opens_no_later_freeze() {
    use super::host::State;
    use dure_team::host::Reply;
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    let sealed = sealing(&created, &founding, &seeds, true);
    host.seal(&created.organization, sealed)
        .await
        .unwrap()
        .unwrap();
    let organization = &created.organization;
    let key = &founding.root.device_key;
    let signed = |freeze| {
        let unfreeze = Command::Unfreeze { freeze };
        signed_command(&created, unfreeze, &seeds, key, true)
    };

    host.freeze(organization).await.unwrap();
    let first = signed(1);
    // The same bytes and the same attestation, as whoever kept them sends them.
    let again = super::attested::SignedCommand::read(
        first.client_id.clone(),
        first.bytes.clone(),
        first.attestation.clone(),
    )
    .expect("a command");
    let opened = host.unfreeze(organization, first).await.unwrap();
    assert_eq!(opened, Ok(Reply::Done));
    host.freeze(organization).await.unwrap();
    let replayed = host.unfreeze(organization, again).await.unwrap();
    assert_eq!(replayed, Err(Refusal::FreezeMismatch { freeze: 2 }));
    let listed = states(&host.list().await.unwrap());
    assert_eq!(listed, vec![State::Frozen { freeze: 2 }]);

    let second = host.unfreeze(organization, signed(2)).await.unwrap();
    assert_eq!(second, Ok(Reply::Done));
    assert_eq!(states(&host.list().await.unwrap()), vec![State::Active]);
    host.close().await;
}

/// An unfreeze that names no freeze is no command: it does not read.
#[test]
fn an_unfreeze_that_names_no_freeze_does_not_read() {
    use dure_team::identity::{Attestation, SentCommand};
    let mut seeds = Seeds::default();
    let key = seeds.make(12);
    let organization = OrgId::new(format!("org-{}", "1".repeat(32))).unwrap();
    let frame = serde_json::to_vec(&serde_json::json!({
        "frame": "command",
        "requires": [],
        "document": { "do": "unfreeze" },
    }))
    .unwrap();
    let client_id = client();
    let sent = SentCommand {
        organization: &organization,
        client_id: &client_id,
        bytes: &frame,
    };
    let device = dure_team::id::DeviceId::new("mdev-mina").unwrap();
    let attestation = Attestation::sign(&sent, device, true, &seeds, &key).expect("signed");
    let read = super::attested::SignedCommand::read(client_id, frame, attestation);
    assert!(read.is_err());
}

/// A freeze is never kept from an incident: with no route, as when the hub
/// is off or its home a copy, the home owner still freezes Harbor, and it is
/// frozen once it is hosted again (lead review of #1514).
#[tokio::test]
async fn a_freeze_needs_no_route() {
    use super::host::State;
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    let organization = organization(&host).await;
    host.set_route(None).await;
    host.freeze(&organization).await.unwrap();
    host.set_route(Some(route())).await;
    let listed = states(&host.list().await.unwrap());
    assert_eq!(listed, vec![State::Frozen { freeze: 1 }]);
    host.close().await;
}

/// A creation that stopped half way takes no place of its own when it is
/// asked for again: a full host makes it again in the place it held.
#[tokio::test]
async fn a_creation_made_again_takes_the_place_it_held() {
    let dure_home = tempfile::tempdir().unwrap();
    let host = host(dure_home.path(), fixed(NOW)).await;
    for _ in 1..super::host::MAX_HOSTED {
        organization(&host).await;
    }
    let asked = client();
    let home = TeamHome::in_dure_home(dure_home.path());
    let (_, directory) = home.make_new().unwrap();
    let created = super::home::Created {
        client_id: asked.clone(),
        at_ms: NOW,
    };
    home.record_created(&directory, &created).unwrap();

    host.create(asked, founding()).await.unwrap().unwrap();
    assert_eq!(host.list().await.unwrap().len(), super::host::MAX_HOSTED);
    host.close().await;
}

/// A founder whose keys are in a plain file seals Harbor only on a host
/// started for a test (D0 section 7, ruling 12). On any other host what her
/// device signs proves nothing, and the seal, which needs her presence, is
/// refused.
#[tokio::test]
async fn a_founder_with_keys_in_a_file_seals_only_on_a_host_that_takes_test_keys() {
    for test_keys in [false, true] {
        let dure_home = tempfile::tempdir().unwrap();
        let lock = host_lock(dure_home.path());
        let home = TeamHome::in_dure_home(dure_home.path());
        // Without them, the host is the one `open` makes: this test process
        // was not started for a test of keys in a file.
        assert!(std::env::var_os("DURE_TEAM_QA_KEYS").is_none());
        let host = TeamHost::open(home, &lock, fixed(NOW));
        let host = if test_keys {
            host.with_test_keys(true)
        } else {
            host
        };
        host.set_route(Some(route())).await;
        let mut seeds = Seeds::default();
        let mut founding = signing_founding(&mut seeds);
        founding.root.keystore_class = KeystoreClass::new(KeystoreClass::FILE).expect("a class");
        let created = host.create(client(), founding.clone()).await;
        let created = created.expect("hosted").expect("founded");
        let sealed = sealing(&created, &founding, &seeds, true);
        let sealed = host.seal(&created.organization, sealed).await.unwrap();
        let expected = if test_keys {
            Ok(dure_team::host::Reply::Done)
        } else {
            Err(Refusal::from(
                dure_team::policy::DenyReason::NeedsAttestation,
            ))
        };
        assert_eq!(sealed, expected, "test keys {test_keys}");
        host.close().await;
    }
}

/// Where the key that seals `dure_home`'s watch cursors is kept.
fn cursor_key(dure_home: &Path) -> PathBuf {
    hosted(dure_home).join("cursor-key")
}

/// A watcher goes on from its cursor after the host restarts on the same
/// home, with no gap: the key that seals cursors is kept there, made once,
/// as 32 bytes only its owner reads.
#[tokio::test]
async fn a_watch_goes_on_from_its_cursor_after_the_host_restarts() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = host(dure_home.path(), fixed(NOW)).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = first.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    let sealed = sealing(&created, &founding, &seeds, true);
    let sealed = first.seal(&created.organization, sealed).await.unwrap();
    assert_eq!(sealed, Ok(dure_team::host::Reply::Done));
    let mina = || Proven {
        principal: created.principal.clone(),
        device: Some(created.device.clone()),
    };
    let watched = first.watch_page(&created.organization, mina(), None, &[]);
    let watched = watched.await.unwrap().expect("watched");
    assert!(watched.gap, "a first watch is a gap");
    first.close().await;
    drop(first);

    let again = host(dure_home.path(), fixed(NOW)).await;
    let cursor = Some(watched.cursor);
    let resumed = again.watch_page(&created.organization, mina(), cursor, &[]);
    let resumed = resumed.await.unwrap().expect("watched");
    assert!(!resumed.gap, "the cursor opened after the restart");
    let key = fs::symlink_metadata(cursor_key(dure_home.path())).unwrap();
    assert!(key.is_file());
    assert_eq!(key.len(), 32);
    assert_eq!(key.permissions().mode() & 0o777, 0o600);
    again.close().await;
}

/// A key file that does not read as a key is replaced, with a line in the
/// log: the cursors sealed before no longer open, and their watchers start
/// again with a gap. The new key is kept from then on, and a link is
/// replaced, never written through.
#[tokio::test]
async fn a_cursor_key_that_does_not_read_is_replaced() {
    type Spoil = fn(&Path, &Path);
    let spoils: [(&str, Spoil); 6] = [
        ("empty", |key, _| fs::write(key, b"").unwrap()),
        ("short", |key, _| fs::write(key, [7_u8; 31]).unwrap()),
        ("long", |key, _| fs::write(key, [7_u8; 33]).unwrap()),
        ("open to others", |key, _| {
            fs::set_permissions(key, fs::Permissions::from_mode(0o644)).unwrap();
        }),
        ("a link", |key, aside| {
            fs::copy(key, aside).unwrap();
            fs::remove_file(key).unwrap();
            std::os::unix::fs::symlink(aside, key).unwrap();
        }),
        ("a directory", |key, _| {
            fs::remove_file(key).unwrap();
            fs::create_dir(key).unwrap();
        }),
    ];
    for (how, spoil) in spoils {
        let dure_home = tempfile::tempdir().unwrap();
        let aside = dure_home.path().join("aside");
        let first = host(dure_home.path(), fixed(NOW)).await;
        let cursor = first.cursors().seal_for(b"mina", 7, NOW);
        first.close().await;
        drop(first);
        let key = cursor_key(dure_home.path());
        let before = fs::read(&key).unwrap();
        spoil(&key, &aside);

        let _ = crate::backend_log::take_recorded();
        let again = host(dure_home.path(), fixed(NOW)).await;
        let steps: Vec<_> = crate::backend_log::take_recorded()
            .iter()
            .filter(|event| event.field("file") == Some(&"watch_key".into()))
            .map(|event| event.field("step").cloned().unwrap_or_default())
            .collect();
        let expected: &[&str] = if how == "a directory" {
            &["read", "write"]
        } else {
            &["read"]
        };
        assert_eq!(steps, expected, "{how}");
        let opens = again.cursors().open_for(b"mina", &cursor);
        if how == "a directory" {
            // Not replaced, since a file cannot take a directory's place:
            // the host seals with a key of this run's, and still serves.
            assert_eq!(opens, None, "{how}");
            again.close().await;
            continue;
        }
        assert_eq!(
            opens, None,
            "{how}: the cursor sealed before no longer opens"
        );
        let metadata = fs::symlink_metadata(&key).unwrap();
        assert!(metadata.is_file(), "{how}");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600, "{how}");
        let after = fs::read(&key).unwrap();
        assert_eq!(after.len(), 32, "{how}");
        assert_ne!(after, before, "{how}: a new key");
        if how == "a link" {
            assert_eq!(fs::read(&aside).unwrap(), before, "never written through");
        }
        let kept = again.cursors().seal_for(b"mina", 8, NOW);
        again.close().await;
        drop(again);
        let third = host(dure_home.path(), fixed(NOW)).await;
        let opens = third.cursors().open_for(b"mina", &kept);
        assert_eq!(opens, Some((8, NOW)), "{how}: the new key is kept");
        third.close().await;
    }
}

/// One home's cursors open in that home only: each keeps a key of its own.
#[tokio::test]
async fn a_cursor_of_another_home_does_not_open() {
    let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let here = host(one.path(), fixed(NOW)).await;
    let there = host(other.path(), fixed(NOW)).await;
    let cursor = here.cursors().seal_for(b"mina", 7, NOW);
    assert_eq!(here.cursors().open_for(b"mina", &cursor), Some((7, NOW)));
    assert_eq!(there.cursors().open_for(b"mina", &cursor), None);
    let keys = [one.path(), other.path()].map(|home| fs::read(cursor_key(home)).unwrap());
    assert_ne!(keys[0], keys[1]);
    here.close().await;
    there.close().await;
}
