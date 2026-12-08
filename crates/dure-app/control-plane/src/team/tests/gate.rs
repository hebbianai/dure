//! The gate the hub's team link asks, in front of a host with real stores and
//! real Ed25519. The hub calls it on its own connection threads; blocking
//! threads of the tests' runtime stand in for them.

use dure_phone_hub::team_gate::{Reply as Frame, TeamCaller, TeamGate, TeamHello, TeamKind};
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{Founding, JoinerFrame, Reply};
use dure_team::id::{DeviceId, RoleName};
use dure_team::identity::{
    Attestation, Credential, HostFingerprint, Invitation, JoinerKeys, Opener, Random, SentCommand,
    Session, Signed,
};
use serde_json::Value;

use super::*;
use crate::team::Gate;
use crate::team::host::Created;

/// The hub's certificate, as members pinned it.
const PINNED: [u8; 32] = [3; 32];

/// Harbor, founded and sealed by Mina from her device, behind a gate.
struct Harbor {
    gate: Arc<Gate>,
    host: Arc<TeamHost>,
    created: Created,
    founding: Founding,
    seeds: Seeds,
    _lock: HostLock,
    _dure_home: tempfile::TempDir,
}

async fn harbor() -> Harbor {
    let dure_home = tempfile::tempdir().unwrap();
    let lock = host_lock(dure_home.path());
    let home = TeamHome::in_dure_home(dure_home.path());
    let host = Arc::new(TeamHost::open(home, &lock, fixed(NOW)));
    host.set_route(Some(route())).await;
    let mut seeds = Seeds::default();
    let founding = signing_founding(&mut seeds);
    let created = host.create(client(), founding.clone()).await;
    let created = created.expect("hosted").expect("founded");
    let sealing = sealing(&created, &founding, &seeds, true);
    let sealed = host.seal(&created.organization, sealing).await.unwrap();
    assert_eq!(sealed, Ok(Reply::Done));
    Harbor {
        gate: gate(&host),
        host,
        created,
        founding,
        seeds,
        _lock: lock,
        _dure_home: dure_home,
    }
}

fn gate(host: &Arc<TeamHost>) -> Arc<Gate> {
    let pinned = HostFingerprint::new(PINNED);
    Arc::new(Gate::new(
        Arc::clone(host),
        pinned,
        tokio::runtime::Handle::current(),
    ))
}

/// One TLS session with Harbor's host, as both ends derive it.
fn session(organization: &OrgId, exported: u8) -> Session {
    Session {
        organization: organization.clone(),
        host: HostFingerprint::new(PINNED),
        exported: [exported; 32],
    }
}

impl Harbor {
    /// Mina's device's credential for one session with Harbor.
    fn credential(&self, exported: u8) -> String {
        self.credential_in(&self.created, exported)
    }

    /// Her credential in an organization she `created` with the same keys.
    fn credential_in(&self, created: &Created, exported: u8) -> String {
        let opener = Opener::Device(created.device.clone());
        let session = session(&created.organization, exported);
        let key = &self.founding.root.device_key;
        let credential = Credential::sign(opener, &session, &self.seeds, key);
        credential.expect("signed").to_string()
    }

    /// The command frame Mina's device writes and the attestation that
    /// follows it, as `device` signs it for the request `client_id`.
    fn command(
        &self,
        command: &Command,
        requires: &[&str],
        client_id: &str,
        device: &DeviceId,
        presence: bool,
    ) -> (Vec<u8>, Vec<u8>) {
        let frame = serde_json::to_vec(&ToHost::Command {
            requires: requires.iter().map(ToString::to_string).collect(),
            document: command,
        })
        .unwrap();
        let client_id = ClientId::new(client_id).unwrap();
        let sent = SentCommand {
            organization: &self.created.organization,
            client_id: &client_id,
            bytes: &frame,
        };
        let key = &self.founding.root.device_key;
        let attestation = Attestation::sign(&sent, device.clone(), presence, &self.seeds, key);
        let attestation = ToHost::<Value>::Attestation(attestation.expect("signed"));
        (frame, serde_json::to_vec(&attestation).unwrap())
    }
}

/// A hello the hub has read, given to the gate on a thread of the hub's.
async fn admit(
    gate: &Arc<Gate>,
    organization: &OrgId,
    kind: TeamKind,
    token: &str,
    exported: u8,
) -> Option<Box<dyn TeamCaller>> {
    let (gate, organization, token) = (Arc::clone(gate), organization.clone(), token.to_owned());
    on_hub_thread(move || {
        gate.admit(&TeamHello {
            organization_id: organization.as_str(),
            kind,
            token: &token,
            session: &[exported; 32],
        })
    })
    .await
}

async fn on_hub_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.expect("served")
}

/// What one frame of the caller's is answered, on a thread of the hub's.
async fn call(
    caller: Box<dyn TeamCaller>,
    with: impl FnOnce(&mut dyn TeamCaller) -> Frame + Send + 'static,
) -> (Box<dyn TeamCaller>, Frame) {
    on_hub_thread(move || {
        let mut caller = caller;
        let frame = with(caller.as_mut());
        (caller, frame)
    })
    .await
}

fn read(frame: &Frame) -> FromHost<Value, Refusal> {
    let (Frame::Frame(bytes) | Frame::Refused(bytes)) = frame;
    serde_json::from_slice(bytes).expect("a frame of the host's")
}

/// The refusal a frame carries, which must end the session.
fn refusal(frame: &Frame) -> Refusal {
    match (frame, read(frame)) {
        (Frame::Refused(_), FromHost::Refused { document }) => document,
        (_, other) => panic!("not a refusal: {other:?}"),
    }
}

fn uses(frame: &Frame) -> Option<u64> {
    match (frame, read(frame)) {
        (Frame::Frame(_), FromHost::Open { uses }) => uses,
        (_, other) => panic!("not an open frame: {other:?}"),
    }
}

/// Mina's device is let in by what it signed over this very session, and
/// each hello its key opened is counted and told in the first frame.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_signed_for_this_session_is_let_in_and_counted() {
    let harbor = harbor().await;
    let organization = &harbor.created.organization;
    for (exported, counted) in [(7, 1), (8, 2), (9, 3)] {
        let token = harbor.credential(exported);
        let kind = [TeamKind::Query, TeamKind::Command][usize::from(exported % 2)];
        let caller = admit(&harbor.gate, organization, kind, &token, exported).await;
        let caller = caller.expect("admitted");
        assert_eq!(caller.id(), harbor.created.device.as_str());
        let (_, opened) = call(caller, |caller| caller.open()).await;
        assert_eq!(uses(&opened), Some(counted));
    }
    harbor.host.close().await;
}

/// To a hello it cannot prove, the host says nothing, and counts nothing:
/// a credential signed over another session, an id that is not on record,
/// a device's key where a join is asked, an organization nobody sealed or
/// one not hosted here, and a token that is not one.
#[tokio::test(flavor = "multi_thread")]
async fn the_host_says_nothing_to_a_hello_it_cannot_prove() {
    let harbor = harbor().await;
    let organization = &harbor.created.organization;
    let unsealed = harbor.host.create(client(), harbor.founding.clone()).await;
    let unsealed = unsealed.expect("hosted").expect("founded");
    let deleted = harbor.host.create(client(), harbor.founding.clone()).await;
    let deleted = deleted.expect("hosted").expect("founded");
    harbor.host.delete(&deleted.organization).await.unwrap();
    let elsewhere = {
        let opener = Opener::Device(DeviceId::new("mdev-nobody").unwrap());
        let session = session(organization, 7);
        let key = &harbor.founding.root.device_key;
        Credential::sign(opener, &session, &harbor.seeds, key)
            .unwrap()
            .to_string()
    };
    let token = harbor.credential(7);
    let in_unsealed = harbor.credential_in(&unsealed, 7);
    let in_deleted = harbor.credential_in(&deleted, 7);
    let unproved = [
        (organization, TeamKind::Query, token.as_str(), 8),
        (organization, TeamKind::Query, elsewhere.as_str(), 7),
        (organization, TeamKind::Join, token.as_str(), 7),
        (
            &unsealed.organization,
            TeamKind::Query,
            in_unsealed.as_str(),
            7,
        ),
        (
            &deleted.organization,
            TeamKind::Query,
            in_deleted.as_str(),
            7,
        ),
        (organization, TeamKind::Query, "dk1.mdev-1.00", 7),
        (organization, TeamKind::Query, "", 7),
    ];
    for (to, kind, token, exported) in unproved {
        let caller = admit(&harbor.gate, to, kind, token, exported).await;
        assert!(caller.is_none(), "{to} {kind:?} {token}");
    }
    let caller = admit(&harbor.gate, organization, TeamKind::Query, &token, 7).await;
    let (_, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(uses(&opened), Some(1), "only a proved hello is counted");
    harbor.host.close().await;
}

/// A host with no organization at all still answers no one, after the same
/// check of the hello.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_organization_admits_nobody() {
    let harbor = harbor().await;
    let token = harbor.credential(7);
    let organization = harbor.created.organization.clone();
    harbor.host.delete(&organization).await.unwrap();
    assert!(harbor.host.list().await.unwrap().is_empty());
    let caller = admit(&harbor.gate, &organization, TeamKind::Query, &token, 7).await;
    assert!(caller.is_none());
    harbor.host.close().await;
}

/// Mina asks and changes Harbor through the gate: as her device, under the
/// request id her hello named, and only with what this host speaks.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_asks_and_commands_through_the_gate() {
    let harbor = harbor().await;
    let organization = &harbor.created.organization;
    let device = harbor.created.device.clone();
    let token = harbor.credential(7);
    let admitted = admit(&harbor.gate, organization, TeamKind::Query, &token, 7).await;
    let mut caller = admitted.expect("admitted");

    let asking = serde_json::to_vec(&ToHost::Query {
        requires: vec!["conversations.read.v1".to_string()],
        document: conversations(),
    })
    .unwrap();
    let asked = asking.clone();
    let answered;
    (caller, answered) = call(caller, move |caller| caller.query(&asked)).await;
    assert!(
        matches!(
            (&answered, read(&answered)),
            (Frame::Frame(_), FromHost::Answer { .. })
        ),
        "{answered:?}"
    );

    let channel = create_channel();
    let (frame, attestation) = harbor.command(&channel, &[], "c-general", &device, false);
    let replied;
    (caller, replied) = call(caller, move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    assert!(
        matches!(
            (&replied, read(&replied)),
            (Frame::Frame(_), FromHost::Reply { .. })
        ),
        "{replied:?}"
    );

    let refused = [
        // Named under another request than the one it makes.
        (
            harbor.command(&channel, &[], "c-other", &device, false),
            "c-other",
            Refusal::ClientIdMismatch,
        ),
        // Relying on what this host does not do.
        (
            harbor.command(&channel, &["nope.v1"], "c-general", &device, false),
            "c-general",
            Refusal::FeatureMissing {
                feature: "nope.v1".to_string(),
            },
        ),
        // Attested by a device other than the one that said hello.
        (
            harbor.command(
                &channel,
                &[],
                "c-general",
                &DeviceId::new("mdev-other").unwrap(),
                false,
            ),
            "c-general",
            Refusal::InvalidSignature("attestation".into()),
        ),
    ];
    for ((frame, attestation), client_id, expected) in refused {
        let answered;
        (caller, answered) = call(caller, move |caller| {
            caller.command(client_id, &frame, &attestation)
        })
        .await;
        assert_eq!(refusal(&answered), expected);
    }

    let unknown = serde_json::to_vec(&ToHost::Query {
        requires: vec!["nope.v1".to_string()],
        document: conversations(),
    })
    .unwrap();
    let answered;
    (caller, answered) = call(caller, move |caller| caller.query(&unknown)).await;
    let missing = Refusal::FeatureMissing {
        feature: "nope.v1".to_string(),
    };
    assert_eq!(refusal(&answered), missing);
    let not_hers: [Box<dyn FnOnce(&mut dyn TeamCaller) -> Frame + Send>; 3] = [
        Box::new(|caller| caller.query(b"{")),
        Box::new(|caller| caller.commit(b"{}")),
        Box::new(|caller| caller.request(b"{}")),
    ];
    for not_hers in not_hers {
        let answered;
        (caller, answered) = call(caller, not_hers).await;
        assert!(matches!(refusal(&answered), Refusal::InvalidBody(_)));
    }
    harbor.host.close().await;
}

/// Whoever holds an invite's key is let in to join and do nothing else, and
/// their first frame is answered with the challenge.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_opens_a_join_and_nothing_else() {
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let invite_key = harbor.seeds.make(21);
    let statement = Signed::sign(
        Invitation {
            by: harbor.created.principal.clone(),
            key: invite_key,
            role: RoleName::new("organization.member").unwrap(),
            conversations: Vec::new(),
            expires_at_ms: u64::try_from(NOW).unwrap() + 86_400_000,
        },
        &organization,
        &harbor.seeds,
        &harbor.founding.root.person_key,
    )
    .expect("signed");
    let inviting = Command::Invite { statement };
    let device = harbor.created.device.clone();
    let (frame, attestation) = harbor.command(&inviting, &[], "c-invite", &device, true);
    let caller = admit(
        &harbor.gate,
        &organization,
        TeamKind::Command,
        &harbor.credential(7),
        7,
    )
    .await;
    let (_, invited) = call(caller.expect("admitted"), move |caller| {
        caller.command("c-invite", &frame, &attestation)
    })
    .await;
    let Frame::Frame(bytes) = &invited else {
        panic!("refused: {invited:?}");
    };
    let Ok(FromHost::Reply {
        document: Reply::Invited { invite },
    }) = serde_json::from_slice::<FromHost<Reply, Refusal>>(bytes)
    else {
        panic!("not invited: {invited:?}");
    };

    let token = |exported| {
        let session = session(&organization, exported);
        let opener = Opener::Invite(invite.clone());
        Credential::sign(opener, &session, &harbor.seeds, &invite_key)
            .unwrap()
            .to_string()
    };
    for kind in [TeamKind::Query, TeamKind::Command] {
        let caller = admit(&harbor.gate, &organization, kind, &token(8), 8).await;
        assert!(caller.is_none(), "an invite opens a join only");
    }
    let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token(8), 8).await;
    let mut caller = caller.expect("admitted to join");
    assert_eq!(caller.id(), invite.as_str());
    let opened;
    (caller, opened) = call(caller, |caller| caller.open()).await;
    assert_eq!(
        uses(&opened),
        None,
        "a session an invite opened counts no uses"
    );

    let asked = serde_json::to_vec(&ToHost::Query {
        requires: Vec::new(),
        document: conversations(),
    })
    .unwrap();
    let answered;
    (caller, answered) = call(caller, move |caller| caller.query(&asked)).await;
    assert!(matches!(refusal(&answered), Refusal::InvalidBody(_)));

    let keys = JoinerKeys {
        invite_key,
        person_key: harbor.seeds.make(22),
        device_key: harbor.seeds.make(23),
        random: Random::new([5; 32]),
    };
    let commit = serde_json::to_vec(&JoinerFrame::Commit {
        commitment: keys.commitment(),
    })
    .unwrap();
    let (_, challenged) = call(caller, move |caller| caller.commit(&commit)).await;
    let Frame::Frame(bytes) = &challenged else {
        panic!("refused: {challenged:?}");
    };
    let challenge: dure_team::host::HostFrame = serde_json::from_slice(bytes).unwrap();
    assert!(
        matches!(challenge, dure_team::host::HostFrame::Challenge(_)),
        "{challenge:?}"
    );
    harbor.host.close().await;
}
