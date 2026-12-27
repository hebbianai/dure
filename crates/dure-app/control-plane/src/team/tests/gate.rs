//! The gate the hub's team link asks, in front of a host with real stores and
//! real Ed25519. The hub calls it on its own connection threads; blocking
//! threads of the tests' runtime stand in for them.

use dure_phone_hub::team_gate::{
    Admission, MAX_WATCHED_BYTES, Reply as Frame, TeamCaller, TeamEvents, TeamGate, TeamHello,
    TeamKind, TeamPlace,
};
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{Founding, HostFrame, JoinerFrame, Reply, RequestFrame};
use dure_team::id::{DeviceId, InviteId, ResourceId, RoleName};
use dure_team::identity::{
    Attestation, Change as LogChange, CommittedJoin, Credential, Departed, Entry, HostFingerprint,
    Invitation, JoinAnswer, Joiner, JoinerKeys, LogEntry, Member, MemberDevice, Opener, Random,
    SentCommand, Session, Signed,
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
    lock: HostLock,
    dure_home: tempfile::TempDir,
}

async fn harbor() -> Harbor {
    harbor_on(fixed(NOW)).await
}

/// Harbor, on a host that reads `clock`.
async fn harbor_on(clock: Clock) -> Harbor {
    harbor_offering(clock, dure_team::host::FEATURES).await
}

/// Harbor, on a host that reads `clock` and offers its teams only `features`.
async fn harbor_offering(clock: Clock, features: &'static [&'static str]) -> Harbor {
    let dure_home = tempfile::tempdir().unwrap();
    let lock = host_lock(dure_home.path());
    let home = TeamHome::in_dure_home(dure_home.path());
    let host = Arc::new(TeamHost::open(home, &lock, clock).offering(features));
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
        lock,
        dure_home,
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

/// One TLS session with an organization's host, as both ends derive it.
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
        let key = &self.founding.root.device_key;
        self.token(opener, &created.organization, key, exported)
    }

    /// What the holder of `key` sends to open one session as `opener`.
    fn token(&self, opener: Opener, organization: &OrgId, key: &PublicKey, exported: u8) -> String {
        let session = session(organization, exported);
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
        let key = self.founding.root.device_key;
        self.command_by(command, requires, client_id, (device, &key), presence)
    }

    /// The same, written by whoever holds `key` and attested as `device`.
    fn command_by(
        &self,
        command: &Command,
        requires: &[&str],
        client_id: &str,
        (device, key): (&DeviceId, &PublicKey),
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
        let attestation = Attestation::sign(&sent, device.clone(), presence, &self.seeds, key);
        let attestation = ToHost::<Value>::Attestation(attestation.expect("signed"));
        (frame, serde_json::to_vec(&attestation).unwrap())
    }

    /// Sends one command from the device whose key is `key`, on a command
    /// connection of its own, as its app does.
    async fn send(
        &self,
        device: &DeviceId,
        key: &PublicKey,
        command: &Command,
        presence: bool,
    ) -> Result<Reply, Refusal> {
        let client_id = command
            .client_id()
            .map_or_else(|| client().as_str().to_owned(), |id| id.as_str().to_owned());
        let (frame, attestation) =
            self.command_by(command, &[], &client_id, (device, key), presence);
        let organization = &self.created.organization;
        let token = self.token(Opener::Device(device.clone()), organization, key, 42);
        let caller = admit(&self.gate, organization, TeamKind::Command, &token, 42).await;
        let (_, answered) = call(caller.expect("admitted"), move |caller| {
            caller.command(&client_id, &frame, &attestation)
        })
        .await;
        match &answered {
            Frame::Frame(bytes) => match serde_json::from_slice(bytes) {
                Ok(FromHost::<Reply, Refusal>::Reply { document }) => Ok(document),
                other => panic!("not a reply: {other:?}"),
            },
            Frame::Refused(_) => Err(refusal(&answered)),
        }
    }

    /// A command of Mina's, from her device, with her there.
    async fn as_mina(&self, command: &Command) -> Result<Reply, Refusal> {
        let key = self.founding.root.device_key;
        self.send(&self.created.device, &key, command, true).await
    }

    /// Mina invites someone as a member; the invite and its key.
    async fn invite(&mut self) -> (InviteId, PublicKey) {
        let invite_key = self.seeds.make(21);
        let organization = &self.created.organization;
        let statement = Signed::sign(
            Invitation {
                by: self.created.principal.clone(),
                key: invite_key,
                role: RoleName::new("organization.member").unwrap(),
                conversations: Vec::new(),
                expires_at_ms: u64::try_from(NOW).unwrap() + 86_400_000,
            },
            organization,
            &self.seeds,
            &self.founding.root.person_key,
        );
        let inviting = Command::Invite {
            statement: statement.expect("signed"),
        };
        match self.as_mina(&inviting).await {
            Ok(Reply::Invited { invite }) => (invite, invite_key),
            other => panic!("not invited: {other:?}"),
        }
    }

    /// The membership log's entry `seq` after `prev`, signed by Mina.
    fn entry(&self, seq: u64, prev: &LogEntry, change: LogChange) -> LogEntry {
        let organization = &self.created.organization;
        let entry = Entry {
            seq,
            prev: prev.hash(organization).expect("hashed"),
            change,
        };
        let key = &self.founding.root.person_key;
        Signed::sign(entry, organization, &self.seeds, key).expect("signed")
    }
}

/// One frame a caller sends, as a test step.
type Frames = dyn FnOnce(&mut dyn TeamCaller) -> Frame + Send;

/// A hello the hub has read, given to the gate on a thread of the hub's.
async fn admission(
    gate: &Arc<Gate>,
    organization: &OrgId,
    kind: TeamKind,
    token: &str,
    exported: u8,
) -> Admission {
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

/// The caller a hello proves, or `None` for the host's silence.
async fn admit(
    gate: &Arc<Gate>,
    organization: &OrgId,
    kind: TeamKind,
    token: &str,
    exported: u8,
) -> Option<Box<dyn TeamCaller>> {
    match admission(gate, organization, kind, token, exported).await {
        Admission::Admitted(caller) => Some(caller),
        Admission::Unknown => None,
        Admission::NotJudged => panic!("the host could not judge a hello"),
    }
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

/// Whose places a hello of `token` takes, on a connection of `kind`.
async fn place_of(harbor: &Harbor, kind: TeamKind, token: &str, exported: u8) -> TeamPlace {
    let organization = &harbor.created.organization;
    let caller = admit(&harbor.gate, organization, kind, token, exported).await;
    caller.expect("admitted").place()
}

/// A frame of a join.
fn host_frame(frame: &Frame) -> HostFrame {
    let Frame::Frame(bytes) = frame else {
        panic!("refused: {:?}", refusal(frame));
    };
    serde_json::from_slice(bytes).expect("a frame of a join")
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
/// an organization nobody sealed or one not hosted here, and a token that
/// is not one.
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
    // Who is in what she made: she is.
    let FromHost::Reply { document } = read(&replied) else {
        panic!("a reply: {replied:?}");
    };
    let general = ResourceId::new(document["id"].as_str().expect("its id")).unwrap();
    let in_general = serde_json::to_vec(&ToHost::Query {
        requires: vec!["conversations.members.v1".to_string()],
        document: Query::ChannelMembers {
            conversation: general,
            after: None,
            limit: 50,
        },
    })
    .unwrap();
    let answered;
    (caller, answered) = call(caller, move |caller| caller.query(&in_general)).await;
    let FromHost::Answer { document } = read(&answered) else {
        panic!("an answer: {answered:?}");
    };
    assert_eq!(document["answer"], "channel_members", "{document}");
    let members = &document["with"]["members"];
    let creator = harbor.created.principal.as_str();
    assert_eq!(members[0]["principal"], creator, "{document}");
    assert_eq!(members.as_array().map(Vec::len), Some(1), "{document}");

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
        // Attested by a device that is not on record.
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

    // The log is not asked for as a question: only a watch reads it.
    let watching = serde_json::to_vec(&ToHost::Query {
        requires: Vec::new(),
        document: Query::Watch {
            cursor: None,
            limit: 10,
        },
    })
    .unwrap();
    let answered;
    (caller, answered) = call(caller, move |caller| caller.query(&watching)).await;
    assert_eq!(refusal(&answered), Refusal::Unsupported);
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
    let not_hers: [Box<Frames>; 3] = [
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

/// What this host offers its teams: everything of this build's but threads
/// and reactions.
const SHORT_OF_SOME: &[&str] = &[
    "conversations.read.v1",
    "conversations.manage.v1",
    "messages.post.v1",
    "mentions.people.v1",
    "read_state.v1",
    "members.v1",
    "join.v1",
    "watch.v1",
    "signatures.v1",
    "limits.v1",
    "moderation.v1",
    "conversations.members.v1",
    "messages.read.v1",
];

/// A frame that relies on what this host does not offer is refused before
/// its request is decided, also where the build knows the feature and the
/// request itself needs none of it: the host is asked what it offers, not
/// what its build could do (D0 9.2, 10). The refusal is the frame's alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_relies_only_on_what_this_host_offers() {
    let harbor = harbor_offering(fixed(NOW), SHORT_OF_SOME).await;
    let organization = &harbor.created.organization;
    let device = harbor.created.device.clone();
    let missing = |feature: &str| Refusal::FeatureMissing {
        feature: feature.to_string(),
    };
    for feature in ["threads.v1", "reactions.v1"] {
        assert!(dure_team::host::FEATURES.contains(&feature), "{feature}");
    }
    let asking = |requires: &[&str]| {
        serde_json::to_vec(&ToHost::Query {
            requires: requires.iter().map(ToString::to_string).collect(),
            document: conversations(),
        })
        .unwrap()
    };
    let token = harbor.credential(40);
    let admitted = admit(&harbor.gate, organization, TeamKind::Query, &token, 40).await;
    let asked = asking(&["conversations.read.v1", "threads.v1"]);
    let (_, answered) = call(admitted.expect("admitted"), move |caller| {
        caller.query(&asked)
    })
    .await;
    assert_eq!(refusal(&answered), missing("threads.v1"));

    // A command whose frame relies on reactions is not carried out:
    // #general is not made.
    let token = harbor.credential(41);
    let admitted = admit(&harbor.gate, organization, TeamKind::Command, &token, 41).await;
    let channel = create_channel();
    let (frame, attestation) =
        harbor.command(&channel, &["reactions.v1"], "c-general", &device, false);
    let (_, replied) = call(admitted.expect("admitted"), move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    assert_eq!(refusal(&replied), missing("reactions.v1"));
    let token = harbor.credential(42);
    let admitted = admit(&harbor.gate, organization, TeamKind::Query, &token, 42).await;
    let asked = asking(&["conversations.read.v1"]);
    let (_, answered) = call(admitted.expect("admitted"), move |caller| {
        caller.query(&asked)
    })
    .await;
    let listed = match read(&answered) {
        FromHost::Answer { document } => document,
        other => panic!("not an answer: {other:?}"),
    };
    assert_eq!(
        listed["with"]["items"],
        Value::Array(Vec::new()),
        "{listed}"
    );

    // A watch that relies on threads is refused.
    let token = harbor.credential(43);
    let admitted = admit(&harbor.gate, organization, TeamKind::Watch, &token, 43).await;
    let (caller, opened) = call(admitted.expect("admitted"), |caller| caller.open()).await;
    assert!(matches!(opened, Frame::Frame(_)), "{opened:?}");
    let watching = |requires: &[&str]| {
        let frame = serde_json::json!({ "frame": "watch", "requires": requires });
        serde_json::to_vec(&frame).unwrap()
    };
    let short = watching(&["watch.v1", "threads.v1"]);
    let offered = watching(&["watch.v1"]);
    // Each page is asked as a query of the watch's frame, so the first one
    // says what this host does not offer. With what it does, a watch on the
    // same call is told what it may see.
    let (refused, told) = on_hub_thread(move || {
        let mut caller = caller;
        let mut short = caller.watch(&short).expect("a member's watch starts");
        let refused = short.next(NO_WAIT);
        let mut offered = caller.watch(&offered).expect("a member's watch starts");
        (refused, offered.next(NO_WAIT))
    })
    .await;
    assert_eq!(refusal(&refused), missing("threads.v1"));
    assert_eq!(page(&told)["gap"], true, "{told:?}");
    harbor.host.close().await;
}

/// Whoever holds an invite's key is let in to join and do nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_opens_a_join_and_nothing_else() {
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let (invite, invite_key) = harbor.invite().await;
    let opener = Opener::Invite(invite.clone());
    let token = harbor.token(opener, &organization, &invite_key, 8);
    for kind in [TeamKind::Query, TeamKind::Command, TeamKind::Watch] {
        let caller = admit(&harbor.gate, &organization, kind, &token, 8).await;
        let (_, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
        assert_eq!(refusal(&opened), Refusal::KindNotAllowed);
    }
    let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
    let mut caller = caller.expect("admitted to join");
    assert_eq!(caller.id(), invite.as_str());
    let opened;
    (caller, opened) = call(caller, |caller| caller.open()).await;
    let counted = uses(&opened);
    assert_eq!(counted, None, "a session an invite opened counts no uses");
    let asked = serde_json::to_vec(&ToHost::Query {
        requires: Vec::new(),
        document: conversations(),
    })
    .unwrap();
    let (_, answered) = call(caller, move |caller| caller.query(&asked)).await;
    assert!(matches!(refusal(&answered), Refusal::InvalidBody(_)));
    harbor.host.close().await;
}

/// A frozen organization through the gate (D0 6): what a member asks is
/// answered and a watch goes on, a command is refused `frozen`, and nobody
/// joins by an invite made before.
#[tokio::test(flavor = "multi_thread")]
async fn a_frozen_organization_answers_and_takes_nothing_new_through_the_gate() {
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let device = harbor.created.device.clone();
    let watching = watch_from(&harbor, &harbor.credential(60), 60, None).await;
    let (watching, _) = begun(watching.expect("watching")).await;
    let (invite, invite_key) = harbor.invite().await;
    harbor.host.freeze(&organization).await.unwrap();

    let token = harbor.credential(61);
    let caller = admit(&harbor.gate, &organization, TeamKind::Query, &token, 61).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "{opened:?}");
    let asking = serde_json::to_vec(&ToHost::Query {
        requires: Vec::new(),
        document: conversations(),
    })
    .unwrap();
    let (_, answered) = call(caller, move |caller| caller.query(&asking)).await;
    assert!(
        matches!(
            (&answered, read(&answered)),
            (Frame::Frame(_), FromHost::Answer { .. })
        ),
        "{answered:?}"
    );

    let channel = create_channel();
    let (frame, attestation) = harbor.command(&channel, &[], "c-general", &device, false);
    let token = harbor.credential(62);
    let caller = admit(&harbor.gate, &organization, TeamKind::Command, &token, 62).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "{opened:?}");
    let (_, replied) = call(caller, move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    assert_eq!(refusal(&replied), Refusal::Frozen);

    let (_, told) = next(watching, NO_WAIT).await;
    assert!(
        matches!(told, Frame::Frame(_)),
        "the watch goes on: {told:?}"
    );

    let opener = Opener::Invite(invite);
    let token = harbor.token(opener, &organization, &invite_key, 63);
    let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 63).await;
    let (_, opened) = call(caller.expect("admitted to join"), |caller| caller.open()).await;
    assert_eq!(refusal(&opened), Refusal::Frozen);
    harbor.host.close().await;
}

/// When the store of an organization hosted here cannot be opened, a hello
/// for it is not judged: the app tries again and is never told it is out.
/// An id that is hosted nowhere here is still unknown.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_that_cannot_be_opened_does_not_judge() {
    let harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let token = harbor.credential(7);
    let other = harbor.host.create(client(), harbor.founding.clone()).await;
    let other = other.expect("hosted").expect("founded");
    let in_other = harbor.credential_in(&other, 7);
    harbor.host.delete(&other.organization).await.unwrap();
    harbor.host.close().await;
    let directory = hosted(harbor.dure_home.path()).join(organization.as_str());
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();

    let home = TeamHome::in_dure_home(harbor.dure_home.path());
    let host = Arc::new(TeamHost::open(home, &harbor.lock, fixed(NOW)));
    host.set_route(Some(route())).await;
    let gate = gate(&host);
    let judged = admission(&gate, &organization, TeamKind::Query, &token, 7).await;
    assert!(matches!(judged, Admission::NotJudged));
    let nowhere = admission(&gate, &other.organization, TeamKind::Query, &in_other, 7).await;
    assert!(matches!(nowhere, Admission::Unknown));
    host.close().await;
}

/// Theo is invited, joins through the gate, is confirmed and then removed.
/// On a query connection his device is let in like anyone's, and its
/// question is answered `revoked` with the log up to his removal, so his
/// app can tell what happened. On a command connection the first frame
/// says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_told_with_the_log_up_to_its_removal() {
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let mina = harbor.created.principal.clone();
    let mina_person = harbor.founding.root.person_key;
    let (first, mina_device) =
        founder_certificates(&harbor.created, &harbor.founding, &harbor.seeds);
    let (invite, invite_key) = harbor.invite().await;
    let theo = Newcomer {
        display_name: "Theo".to_string(),
        person_key: harbor.seeds.make(22),
        device_key: harbor.seeds.make(23),
        device_kind: DeviceKind::new("desktop").unwrap(),
        keystore_class: KeystoreClass::new(KeystoreClass::OS_BOUND).unwrap(),
    };
    let keys = JoinerKeys {
        invite_key,
        person_key: theo.person_key,
        device_key: theo.device_key,
        random: Random::new([5; 32]),
    };

    // His app joins under the invite.
    let opener = Opener::Invite(invite.clone());
    let token = harbor.token(opener, &organization, &invite_key, 8);
    let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
    let commit = serde_json::to_vec(&JoinerFrame::Commit {
        commitment: keys.commitment(),
    })
    .unwrap();
    let (caller, challenged) = call(caller.expect("admitted"), move |caller| {
        caller.commit(&commit)
    })
    .await;
    let HostFrame::Challenge(challenge) = host_frame(&challenged) else {
        panic!("not challenged: {challenged:?}");
    };
    let joiner = Joiner {
        principal: challenge.principal.clone(),
        device: challenge.device.clone(),
        person_key: theo.person_key,
        device_key: theo.device_key,
        display_name: theo.display_name.clone(),
        device_kind: theo.device_kind.clone(),
        keystore_class: theo.keystore_class.clone(),
    };
    let device_certificate = Signed::sign(
        MemberDevice {
            principal: joiner.principal.clone(),
            device: joiner.device.clone(),
            device_key: theo.device_key,
            device_kind: theo.device_kind.clone(),
            keystore_class: theo.keystore_class.clone(),
        },
        &organization,
        &harbor.seeds,
        &theo.person_key,
    )
    .expect("signed");
    let join_request = Signed::sign(joiner.clone(), &organization, &harbor.seeds, &invite_key);
    let request = serde_json::to_vec(&JoinerFrame::Request(Box::new(RequestFrame {
        joiner: theo.clone(),
        device_certificate: device_certificate.signature,
        join_request: join_request.expect("signed").signature,
    })))
    .unwrap();
    let (_, joined) = call(caller, move |caller| caller.request(&request)).await;
    let HostFrame::Joined { handle } = host_frame(&joined) else {
        panic!("not joined: {joined:?}");
    };

    // Mina answers on her device, his app shows what it committed to, and
    // she confirms him.
    let commitment = keys.commitment();
    let committed = CommittedJoin {
        invite_key: &invite_key,
        commitment: &commitment,
        joiner: &joiner,
    };
    let drawn = Random::new([6; 32]);
    let answer = JoinAnswer::sign(&committed, drawn, mina_device, &organization, &harbor.seeds);
    let answering = Command::AnswerJoin {
        principal: joiner.principal.clone(),
        answer: Box::new(answer.expect("signed")),
    };
    assert_eq!(harbor.as_mina(&answering).await, Ok(Reply::Done));
    // While he waits, his device takes no member's place.
    let theo_s_token = |exported| {
        let opener = Opener::Device(joiner.device.clone());
        harbor.token(opener, &organization, &theo.device_key, exported)
    };
    let waiting = place_of(&harbor, TeamKind::Query, &theo_s_token(20), 20).await;
    assert_eq!(waiting, TeamPlace::Waiting);
    let reveal = Command::RevealJoin {
        random: keys.random,
    };
    let revealed = harbor
        .send(&joiner.device, &theo.device_key, &reveal, false)
        .await;
    assert_eq!(revealed, Ok(Reply::Done));
    // Where he stands is settled before what a frame relies on, as the core
    // asks it: while he waits, a query, a command and a watch whose frames
    // rely on what this host does not offer are told that he waits, never
    // what it does not offer.
    let waits = Refusal::from(dure_team::policy::DenyReason::Standing);
    let theo_s = (&joiner.device, &theo.device_key);
    let token = theo_s_token(40);
    let caller = admit(&harbor.gate, &organization, TeamKind::Query, &token, 40).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "{opened:?}");
    let asking = serde_json::to_vec(&ToHost::Query {
        requires: vec![UNOFFERED.to_string()],
        document: conversations(),
    })
    .unwrap();
    let (_, asked) = call(caller, move |caller| caller.query(&asking)).await;
    assert_eq!(refusal(&asked), waits);
    let channel = create_channel();
    let (frame, attestation) =
        harbor.command_by(&channel, &[UNOFFERED], "c-general", theo_s, false);
    let token = theo_s_token(41);
    let caller = admit(&harbor.gate, &organization, TeamKind::Command, &token, 41).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "{opened:?}");
    let (_, sent) = call(caller, move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    assert_eq!(refusal(&sent), waits);
    let his = watch_with(&harbor, &theo_s_token(42), 42, None, &[UNOFFERED]).await;
    let (_, told) = next(his.expect("watching"), NO_WAIT).await;
    assert_eq!(refusal(&told), waits);
    let second = harbor.entry(
        2,
        &first,
        LogChange::Member {
            by: mina.clone(),
            member: Member {
                principal: joiner.principal.clone(),
                person_key: theo.person_key,
                role: RoleName::new("organization.member").unwrap(),
                handle,
                display_name: theo.display_name.clone(),
            },
        },
    );
    let confirming = Command::ConfirmMember {
        certificate: Box::new(second.clone()),
    };
    let confirmed = harbor.as_mina(&confirming).await;
    let member = place_of(&harbor, TeamKind::Query, &theo_s_token(21), 21).await;
    assert_eq!(member, TeamPlace::Member, "a member once confirmed");
    assert!(
        matches!(confirmed, Ok(Reply::Confirmed { .. })),
        "{confirmed:?}"
    );

    // On a connection Mina's device opened, a command Theo's device
    // attested is not one to carry out, though his signature holds.
    let theo_s = (&joiner.device, &theo.device_key);
    let channel = create_channel();
    let (frame, attestation) = harbor.command_by(&channel, &[], "c-general", theo_s, false);
    let token = harbor.credential(11);
    let caller = admit(&harbor.gate, &organization, TeamKind::Command, &token, 11).await;
    let (_, answered) = call(caller.expect("admitted"), move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    let mixed = Refusal::InvalidSignature("attestation".into());
    assert_eq!(refusal(&answered), mixed);
    let third = harbor.entry(
        3,
        &second,
        LogChange::Removal {
            by: mina.clone(),
            departed: Departed {
                principal: joiner.principal.clone(),
                person_key: theo.person_key,
                at_ms: u64::try_from(NOW).unwrap(),
            },
        },
    );
    // Calls his device made while he was a member: the hub may open them
    // only later, once they have a place, and ends them within seconds of
    // his removal. Each is judged when it is called, not when admitted.
    // His watch: Mina's cursor is not his, so it starts from now with a
    // gap. Another, begun from now, waits while he is removed.
    let minas = watch_from(&harbor, &harbor.credential(32), 32, None).await;
    let (_, minas_cursor) = begun(minas.expect("watching")).await;
    let his = watch_from(&harbor, &theo_s_token(26), 26, Some(&minas_cursor)).await;
    let (_, told) = next(his.expect("watching"), NO_WAIT).await;
    assert_eq!(page(&told)["gap"], true, "another device's cursor");
    let his = watch_from(&harbor, &theo_s_token(27), 27, None).await;
    let (his, _) = begun(his.expect("watching")).await;
    let waiting = tokio::spawn(next(his, std::time::Duration::from_secs(20)));
    // And one admitted now, whose watch frame comes after he goes.
    let late_token = theo_s_token(28);
    let late = admit(
        &harbor.gate,
        &organization,
        TeamKind::Watch,
        &late_token,
        28,
    )
    .await;
    let (late, opened) = call(late.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some());
    // Whose connections the host ends, once the store has the removal.
    let closed = Arc::new(Mutex::new(Vec::new()));
    let closing = Arc::clone(&closed);
    harbor
        .host
        .set_closer(Some(Arc::new(move |organization, device| {
            closing
                .lock()
                .unwrap()
                .push((organization.clone(), device.clone()));
        })));
    let (query_token, command_token) = (theo_s_token(23), theo_s_token(24));
    let open_query = admit(
        &harbor.gate,
        &organization,
        TeamKind::Query,
        &query_token,
        23,
    )
    .await;
    let open_query = open_query.expect("admitted");
    let open_command = admit(
        &harbor.gate,
        &organization,
        TeamKind::Command,
        &command_token,
        24,
    )
    .await;
    let open_command = open_command.expect("admitted");
    // And one already under way, whose next command comes after he goes.
    let running_token = theo_s_token(25);
    let running = admit(
        &harbor.gate,
        &organization,
        TeamKind::Command,
        &running_token,
        25,
    )
    .await;
    let (running, opened) = call(running.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "a member's call opens");
    let removing = Command::RemoveMember {
        statement: Box::new(third.clone()),
    };
    let removed_at = std::time::Instant::now();
    assert_eq!(harbor.as_mina(&removing).await, Ok(Reply::Done));
    assert_eq!(
        *closed.lock().unwrap(),
        vec![(organization.clone(), joiner.device.clone())],
        "his connections are ended once the removal is stored"
    );
    // The waiting watch ends at once with the refusal, shows nothing
    // logged after, and says so again however it is asked.
    let (his, told) = waiting.await.unwrap();
    assert!(removed_at.elapsed() < std::time::Duration::from_secs(10));
    assert!(
        matches!(refusal(&told), Refusal::Revoked { .. }),
        "{told:?}"
    );
    harbor.post(&harbor.general().await, "after he went").await;
    let (_, again) = next(his, NO_WAIT).await;
    assert!(matches!(refusal(&again), Refusal::Revoked { .. }));
    // A watch asked for once he is gone is refused, though admitted before.
    // Neither it nor the frames below are told what this host does not
    // offer, though they rely on it: that he is gone is said first.
    let frame = serde_json::json!({ "frame": "watch", "requires": [UNOFFERED] });
    let frame = serde_json::to_vec(&frame).unwrap();
    let started = on_hub_thread(move || {
        let mut late = late;
        late.watch(&frame).map(drop)
    });
    let refused = started.await.expect_err("refused");
    assert!(matches!(
        refusal(&Frame::Refused(refused)),
        Refusal::Revoked { .. }
    ));
    let _ = mina_person;
    // Opened once he is gone: the command call is told so at once, and the
    // query call is let in and told so by its question.
    let (_, refused) = call(open_command, |caller| caller.open()).await;
    assert!(
        matches!(refusal(&refused), Refusal::Revoked { .. }),
        "{refused:?}"
    );
    let (open_query, opened) = call(open_query, |caller| caller.open()).await;
    assert!(uses(&opened).is_some(), "a query call is let in");
    let asking = serde_json::to_vec(&ToHost::Query {
        requires: vec![UNOFFERED.to_string()],
        document: conversations(),
    })
    .unwrap();
    let (_, asked) = call(open_query, move |caller| caller.query(&asking)).await;
    assert!(
        matches!(refusal(&asked), Refusal::Revoked { .. }),
        "{asked:?}"
    );
    let channel = create_channel();
    let (frame, attestation) = harbor.command_by(
        &channel,
        &[UNOFFERED],
        "c-general",
        (&joiner.device, &theo.device_key),
        false,
    );
    let (_, sent) = call(running, move |caller| {
        caller.command("c-general", &frame, &attestation)
    })
    .await;
    assert!(
        matches!(refusal(&sent), Refusal::Revoked { .. }),
        "{sent:?}"
    );

    // Gone, his device takes the places of those who are gone, on any kind.
    for kind in [TeamKind::Query, TeamKind::Command] {
        let removed = place_of(&harbor, kind, &theo_s_token(22), 22).await;
        assert_eq!(removed, TeamPlace::Removed, "{kind:?}");
    }
    // Asked on a query connection, his device is let in and told.
    let opener = Opener::Device(joiner.device.clone());
    let token = harbor.token(opener.clone(), &organization, &theo.device_key, 9);
    let caller = admit(&harbor.gate, &organization, TeamKind::Query, &token, 9).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(uses(&opened).is_some());
    let members = serde_json::to_vec(&ToHost::Query {
        requires: Vec::new(),
        document: Query::Members {
            after: 1,
            superseded_after: 0,
            limit: 10,
        },
    })
    .unwrap();
    let (_, answered) = call(caller, move |caller| caller.query(&members)).await;
    let Refusal::Revoked { proof, entries } = refusal(&answered) else {
        panic!("not revoked: {answered:?}");
    };
    assert_eq!(*proof, third);
    assert_eq!(entries, vec![second, third.clone()]);

    // On a command connection, the first frame says so.
    let token = harbor.token(opener, &organization, &theo.device_key, 10);
    let caller = admit(&harbor.gate, &organization, TeamKind::Command, &token, 10).await;
    let (_, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert!(matches!(refusal(&opened), Refusal::Revoked { .. }));
    harbor.host.close().await;
}

/// A team home others can reach serves nothing. A hello for an organization
/// in it is not judged; one for an id nobody hosts here is unknown, as
/// anywhere else.
#[tokio::test(flavor = "multi_thread")]
async fn a_team_home_others_can_reach_judges_only_what_it_holds() {
    let harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let token = harbor.credential(7);
    let other = harbor.host.create(client(), harbor.founding.clone()).await;
    let other = other.expect("hosted").expect("founded");
    let in_other = harbor.credential_in(&other, 7);
    harbor.host.delete(&other.organization).await.unwrap();
    harbor.host.close().await;
    let team_home = hosted(harbor.dure_home.path());
    fs::set_permissions(&team_home, fs::Permissions::from_mode(0o755)).unwrap();

    let home = TeamHome::in_dure_home(harbor.dure_home.path());
    let host = Arc::new(TeamHost::open(home, &harbor.lock, fixed(NOW)));
    host.set_route(Some(route())).await;
    let gate = gate(&host);
    let judged = admission(&gate, &organization, TeamKind::Query, &token, 7).await;
    assert!(matches!(judged, Admission::NotJudged));
    let nowhere = admission(&gate, &other.organization, TeamKind::Query, &in_other, 7).await;
    assert!(matches!(nowhere, Admission::Unknown));
    host.close().await;
}

/// An invite's hello is counted when its session opens, which the hub asks
/// only once the caller has a place: hellos that never opened spend none of
/// the invite's ten, and the eleventh session that opens is told it is used.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_counts_only_the_sessions_that_open() {
    use dure_team::member::MAX_INVITE_HELLOS;
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let (invite, invite_key) = harbor.invite().await;
    let token = harbor.token(Opener::Invite(invite), &organization, &invite_key, 8);
    for _ in 0..MAX_INVITE_HELLOS + 2 {
        let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
        assert!(caller.is_some(), "admitted, and never opened");
    }
    for _ in 0..MAX_INVITE_HELLOS {
        let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
        let (_, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
        assert_eq!(uses(&opened), None);
    }
    let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
    let (caller, spent) = call(caller.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(refusal(&spent), Refusal::InviteUsed);
    let (_, after) = call(caller, |caller| caller.commit(b"{}")).await;
    assert_eq!(refusal(&after), Refusal::InviteUsed);
    harbor.host.close().await;
}

/// A credential that holds, on a kind it may not ask for, is counted and
/// told so, not met with silence: a member's app would count silence toward
/// its offer to remove the workspace. A device's key asking to join counts
/// a use; an invite's key asking anything but a join counts a hello.
#[tokio::test(flavor = "multi_thread")]
async fn a_credential_on_a_kind_it_may_not_ask_for_is_counted_and_refused() {
    use dure_team::member::MAX_INVITE_HELLOS;
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let token = harbor.credential(7);
    let joining = admit(&harbor.gate, &organization, TeamKind::Join, &token, 7).await;
    let (joining, refused) = call(joining.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(refusal(&refused), Refusal::KindNotAllowed);
    let (_, again) = call(joining, |caller| caller.commit(b"{}")).await;
    assert_eq!(refusal(&again), Refusal::KindNotAllowed);
    let asking = admit(&harbor.gate, &organization, TeamKind::Query, &token, 7).await;
    let (_, opened) = call(asking.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(uses(&opened), Some(2), "the join's hello was counted");

    let (invite, invite_key) = harbor.invite().await;
    let opener = Opener::Invite(invite);
    let token = harbor.token(opener, &organization, &invite_key, 8);
    for (sent, kind) in
        (0..MAX_INVITE_HELLOS).zip([TeamKind::Query, TeamKind::Command].iter().cycle())
    {
        let caller = admit(&harbor.gate, &organization, *kind, &token, 8).await;
        let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
        assert_eq!(refusal(&opened), Refusal::KindNotAllowed, "hello {sent}");
        let (_, after) = call(caller, |caller| caller.query(b"{}")).await;
        assert_eq!(refusal(&after), Refusal::KindNotAllowed);
    }
    let joining = admit(&harbor.gate, &organization, TeamKind::Join, &token, 8).await;
    let (_, spent) = call(joining.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(
        refusal(&spent),
        Refusal::InviteUsed,
        "each of the ten was counted"
    );
    harbor.host.close().await;
}

/// Every answer of silence takes at least the same least time, however
/// quickly it was found: for an organization not hosted here, for a device
/// not on record in one that is, and for a token that is not one.
#[tokio::test(flavor = "multi_thread")]
async fn every_silence_takes_the_same_least_time() {
    use crate::team::gate::SILENCE_AFTER;
    let harbor = harbor().await;
    let organization = &harbor.created.organization;
    let gone = harbor.host.create(client(), harbor.founding.clone()).await;
    let gone = gone.expect("hosted").expect("founded");
    let in_gone = harbor.credential_in(&gone, 7);
    harbor.host.delete(&gone.organization).await.unwrap();
    let nobody = {
        let opener = Opener::Device(DeviceId::new("mdev-nobody").unwrap());
        let key = harbor.founding.root.device_key;
        harbor.token(opener, organization, &key, 7)
    };
    let silent = [
        (&gone.organization, in_gone.as_str()),
        (organization, nobody.as_str()),
        (organization, "dk1.mdev-1.00"),
    ];
    for (to, token) in silent {
        let asked = std::time::Instant::now();
        let judged = admission(&harbor.gate, to, TeamKind::Query, token, 7).await;
        let took = asked.elapsed();
        assert!(matches!(judged, Admission::Unknown), "{to} {token}");
        assert!(took >= SILENCE_AFTER, "{to} {token} answered in {took:?}");
    }
    harbor.host.close().await;
}

/// What the hub asks of the gate for its places: whose places a caller
/// takes, by what its credential is (a member's key asking to join is still
/// a member's, and a spent invite still an invite's, so neither clears a
/// store's failure); how many organizations are served; and the frame that
/// tells an admitted caller to come back.
#[tokio::test(flavor = "multi_thread")]
async fn the_hub_is_told_whose_places_a_caller_takes() {
    use dure_team::member::MAX_INVITE_HELLOS;
    let mut harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    for (kind, exported) in [(TeamKind::Query, 7), (TeamKind::Join, 8)] {
        let token = harbor.credential(exported);
        let place = place_of(&harbor, kind, &token, exported).await;
        assert_eq!(place, TeamPlace::Member, "{kind:?}");
    }
    let (invite, invite_key) = harbor.invite().await;
    let token = harbor.token(Opener::Invite(invite), &organization, &invite_key, 9);
    for _ in 0..MAX_INVITE_HELLOS {
        let caller = admit(&harbor.gate, &organization, TeamKind::Join, &token, 9).await;
        call(caller.expect("admitted"), |caller| caller.open()).await;
    }
    let spent = admit(&harbor.gate, &organization, TeamKind::Join, &token, 9).await;
    let (spent, opened) = call(spent.expect("admitted"), |caller| caller.open()).await;
    assert_eq!(refusal(&opened), Refusal::InviteUsed);
    assert_eq!(
        spent.place(),
        TeamPlace::Join,
        "a spent invite is no member"
    );

    assert_eq!(harbor.gate.hosted(), 1);
    let other = harbor.host.create(client(), harbor.founding.clone()).await;
    other.expect("hosted").expect("founded");
    assert_eq!(harbor.gate.hosted(), 2);

    let busy = harbor.gate.busy(std::time::Duration::from_millis(2_500));
    let busy = Frame::Refused(busy);
    let retry_after_ms = 2_500;
    assert_eq!(refusal(&busy), Refusal::Busy { retry_after_ms });
    harbor.host.close().await;
}

/// A watch of Harbor from the device `token` names, begun at `cursor`.
async fn watch_from(
    harbor: &Harbor,
    token: &str,
    exported: u8,
    cursor: Option<&str>,
) -> Result<Box<dyn TeamEvents>, Refusal> {
    watch_with(harbor, token, exported, cursor, &[]).await
}

/// As [`watch_from`], with a frame that relies on `requires`.
async fn watch_with(
    harbor: &Harbor,
    token: &str,
    exported: u8,
    cursor: Option<&str>,
    requires: &[&str],
) -> Result<Box<dyn TeamEvents>, Refusal> {
    let organization = &harbor.created.organization;
    let caller = admit(&harbor.gate, organization, TeamKind::Watch, token, exported).await;
    let (caller, opened) = call(caller.expect("admitted"), |caller| caller.open()).await;
    if let Frame::Refused(_) = opened {
        return Err(refusal(&opened));
    }
    let frame = serde_json::json!({ "frame": "watch", "cursor": cursor, "requires": requires });
    let frame = serde_json::to_vec(&frame).unwrap();
    let started = on_hub_thread(move || {
        let mut caller = caller;
        caller.watch(&frame)
    });
    started
        .await
        .map_err(|refused| refusal(&Frame::Refused(refused)))
}

/// What a watch tells next, waiting at most `wait`, on a thread of the hub's.
async fn next(
    events: Box<dyn TeamEvents>,
    wait: std::time::Duration,
) -> (Box<dyn TeamEvents>, Frame) {
    on_hub_thread(move || {
        let mut events = events;
        let told = events.next(wait);
        (events, told)
    })
    .await
}

/// A watched page, as the member's app reads it.
fn page(frame: &Frame) -> Value {
    match (frame, read(frame)) {
        (Frame::Frame(bytes), FromHost::Watched { document }) => {
            assert!(
                bytes.len() <= MAX_WATCHED_BYTES,
                "a page of {} bytes",
                bytes.len()
            );
            document
        }
        (_, other) => panic!("not a page: {other:?}"),
    }
}

fn quiet(frame: &Frame) -> String {
    match read(frame) {
        FromHost::Quiet { cursor } => String::from(cursor),
        other => panic!("not quiet: {other:?}"),
    }
}

fn kinds(page: &Value) -> Vec<String> {
    let events = page["events"].as_array().expect("events");
    events
        .iter()
        .map(|event| event["event"].as_str().unwrap().to_string())
        .collect()
}

/// A first watch is told at once that it was away, and where to go on from.
async fn begun(events: Box<dyn TeamEvents>) -> (Box<dyn TeamEvents>, String) {
    let (events, told) = next(events, NO_WAIT).await;
    let first = page(&told);
    assert_eq!(
        (first["gap"].clone(), kinds(&first).len()),
        (Value::Bool(true), 0)
    );
    (events, first["cursor"].as_str().unwrap().to_string())
}

const NO_WAIT: std::time::Duration = std::time::Duration::ZERO;

/// A feature no host of this build offers.
const UNOFFERED: &str = "unoffered.v1";

impl Harbor {
    /// Makes #general, as Mina.
    async fn general(&self) -> dure_team::id::ResourceId {
        match self.as_mina(&create_channel()).await {
            Ok(Reply::Conversation { id }) => id,
            other => panic!("no channel: {other:?}"),
        }
    }

    /// Mina posts `body` in the open channel `conversation`, signed as her
    /// app signs it.
    async fn post(&self, conversation: &dure_team::id::ResourceId, body: &str) {
        use dure_team::host::SignedPost;
        use dure_team::identity::{Content, MessageName, Place, Version, Written};
        let organization = &self.created.organization;
        let device = &self.created.device;
        let head = self.host.head(organization).await.expect("a log");
        let name = MessageName {
            principal: self.created.principal.clone(),
            device: device.clone(),
            client_id: client(),
        };
        let sent_at_ms = NOW.unsigned_abs();
        let written = Written {
            name: &name,
            place: Place::Channel {
                conversation,
                visibility: Visibility::Open,
            },
            head,
            thread_root: None,
            content: Some(Content {
                sent_at_ms,
                body,
                mentions: &[],
            }),
        };
        let key = &self.founding.root.device_key;
        let version = Version::posted(device.clone());
        let signature = written.sign(organization, version, &self.seeds, key);
        let posting = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: body.to_string(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: name.client_id.clone(),
            ask: None,
            answers: None,
            replaces: None,
            signed: Some(SignedPost {
                sent_at_ms,
                log: head,
                signature: signature.expect("signed").value,
            }),
        };
        let posted = self.as_mina(&posting).await;
        assert!(matches!(posted, Ok(Reply::Posted { .. })), "{posted:?}");
    }
}

/// A member's watch begins at what happens from now, is told it as it
/// happens, waits for it when there is nothing yet, and goes on from its
/// cursor in a later watch without telling anything twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_tells_what_happens_and_waits_for_it() {
    let harbor = harbor().await;
    let token = harbor.credential(30);
    let watching = watch_from(&harbor, &token, 30, None)
        .await
        .expect("watching");
    let (watching, first) = begun(watching).await;

    let general = harbor.general().await;
    let (watching, told) = next(watching, NO_WAIT).await;
    let shown = page(&told);
    assert_eq!(shown["gap"], false);
    assert_eq!(kinds(&shown), ["conversation", "entered"]);
    assert_ne!(shown["cursor"].as_str().unwrap(), first);

    // A wait ends as soon as something is stored.
    let waiting = tokio::spawn(next(watching, std::time::Duration::from_secs(20)));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let asked = std::time::Instant::now();
    harbor.post(&general, "hello").await;
    let (_, told) = waiting.await.unwrap();
    assert!(asked.elapsed() < std::time::Duration::from_secs(10));
    let posted = page(&told);
    assert_eq!(kinds(&posted), ["posted"]);

    // A later watch goes on from the cursor: nothing again, then what is new.
    let cursor = posted["cursor"].as_str().unwrap().to_string();
    let token = harbor.credential(31);
    let again = watch_from(&harbor, &token, 31, Some(&cursor)).await;
    let (again, told) = next(again.expect("watching"), NO_WAIT).await;
    quiet(&told);
    harbor.post(&general, "again").await;
    let (_, told) = next(again, NO_WAIT).await;
    let shown = page(&told);
    assert_eq!(
        (shown["gap"].clone(), kinds(&shown)),
        (Value::Bool(false), vec!["posted".to_string()])
    );
    harbor.host.close().await;
}

/// A watch with nothing to tell ends as the link it came by stops, rather
/// than once its wait is up: whoever stopped the link waits for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_watch_ends_with_its_link() {
    let harbor = harbor().await;
    let token = harbor.credential(30);
    let watching = watch_from(&harbor, &token, 30, None).await;
    let (watching, _) = begun(watching.expect("watching")).await;
    let long = std::time::Duration::from_secs(30);
    let waiting = tokio::spawn(next(watching, long));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let stopped = std::time::Instant::now();
    harbor.gate.end();
    let (watching, told) = waiting.await.unwrap();
    quiet(&told);
    // Nor does it begin another wait.
    let (_, told) = next(watching, long).await;
    quiet(&told);
    assert!(stopped.elapsed() < std::time::Duration::from_secs(10));
    harbor.host.close().await;
}

/// A cursor is the watcher's own, for ten minutes: one that was forged,
/// another organization's, or older starts the watch from now, with a gap.
#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_is_the_watchers_own_for_ten_minutes() {
    use std::sync::atomic::{AtomicI64, Ordering};
    let now = Arc::new(AtomicI64::new(NOW));
    let read_now = Arc::clone(&now);
    let harbor = harbor_on(Arc::new(move || read_now.load(Ordering::SeqCst))).await;
    let general = harbor.general().await;
    let token = harbor.credential(40);
    let watching = watch_from(&harbor, &token, 40, None)
        .await
        .expect("watching");
    let (watching, _) = begun(watching).await;
    harbor.post(&general, "hello").await;
    let (_, told) = next(watching, NO_WAIT).await;
    let cursor = page(&told)["cursor"].as_str().unwrap().to_string();

    let gap_from = |cursor: String, exported: u8| {
        let harbor = &harbor;
        async move {
            let token = harbor.credential(exported);
            let watching = watch_from(harbor, &token, exported, Some(&cursor)).await;
            let (_, told) = next(watching.expect("watching"), NO_WAIT).await;
            match read(&told) {
                FromHost::Watched { document } => document["gap"] == true,
                FromHost::Quiet { .. } => false,
                other => panic!("{other:?}"),
            }
        }
    };
    assert!(
        !gap_from(cursor.clone(), 41).await,
        "its own cursor goes on"
    );
    let forged = format!("01{}", "0".repeat(96));
    assert!(gap_from(forged, 42).await, "a forged cursor");
    assert!(gap_from("not one of ours".to_string(), 43).await);
    // Another organization's cursor, of the same person and keys.
    let cove = harbor.host.create(client(), harbor.founding.clone()).await;
    let cove = cove.expect("hosted").expect("founded");
    let mina = &harbor.created.principal;
    let theirs = super::super::cursor::watcher(&cove.organization, mina, Some(&cove.device));
    let sealed = harbor.host.cursors().seal_for(&theirs, 1, NOW);
    assert!(
        gap_from(String::from(sealed), 44).await,
        "another organization's"
    );
    now.store(NOW + 10 * 60 * 1_000 + 1, Ordering::SeqCst);
    assert!(gap_from(cursor, 45).await, "a cursor ten minutes old");
    harbor.host.close().await;
}

/// No page is larger than the hub may send. What does not fit in one is
/// told over several, and nothing is lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_never_over_its_bound() {
    let harbor = harbor().await;
    let general = harbor.general().await;
    let token = harbor.credential(50);
    let watching = watch_from(&harbor, &token, 50, None)
        .await
        .expect("watching");
    let (watching, _) = begun(watching).await;
    let body = "x".repeat(dure_team::conversation::MAX_BODY_BYTES);
    let posts = 80;
    for _ in 0..posts {
        harbor.post(&general, &body).await;
    }
    let (mut watching, mut told) = next(watching, NO_WAIT).await;
    let mut pages = 0;
    let mut seen = 0;
    loop {
        let shown = page(&told);
        pages += 1;
        seen += kinds(&shown).len();
        if shown["more"] == false {
            break;
        }
        (watching, told) = next(watching, NO_WAIT).await;
    }
    assert_eq!(seen, posts);
    assert!(pages > 1, "over a mebibyte goes over more than one page");
    harbor.host.close().await;
}

/// Only what a watcher could be told wakes it: a post does, and a hello,
/// which stores its count of uses, does not.
#[tokio::test(flavor = "multi_thread")]
async fn only_what_a_watcher_could_be_told_wakes_it() {
    let harbor = harbor().await;
    let organization = harbor.created.organization.clone();
    let general = harbor.general().await;
    let wake = harbor.host.wake(&organization);
    let before = wake.count();
    let token = harbor.credential(60);
    let caller = admit(&harbor.gate, &organization, TeamKind::Query, &token, 60).await;
    caller.expect("admitted");
    assert_eq!(wake.count(), before, "a hello's count wakes nobody");
    harbor.post(&general, "hello").await;
    assert!(wake.count() > before, "a post does");
    harbor.host.close().await;
}
