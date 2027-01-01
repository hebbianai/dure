//! The gate's carrier with the client a member's app uses, through a real relay.
//! The gate is scripted and the documents are stand-ins: the hub moves them as
//! bytes.

use super::*;
use crate::identity::load_or_create_certificate;
use crate::test_phone;
use crate::test_relay::OddRelay;
use dure_hub_client::team::{
    CommandCall, JoinCall, QueryCall, TeamClocks, TeamHost, Watch, WatchFrame,
};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
use dure_hub_protocol::relay::RelayRole;
use std::net::TcpListener;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

const SERVER_ID: &str = "team-server-1";
const ORGANIZATION: &str = "org-1";
const OPEN: &[u8] = br#"{"frame":"open","uses":1}"#;
const REFUSED: &[u8] = br#"{ "frame": "refused", "document": { "refused": "revoked" } }"#;
const QUERY: &[u8] = br#"{ "frame": "query" }"#;
const WATCH: &[u8] = br#"{ "frame": "watch", "requires": ["watch.v1"] }"#;
const WATCHED: &[u8] = br#"{ "frame": "watched", "document": { "cursor": "c-1" } }"#;
const QUIET: &[u8] = br#"{ "frame": "quiet", "cursor": "c-2" }"#;

type Script = dyn Fn(&str, &[&[u8]]) -> Reply + Send + Sync;

/// Admits whoever signed this session as [`token`] does, and answers with a
/// script: `mdev-…` as a member, `wait-…` as a device whose join waits, `gone-…`
/// as a removed one and `inv-…` as an invite. For `mdev-broken` it fails, and it
/// knows nobody else.
struct ScriptedGate {
    script: Arc<Script>,
    asked: Mutex<Sender<(String, TeamKind, String)>>,
}

struct ScriptedCaller {
    id: String,
    place: TeamPlace,
    script: Arc<Script>,
    /// Read by its `place`, as a host may.
    faults: Arc<TeamFaults>,
}

impl TeamGate for ScriptedGate {
    fn admit(&self, hello: &TeamHello<'_>) -> Admission {
        let asked = (
            hello.organization_id.to_string(),
            hello.kind,
            hello.token.to_string(),
        );
        let _ = self.asked.lock().unwrap().send(asked);
        let id = hello.token.split('.').nth(1).unwrap_or_default();
        if hello.token != token(id, hello.session) {
            return Admission::Unknown;
        }
        let place = match id.split('-').next() {
            _ if id == "mdev-broken" => return Admission::NotJudged,
            _ if id == "mdev-unknown" => return Admission::Unknown,
            Some("mdev") => TeamPlace::Member,
            Some("wait") => TeamPlace::Waiting,
            Some("gone") => TeamPlace::Removed,
            Some("inv") => TeamPlace::Join,
            _ => return Admission::Unknown,
        };
        Admission::Admitted(Box::new(ScriptedCaller {
            id: id.to_string(),
            place,
            script: Arc::clone(&self.script),
            faults: Arc::default(),
        }))
    }

    /// With [`ORGANIZATION`], two that nobody calls.
    fn hosted(&self) -> usize {
        3
    }

    fn busy(&self, retry_after: Duration) -> Vec<u8> {
        let after = retry_after.as_millis();
        format!(r#"{{"frame":"refused","retryAfterMs":{after}}}"#).into_bytes()
    }
}

impl TeamCaller for ScriptedCaller {
    fn id(&self) -> &str {
        &self.id
    }
    fn place(&self) -> TeamPlace {
        let _ = self.faults.organizations();
        self.place
    }
    fn open(&mut self) -> Reply {
        (self.script)("open", &[])
    }
    fn query(&mut self, query: &[u8]) -> Reply {
        (self.script)("query", &[query])
    }
    fn command(&mut self, client_id: &str, command: &[u8], attestation: &[u8]) -> Reply {
        (self.script)("command", &[client_id.as_bytes(), command, attestation])
    }
    fn commit(&mut self, commit: &[u8]) -> Reply {
        (self.script)("commit", &[commit])
    }
    fn request(&mut self, request: &[u8]) -> Reply {
        (self.script)("request", &[request])
    }
    fn watch(&mut self, watch: &[u8]) -> Result<Box<dyn TeamEvents>, Vec<u8>> {
        match (self.script)("watch", &[watch]) {
            Reply::Frame(_) => Ok(Box::new(ScriptedEvents(Arc::clone(&self.script)))),
            Reply::Refused(refused) => Err(refused),
        }
    }
}

/// Asks the script for `next`, with the wait in milliseconds.
struct ScriptedEvents(Arc<Script>);

impl TeamEvents for ScriptedEvents {
    fn next(&mut self, wait: Duration) -> Reply {
        (self.0)("next", &[wait.as_millis().to_string().as_bytes()])
    }
}

/// Stands in for a signature: only the two ends of one session agree on it.
fn token(device: &str, session: &SessionValue) -> String {
    let hex: String = session.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("dk1.{device}.{hex}")
}

fn sign(session: &SessionValue) -> Result<String, String> {
    Ok(token("mdev-1", session))
}

/// A hub that serves one organization behind a real relay.
struct Hosted {
    link: Arc<RelayLink>,
    host: TeamHost,
    asked: Receiver<(String, TeamKind, String)>,
    faults: Arc<TeamFaults>,
    _home: tempfile::TempDir,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        self.link.stop();
        self.link.join();
    }
}

impl Hosted {
    fn start(script: impl Fn(&str, &[&[u8]]) -> Reply + Send + Sync + 'static) -> Self {
        Self::with_clocks(CLOCKS, script)
    }

    fn with_clocks(
        clocks: Clocks,
        script: impl Fn(&str, &[&[u8]]) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let home = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(home.path()).unwrap());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let relay = Arc::new(dure_relay::Relay::new());
        std::thread::spawn(move || dure_relay::serve(&listener, &relay));
        let (sender, asked) = channel();
        let faults = Arc::new(TeamFaults::default());
        let link = Arc::new(RelayLink::default());
        start_with(
            &link,
            RelayRegistration {
                endpoint: endpoint.clone(),
                server_id: SERVER_ID.to_string(),
                certificate: Arc::clone(&certificate),
            },
            listener::server_config(&certificate).unwrap(),
            Arc::new(ScriptedGate {
                script: Arc::new(script),
                asked: Mutex::new(sender),
            }),
            Arc::clone(&faults),
            clocks,
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while !link.status().registered {
            assert!(Instant::now() < deadline, "{:?}", link.status());
            std::thread::sleep(Duration::from_millis(20));
        }
        let host = TeamHost {
            address: HubAddress {
                relay_endpoint: endpoint,
                server_id: SERVER_ID.to_string(),
                pin: HubPin::new(certificate.fingerprint()).unwrap(),
            },
            organization_id: ORGANIZATION.to_string(),
            clocks: TeamClocks::default(),
        };
        Self {
            link,
            host,
            asked,
            faults,
            _home: home,
        }
    }

    /// A finished TLS session with this hub, for what the client never does.
    fn session(&self) -> test_phone::PhoneStream {
        self.session_over(rustls::DEFAULT_VERSIONS)
    }

    fn session_over(
        &self,
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> test_phone::PhoneStream {
        let address = &self.host.address;
        let stream = test_phone::through_relay(&address.relay_endpoint, SERVER_ID).unwrap();
        let mut tls = test_phone::pinned_over(stream, address.pin.as_str(), versions);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).unwrap();
        }
        tls
    }
}

/// A hello of `mdev-1` on a session the client did not open.
fn greet(tls: &mut test_phone::PhoneStream, kind: TeamKind) {
    greet_as("mdev-1", tls, kind);
}

fn greet_as(device: &str, tls: &mut test_phone::PhoneStream, kind: TeamKind) {
    let session = tls
        .conn
        .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
        .unwrap();
    let hello = hello::encode_hello_for(&token(device, &session), asking(kind)).unwrap();
    tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
}

fn asking(kind: TeamKind) -> HubRequest {
    let organization_id = ORGANIZATION.to_string();
    match kind {
        TeamKind::Query => HubRequest::TeamQueryV1 { organization_id },
        TeamKind::Join => HubRequest::TeamJoinV1 { organization_id },
        TeamKind::Watch => HubRequest::TeamWatchV1 { organization_id },
        TeamKind::Command => HubRequest::TeamCommandV1 {
            organization_id,
            client_id: "client-1".to_string(),
        },
    }
}

fn frame_of(body: &[u8]) -> Reply {
    Reply::Frame(body.to_vec())
}

/// How a connection ended for whoever still reads it: with the closing alert or
/// cut off. Nothing may come before.
#[derive(Debug, PartialEq)]
enum End {
    InOrder,
    Cut,
}

fn end_of(tls: &mut test_phone::PhoneStream) -> End {
    let mut byte = [0];
    match tls.read(&mut byte) {
        Ok(0) => End::InOrder,
        Ok(_) => panic!("the hub wrote something"),
        Err(error) => {
            let cut = [ErrorKind::UnexpectedEof, ErrorKind::ConnectionReset];
            assert!(cut.contains(&error.kind()), "{error:?}");
            End::Cut
        }
    }
}

#[test]
fn a_query_reaches_the_gate_and_its_answer_the_member_byte_for_byte() {
    const ANSWER: &[u8] = br#"{ "frame": "answer",  "document": { "b": 1, "a": 2 } }"#;
    let hosted = Hosted::start(|method, frames| match method {
        "open" => frame_of(OPEN),
        "query" => {
            assert_eq!(frames, [QUERY]);
            frame_of(ANSWER)
        }
        other => panic!("{other}"),
    });

    let call = QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(call.opened(), OPEN);
    assert_eq!(call.ask(QUERY), Ok(ANSWER.to_vec()));

    let (organization, kind, token) = hosted.asked.recv().unwrap();
    assert_eq!(
        (organization.as_str(), kind),
        (ORGANIZATION, TeamKind::Query)
    );
    assert!(token.starts_with("dk1.mdev-1."));
}

#[test]
fn a_command_comes_with_its_client_id_and_attestation() {
    const COMMAND: &[u8] = br#"{ "frame": "command" }"#;
    const ATTESTATION: &[u8] = br#"{ "frame": "attestation" }"#;
    const REPLY: &[u8] = br#"{"frame":"reply"}"#;
    let hosted = Hosted::start(|method, frames| match method {
        "open" => frame_of(OPEN),
        "command" => {
            assert_eq!(frames, [b"client-1".as_slice(), COMMAND, ATTESTATION]);
            frame_of(REPLY)
        }
        other => panic!("{other}"),
    });
    let call = CommandCall::open(&hosted.host, "client-1", sign).expect("opened");
    assert_eq!(call.send(COMMAND, ATTESTATION), Ok(REPLY.to_vec()));
}

#[test]
fn a_join_is_answered_frame_by_frame_and_stops_at_a_refusal() {
    const CHALLENGE: &[u8] = br#"{"frame":"challenge"}"#;
    const JOINED: &[u8] = br#"{"frame":"joined"}"#;
    let hosted = Hosted::start(|method, frames| match (method, frames) {
        ("open", _) => frame_of(OPEN),
        ("commit", [b"{\"frame\":\"commit\"}"]) => frame_of(CHALLENGE),
        ("commit", _) => Reply::Refused(REFUSED.to_vec()),
        ("request", [b"{\"frame\":\"request\"}"]) => frame_of(JOINED),
        other => panic!("{other:?}"),
    });
    let call = JoinCall::open(&hosted.host, sign).expect("opened");
    let (challenge, rest) = call.commit(br#"{"frame":"commit"}"#).expect("challenged");
    assert_eq!(challenge, CHALLENGE);
    assert_eq!(rest.request(br#"{"frame":"request"}"#), Ok(JOINED.to_vec()));

    let call = JoinCall::open(&hosted.host, sign).expect("opened");
    let refused = call.commit(br#"{"frame":"spent"}"#).err();
    assert_eq!(refused, Some(HubClientError::Refused(REFUSED.to_vec())));
}

/// A frozen organization refuses at once. A removed device on a query is opened
/// like anyone, because its query says where its log ends.
#[test]
fn a_refusal_is_carried_in_place_of_open_and_after_a_query() {
    let refused = || HubClientError::Refused(REFUSED.to_vec());
    let hosted = Hosted::start(|_, _| Reply::Refused(REFUSED.to_vec()));
    assert_eq!(QueryCall::open(&hosted.host, sign).err(), Some(refused()));

    let hosted = Hosted::start(|method, _| match method {
        "open" => frame_of(OPEN),
        _ => Reply::Refused(REFUSED.to_vec()),
    });
    let call = QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(call.ask(QUERY), Err(refused()));
}

/// With a refusal the host has said everything, and it waits for nothing more.
#[test]
fn a_refusal_ends_the_connection_in_order() {
    let hosted = Hosted::start(|method, _| match method {
        "open" => Reply::Refused(REFUSED.to_vec()),
        other => panic!("{other} after a refusal"),
    });
    let mut tls = hosted.session();
    greet(&mut tls, TeamKind::Query);
    hello::read_ack(&mut tls).expect("acknowledged");
    let refused = frame::read_bytes(&mut tls, MAX_TEAM_REQUEST_BYTES).expect("refused");
    assert_eq!(refused, REFUSED);
    assert_eq!(end_of(&mut tls), End::InOrder);
}

/// A gate is another's code. When it panics, that connection is lost and nothing
/// else: its place comes back, and the link can still be stopped.
#[test]
fn a_gate_that_panics_costs_one_connection_and_no_place() {
    let hosted = Hosted::start(|method, frames| match (method, frames) {
        ("open", _) => frame_of(OPEN),
        ("query", [b"{\"frame\":\"panic\"}"]) => panic!("the scripted panic"),
        _ => frame_of(br#"{"frame":"answer"}"#),
    });
    for _ in 0..places::TEAM.threads() + 1 {
        let call = QueryCall::open(&hosted.host, sign).expect("a place is free");
        let outcome = call.ask(br#"{"frame":"panic"}"#);
        assert_eq!(outcome, Err(HubClientError::ConnectionLost));
    }
    let call = QueryCall::open(&hosted.host, sign).expect("still served");
    assert!(call.ask(QUERY).is_ok());
}

/// No byte, and a close in order, whatever the reason was.
#[test]
fn a_caller_the_gate_does_not_admit_meets_silence() {
    let hosted = Hosted::start(|method, _| panic!("{method} of a caller who was not admitted"));
    let outcome = QueryCall::open(&hosted.host, |session| Ok(token("mdev-unknown", session)));
    assert_eq!(outcome.err(), Some(HubClientError::Silent));
    // A token from another session, and one that is none.
    for replayed in [token("mdev-1", &[7; 32]), String::new()] {
        let outcome = QueryCall::open(&hosted.host, |_| Ok(replayed));
        assert_eq!(outcome.err(), Some(HubClientError::Silent));
    }
}

/// The phones pin the same certificate, so a relay can bring a phone's dial to
/// this link. A phone deletes its pairing on a close in order before any answer,
/// so it must not get one here. The gate is not asked. Nor is an answer to a
/// server key or a folder taken here: only this home's own paired phones give
/// one.
#[test]
fn a_phone_brought_to_the_team_link_is_cut_off_and_not_told_it_was_removed() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let paired = "A".repeat(43);
    let key_answer = HubRequest::SshKeyAnswerV1 {
        answer: dure_hub_protocol::ssh_key_ask::SshKeyAnswer {
            host_id: "host-1".into(),
            name: "db".into(),
            fingerprint: "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A".into(),
            since: "2026-12-15T03:01:00Z".into(),
            accept: true,
        },
    };
    let folder_answer = HubRequest::FolderAnswerV1 {
        answer: dure_hub_protocol::folder_question::FolderAnswer {
            operation_id: "start-1".into(),
            folder: "/Users/dev/outside".into(),
            provider_id: "claude".into(),
            account: None,
            server: None,
            trust: true,
        },
    };
    let reads = [HubRequest::Catalog, HubRequest::LaunchOffer];
    let server_key = HubRequest::ServerKeyV1 {
        public_key: Some(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ"
                .parse()
                .unwrap(),
        ),
    };
    for request in reads
        .into_iter()
        .chain([key_answer, folder_answer, server_key])
    {
        let mut tls = hosted.session();
        let hello = hello::encode_hello_for(&paired, request).unwrap();
        tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
        assert_eq!(end_of(&mut tls), End::Cut);
    }
    let older = &[&rustls::version::TLS12];
    let mut tls = hosted.session_over(older);
    let hello = hello::encode_hello(&paired).unwrap();
    tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
    assert_eq!(end_of(&mut tls), End::Cut);
    assert!(hosted.asked.try_recv().is_err());
}

/// The list of sessions, with what the owner's agents ask, is the owner's
/// phones' alone (#2011): a member who asks for it on the members' link is cut
/// off before the gate is asked.
#[test]
fn a_members_token_reads_no_list_on_the_team_link() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let mut tls = hosted.session();
    let hello = hello::encode_hello_for(&token("mdev-1", &[7; 32]), HubRequest::Catalog).unwrap();
    tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
    assert_eq!(end_of(&mut tls), End::Cut);
    assert!(hosted.asked.try_recv().is_err());
}

/// A phone's chat kinds are no team kind. A member's token, or a paired
/// phone's, that asks one on the team link is cut off before the gate is
/// asked. Nothing on this link reaches a conversation, so nothing here can
/// write the person's message, marked or not (#2239).
#[test]
fn a_chat_message_brought_to_the_team_link_reaches_no_conversation() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let send = || HubRequest::AgentChatSendV1 {
        box_id: "this-laptop".into(),
        agent_id: "agent-1".into(),
        action_id: "press-1".into(),
        text: "Go on with the goal".into(),
    };
    let mut member = hosted.session();
    let session = member
        .conn
        .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
        .unwrap();
    let hello = hello::encode_hello_for(&token("mdev-1", &session), send()).unwrap();
    member
        .write_all(&hello)
        .and_then(|()| member.flush())
        .unwrap();
    assert_eq!(end_of(&mut member), End::Cut);
    let mut phone = hosted.session();
    let hello = hello::encode_hello_for(&"A".repeat(43), send()).unwrap();
    phone
        .write_all(&hello)
        .and_then(|()| phone.flush())
        .unwrap();
    assert_eq!(end_of(&mut phone), End::Cut);
    assert!(hosted.asked.try_recv().is_err());
}

/// A host whose store failed did not judge the member, so this is not its
/// silence: no byte, and an end like any lost connection's. The app only tries
/// again, and the owner can be told which organization it is, until one of its
/// callers is admitted again. Nobody else can take that word back.
#[test]
fn a_gate_that_cannot_tell_is_a_lost_connection_and_is_kept_for_the_owner() {
    let hosted = Hosted::start(|_, _| frame_of(OPEN));
    let broken = |session: &SessionValue| Ok(token("mdev-broken", session));
    assert_eq!(hosted.faults.organizations(), [""; 0]);
    for _ in 0..2 {
        let outcome = QueryCall::open(&hosted.host, broken);
        assert_eq!(outcome.err(), Some(HubClientError::ConnectionLost));
        assert_eq!(hosted.faults.organizations(), [ORGANIZATION]);
    }
    let mut tls = hosted.session();
    greet_as("mdev-broken", &mut tls, TeamKind::Query);
    assert_eq!(end_of(&mut tls), End::Cut);

    // Another organization's caller says nothing about this one's store.
    let other = TeamHost {
        organization_id: "org-2".to_string(),
        ..hosted.host.clone()
    };
    QueryCall::open(&other, sign).expect("opened");
    // Nor does a stranger, with a token that proves nobody or over TLS 1.2.
    let stranger = QueryCall::open(&hosted.host, |_| Ok("dk1.mdev-1.00".to_string()));
    assert_eq!(stranger.err(), Some(HubClientError::Silent));
    let mut tls = hosted.session_over(&[&rustls::version::TLS12]);
    greet(&mut tls, TeamKind::Query);
    assert_eq!(end_of(&mut tls), End::InOrder);
    assert_eq!(hosted.faults.organizations(), [ORGANIZATION]);
    // Nor whoever is admitted without being a member: anyone with a link gets that far.
    JoinCall::open(&hosted.host, as_caller("inv-1")).expect("a join");
    assert_eq!(hosted.faults.organizations(), [ORGANIZATION]);
    for device in ["wait-1", "gone-1"] {
        QueryCall::open(&hosted.host, as_caller(device)).expect("opened");
        assert_eq!(hosted.faults.organizations(), [ORGANIZATION], "{device}");
    }

    QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(hosted.faults.organizations(), [""; 0]);
}

#[test]
fn a_gate_may_read_the_faults_while_it_says_whose_place_a_caller_takes() {
    let faults = Arc::new(TeamFaults::default());
    faults.note(ORGANIZATION, &Admission::NotJudged);
    let admission = Admission::Admitted(Box::new(ScriptedCaller {
        id: "mdev-1".to_string(),
        place: TeamPlace::Member,
        script: Arc::new(answering),
        faults: Arc::clone(&faults),
    }));
    let (done, noted) = channel();
    let noting = Arc::clone(&faults);
    std::thread::spawn(move || {
        noting.note(ORGANIZATION, &admission);
        let _ = done.send(());
    });
    let noted = noted.recv_timeout(Duration::from_secs(20));
    noted.expect("the gate was asked under the lock");
    assert_eq!(faults.organizations(), [""; 0]);
}

#[test]
fn the_list_of_faults_is_bounded() {
    let faults = TeamFaults::default();
    for organization in 0..MAX_FAULTS * 2 {
        faults.note(&format!("org-{organization}"), &Admission::NotJudged);
    }
    assert_eq!(faults.organizations().len(), MAX_FAULTS);
}

/// An organization where nothing happens: it says so once the wait is over.
fn nothing_happens(method: &str, frames: &[&[u8]]) -> Reply {
    if method != "next" {
        return answering(method, frames);
    }
    let wait = std::str::from_utf8(frames[0]).unwrap().parse().unwrap();
    std::thread::sleep(Duration::from_millis(wait));
    frame_of(QUIET)
}

fn watch(hosted: &Hosted, device: &'static str) -> Result<Watch, HubClientError> {
    Watch::open(&hosted.host, WATCH, as_caller(device))
}

/// What `watch` ends with, after whatever comes before it.
fn last_of(watch: &mut Watch) -> HubClientError {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Err(error) = watch.next_frame() {
            return error;
        }
    }
    panic!("the watch goes on");
}

/// Shorter than in use, and still longer than a machine under load takes a breath.
const BRISK: Clocks = Clocks {
    quiet: Duration::from_millis(100),
    ping: Duration::from_secs(3),
    ..CLOCKS
};

#[test]
fn a_watch_is_told_what_the_gate_has_byte_for_byte_until_it_refuses() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let hosted = Hosted::start(move |method, frames| {
        let mut asked = seen.lock().unwrap();
        asked.push((method.to_string(), frames.concat()));
        match asked.len() {
            1 => frame_of(OPEN),
            2 | 3 => frame_of(WATCHED),
            4 => frame_of(QUIET),
            _ => Reply::Refused(REFUSED.to_vec()),
        }
    });
    let mut watch = watch(&hosted, "mdev-1").expect("a watch");
    assert_eq!(watch.opened(), OPEN);
    assert_eq!(
        watch.next_frame(),
        Ok(WatchFrame::Watched(WATCHED.to_vec()))
    );
    assert_eq!(watch.next_frame(), Ok(WatchFrame::Quiet(QUIET.to_vec())));
    let refused = HubClientError::Refused(REFUSED.to_vec());
    assert_eq!(watch.next_frame(), Err(refused));
    // The gate gets the contract's eight seconds to find something to say.
    let next = || ("next".to_string(), b"8000".to_vec());
    let begun = ("watch".to_string(), WATCH.to_vec());
    let opened = ("open".to_string(), Vec::new());
    assert_eq!(
        *asked.lock().unwrap(),
        [opened, begun, next(), next(), next()]
    );
}

#[test]
fn a_watch_the_gate_refuses_at_once_ends_in_order() {
    let hosted = Hosted::start(|method, _| match method {
        "open" => frame_of(OPEN),
        "watch" => Reply::Refused(REFUSED.to_vec()),
        other => panic!("{other} after a refusal"),
    });
    let mut tls = hosted.session();
    greet(&mut tls, TeamKind::Watch);
    hello::read_ack(&mut tls).expect("acknowledged");
    frame::read_bytes(&mut tls, MAX_TEAM_SMALL_BYTES).expect("opened");
    let begin = frame::encode_bytes(WATCH, MAX_TEAM_SMALL_BYTES).unwrap();
    tls.write_all(&begin).and_then(|()| tls.flush()).unwrap();
    let refused = frame::read_bytes(&mut tls, MAX_TEAM_REQUEST_BYTES).expect("refused");
    assert_eq!(refused, REFUSED);
    assert_eq!(end_of(&mut tls), End::InOrder);
}

/// A call has an end and a watch has none, while its client pings. One that only
/// reads is let go, without a word that could be taken for a refusal.
#[test]
fn a_watch_lasts_while_its_client_pings() {
    let clocks = Clocks {
        call: Duration::from_secs(2),
        ping: Duration::from_secs(4),
        ..BRISK
    };
    let mut hosted = Hosted::with_clocks(clocks, nothing_happens);
    let started = Instant::now();
    let mut silent = watch(&hosted, "mdev-1").expect("a watch");
    assert_eq!(last_of(&mut silent), HubClientError::ConnectionLost);
    assert!(started.elapsed() >= clocks.ping, "{:?}", started.elapsed());

    hosted.host.clocks.ping = Duration::from_millis(200);
    let mut watch = watch(&hosted, "mdev-1").expect("a watch");
    let started = Instant::now();
    while started.elapsed() < clocks.ping * 3 / 2 {
        assert_eq!(watch.next_frame(), Ok(WatchFrame::Quiet(QUIET.to_vec())));
    }
}

/// A laptop that changes networks leaves a watch behind that nobody reads. It must not
/// be told that the host is busy with it, however full the host is.
#[test]
fn a_devices_new_watch_ends_its_older_one_and_has_its_place() {
    // Longer than `last_of` waits, so nothing but the newer one ends the older.
    let clocks = Clocks {
        ping: Duration::from_secs(120),
        ..BRISK
    };
    let hosted = Hosted::with_clocks(clocks, nothing_happens);
    let mut older = watch(&hosted, "mdev-1").expect("a watch");
    let mut others = watch(&hosted, "mdev-2").expect("another device's watch");
    let call = QueryCall::open(&hosted.host, as_caller("mdev-1")).expect("a call");
    let _members: Vec<_> = (3..24)
        .map(|device| {
            let device = format!("mdev-{device}");
            QueryCall::open(&hosted.host, move |session| Ok(token(&device, session)))
                .expect("a place")
        })
        .collect();
    busy(watch(&hosted, "mdev-99").err());

    let mut newer = watch(&hosted, "mdev-1").expect("the older one's place");
    assert_eq!(last_of(&mut older), HubClientError::ConnectionLost);
    busy(watch(&hosted, "mdev-99").err());
    assert_eq!(newer.next_frame(), Ok(WatchFrame::Quiet(QUIET.to_vec())));
    assert!(others.next_frame().is_ok(), "another device's watch ended");
    call.ask(QUERY).expect("its call goes on");
}

/// A watch that made room keeps its thread until the gate's wait is over.
#[test]
fn a_device_that_watches_again_and_again_uses_up_only_its_own_places() {
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let (waits, waiting) = channel();
    let waits = Mutex::new(waits);
    let hosted = Hosted::start(move |method, frames| {
        if method == "next" {
            let _ = waits.lock().unwrap().send(());
            let _ = released.lock().unwrap().recv();
        }
        answering(method, frames)
    });
    // Dropped before the hub is, which waits for its threads.
    let release = release;
    let _watches: Vec<_> = (0..8 + places::LEAVING)
        .map(|_| {
            let begun = watch(&hosted, "mdev-1").expect("a watch");
            // Its thread is the gate's now, and stays when the next one ends it.
            waiting.recv_timeout(Duration::from_secs(20)).unwrap();
            begun
        })
        .collect();
    busy(watch(&hosted, "mdev-1").err());
    watch(&hosted, "mdev-2").expect("another member's watch");
    drop(release);
}

/// This gate does not end a wait for a removal. So what the watch hears is what the
/// hub asked for itself when it ended the watch.
#[test]
fn a_removed_devices_watch_ends_and_hears_why() {
    let mut hosted = Hosted::with_clocks(BRISK, |method, frames| match (method, frames) {
        ("next", [b"0"]) => Reply::Refused(REFUSED.to_vec()),
        _ => nothing_happens(method, frames),
    });
    hosted.host.clocks.ping = Duration::from_millis(200);
    let mut removed = watch(&hosted, "mdev-1").expect("a watch");
    let mut other = watch(&hosted, "mdev-2").expect("another device's watch");
    // A device's id is its organization's own.
    let elsewhere = TeamHost {
        organization_id: "org-2".to_string(),
        ..hosted.host.clone()
    };
    let mut elsewhere = Watch::open(&elsewhere, WATCH, sign).expect("a watch elsewhere");

    // The phones' way of closing finds no member's device.
    hosted.link.disconnect_device("mdev-1");
    assert!(removed.next_frame().is_ok());

    let started = Instant::now();
    hosted.link.close_team_device(ORGANIZATION, "mdev-1");
    let refused = HubClientError::Refused(REFUSED.to_vec());
    assert_eq!(last_of(&mut removed), refused);
    assert!(started.elapsed() < relay_dial::LAST_WORDS);
    for _ in 0..5 {
        assert!(other.next_frame().is_ok() && elsewhere.next_frame().is_ok());
    }
}

/// The gate was waiting when the member was removed, and comes back with an event.
#[test]
fn a_removed_device_is_told_nothing_that_happened_since() {
    let (waits, waiting) = channel();
    let (happen, happened) = channel::<()>();
    let (waits, happened) = (Mutex::new(waits), Mutex::new(happened));
    let hosted = Hosted::start(move |method, frames| match (method, frames) {
        ("next", [b"0"]) => Reply::Refused(REFUSED.to_vec()),
        ("next", _) => {
            let _ = waits.lock().unwrap().send(());
            let _ = happened.lock().unwrap().recv();
            frame_of(WATCHED)
        }
        _ => answering(method, frames),
    });
    let happen = happen;
    let mut watch = watch(&hosted, "mdev-1").expect("a watch");
    waiting.recv_timeout(Duration::from_secs(20)).unwrap();
    hosted.link.close_team_device(ORGANIZATION, "mdev-1");
    happen.send(()).unwrap();
    let refused = HubClientError::Refused(REFUSED.to_vec());
    assert_eq!(watch.next_frame(), Err(refused));
}

/// The gate's wait may take its full time, and the last words have ten seconds.
#[test]
fn a_watch_that_is_ending_does_not_wait_to_hear_why() {
    let link = Arc::new(std::sync::OnceLock::<Arc<RelayLink>>::new());
    let gates = Arc::clone(&link);
    let hosted = Hosted::start(move |method, frames| match (method, frames) {
        ("watch", _) => {
            let link = gates.get().expect("the link");
            link.close_team_device(ORGANIZATION, "mdev-1");
            frame_of(b"")
        }
        ("next", [b"0"]) => Reply::Refused(REFUSED.to_vec()),
        ("next", _) => panic!("the gate was asked to wait"),
        _ => answering(method, frames),
    });
    assert!(link.set(Arc::clone(&hosted.link)).is_ok());
    let mut watch = watch(&hosted, "mdev-1").expect("a watch");
    let refused = HubClientError::Refused(REFUSED.to_vec());
    assert_eq!(watch.next_frame(), Err(refused));
}

/// This gate opens everything for it. A query is all that a removed device has.
#[test]
fn a_device_let_in_as_removed_has_a_query_and_nothing_else() {
    // What it gets, and what the gate was asked.
    let outcome = |call: fn(&Hosted) -> Result<(), HubClientError>| {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let hosted = Hosted::start(move |method, frames| {
            seen.lock().unwrap().push(method.to_string());
            match method {
                "next" => frame_of(WATCHED),
                _ => answering(method, frames),
            }
        });
        let got = call(&hosted);
        drop(hosted);
        let asked = asked.lock().unwrap().join(" ");
        (got, asked)
    };
    let nothing = (Err(HubClientError::ConnectionLost), "open".to_string());
    let watched = outcome(|hosted| watch(hosted, "gone-1")?.next_frame().map(drop));
    assert_eq!(watched, nothing);
    let commanded = outcome(|hosted| {
        CommandCall::open(&hosted.host, "client-1", as_caller("gone-1"))?
            .send(br#"{"frame":"command"}"#, br#"{"frame":"attestation"}"#)
            .map(drop)
    });
    assert_eq!(commanded, nothing);
    let queried = outcome(|hosted| {
        QueryCall::open(&hosted.host, as_caller("gone-1"))?
            .ask(QUERY)
            .map(drop)
    });
    assert_eq!(queried, (Ok(()), "open query".to_string()));
}

/// It reads the log up to its removal, 50 entries at a time and each page on a
/// connection of its own. It has one place for that, and another removed device the
/// organization's other one.
#[test]
fn a_removed_device_reads_the_log_page_by_page() {
    const ENTRIES: usize = 120;
    // Each query names the entry it has got to, and each refusal the last one it holds.
    let number = |frame: &[u8]| -> usize {
        let frame: serde_json::Value = serde_json::from_slice(frame).unwrap();
        usize::try_from(frame["entry"].as_u64().expect("a page")).unwrap()
    };
    let hosted = Hosted::start(move |method, frames| match method {
        "query" => {
            let last = (number(frames[0]) + 50).min(ENTRIES);
            Reply::Refused(format!(r#"{{"frame":"refused","entry":{last}}}"#).into_bytes())
        }
        _ => answering(method, frames),
    });
    hosted.link.close_team_device(ORGANIZATION, "gone-1");
    let _other = QueryCall::open(&hosted.host, as_caller("gone-2")).expect("the other place");

    let (mut entry, mut pages) = (0, Vec::new());
    let deadline = Instant::now() + Duration::from_secs(20);
    while entry < ENTRIES {
        let query = format!(r#"{{"frame":"query","entry":{entry}}}"#);
        let page = QueryCall::open(&hosted.host, as_caller("gone-1"))
            .and_then(|call| call.ask(query.as_bytes()));
        match page {
            Err(HubClientError::Refused(page)) if !page.windows(5).any(|at| at == b"retry") => {
                entry = number(&page);
                pages.push(entry);
            }
            // The page before has only just been written. An app comes back as well.
            Err(HubClientError::Refused(_)) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            other => panic!("after {pages:?}: {other:?}"),
        }
    }
    assert_eq!(pages, [50, 100, 120]);
}

/// This gate would answer them. The hub does not ask it.
#[test]
fn nothing_a_removed_device_still_sends_reaches_the_gate() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let hosted = Hosted::start(move |method, frames| {
        seen.lock().unwrap().push(method.to_string());
        answering(method, frames)
    });
    let query = QueryCall::open(&hosted.host, sign).expect("opened");
    let command = CommandCall::open(&hosted.host, "client-1", sign).expect("opened");
    hosted.link.close_team_device(ORGANIZATION, "mdev-1");
    assert_eq!(query.ask(QUERY), Err(HubClientError::ConnectionLost));
    let sent = command.send(br#"{"frame":"command"}"#, br#"{"frame":"attestation"}"#);
    assert_eq!(sent, Err(HubClientError::ConnectionLost));
    assert_eq!(*asked.lock().unwrap(), ["open", "open"]);
}

/// Leaving is a command like any other, and its own device is removed by it before the
/// answer is written.
#[test]
fn a_member_who_leaves_gets_the_answer_to_it() {
    let link = Arc::new(std::sync::OnceLock::<Arc<RelayLink>>::new());
    let gates = Arc::clone(&link);
    let hosted = Hosted::start(move |method, frames| {
        if method == "command" {
            let link = gates.get().expect("the link");
            link.close_team_device(ORGANIZATION, "mdev-1");
            return frame_of(br#"{"frame":"reply"}"#);
        }
        answering(method, frames)
    });
    assert!(link.set(Arc::clone(&hosted.link)).is_ok());
    let call = CommandCall::open(&hosted.host, "client-1", sign).expect("opened");
    call.send(br#"{"frame":"command"}"#, br#"{"frame":"attestation"}"#)
        .expect("the answer");
}

/// A gate that has no refusal for it leaves a lost connection, never the close in
/// order that would be the host's word.
#[test]
fn a_watch_that_ends_without_a_refusal_is_a_lost_connection() {
    let hosted = Hosted::with_clocks(BRISK, nothing_happens);
    let mut tls = hosted.session();
    greet(&mut tls, TeamKind::Watch);
    hello::read_ack(&mut tls).expect("acknowledged");
    frame::read_bytes(&mut tls, MAX_TEAM_SMALL_BYTES).expect("opened");
    let begin = frame::encode_bytes(WATCH, MAX_TEAM_SMALL_BYTES).unwrap();
    tls.write_all(&begin).and_then(|()| tls.flush()).unwrap();
    frame::read_bytes(&mut tls, MAX_TEAM_PAGE_BYTES).expect("a frame");
    hosted.link.close_team_device(ORGANIZATION, "mdev-1");
    let end = loop {
        match frame::read_bytes(&mut tls, MAX_TEAM_PAGE_BYTES) {
            Ok(frame) => assert_eq!(frame, QUIET),
            Err(end) => break end,
        }
    };
    assert!(!matches!(end, frame::FrameError::Closed), "closed in order");
}

#[test]
fn a_watched_frame_over_a_mebibyte_is_not_sent() {
    for (over, sent) in [(0, true), (1, false)] {
        let hosted = Hosted::with_clocks(BRISK, move |method, frames| {
            if method != "next" {
                return answering(method, frames);
            }
            let mut page = WATCHED.to_vec();
            page.resize(MAX_WATCHED_BYTES + over, b' ');
            Reply::Frame(page)
        });
        let mut watch = watch(&hosted, "mdev-1").expect("a watch");
        // More than one: the socket has to take a whole page every time.
        for _ in 0..8 {
            match watch.next_frame() {
                Ok(WatchFrame::Watched(page)) => {
                    assert!(sent && page.len() == MAX_WATCHED_BYTES);
                }
                other => {
                    assert!(!sent && other == Err(HubClientError::ConnectionLost));
                    break;
                }
            }
        }
    }
}

/// Before 1.3 a token is not bound to its session, so none is looked at.
#[test]
fn a_team_hello_below_tls_1_3_meets_silence_and_the_gate_is_not_asked() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let mut tls = hosted.session_over(&[&rustls::version::TLS12]);
    greet(&mut tls, TeamKind::Query);
    assert_eq!(end_of(&mut tls), End::InOrder);
    assert!(hosted.asked.try_recv().is_err());
}

/// The close in order is this host's word about a hello it judged. A hello that
/// never came whole gets no such word: the app would take it for one.
///
/// The callers say goodbye themselves, so the hub could still answer.
#[test]
fn a_hello_that_did_not_come_whole_ends_without_the_hosts_word() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let hello = hello::encode_hello_for("dk1.mdev-1.00", asking(TeamKind::Query)).unwrap();
    for sent in [b"".as_slice(), &hello[..2], &hello[..20], b"\0\0\0\x02{}"] {
        let mut tls = hosted.session();
        tls.write_all(sent).unwrap();
        tls.conn.send_close_notify();
        tls.flush().unwrap();
        assert_eq!(end_of(&mut tls), End::Cut, "{} bytes", sent.len());
    }
    assert!(hosted.asked.try_recv().is_err());
}

/// The wait for the next bytes, before the hello and within a call. Running out
/// of it is no word of the host's either.
#[test]
fn a_caller_who_says_nothing_is_let_go_without_the_hosts_word() {
    let wait = Duration::from_secs(3);
    let hosted = Hosted::with_clocks(Clocks { wait, ..CLOCKS }, |_, _| frame_of(OPEN));
    let mut idle = hosted.session();
    let started = Instant::now();
    assert_eq!(end_of(&mut idle), End::Cut);
    let took = started.elapsed();
    assert!(took < CONNECTION_TIMEOUT / 2, "let go after {took:?}");

    let call = QueryCall::open(&hosted.host, sign).expect("opened");
    std::thread::sleep(wait * 2);
    assert_eq!(call.ask(QUERY), Err(HubClientError::ConnectionLost));
}

fn dial_ended(end: &std::io::Result<usize>, windows: bool) -> bool {
    // Winsock can report the peer's close as a reset.
    matches!(end, Ok(0))
        || (windows && matches!(end, Err(error) if error.kind() == ErrorKind::ConnectionReset))
}

#[test]
fn a_quiet_dial_must_end_without_sending_a_byte() {
    for windows in [false, true] {
        assert!(dial_ended(&Ok(0), windows));
        assert_eq!(
            dial_ended(&Err(ErrorKind::ConnectionReset.into()), windows),
            windows
        );
        assert!(!dial_ended(&Ok(1), windows));
        for kind in [ErrorKind::TimedOut, ErrorKind::WouldBlock, ErrorKind::Other] {
            assert!(!dial_ended(&Err(kind.into()), windows));
        }
    }
}

/// A relay announces callers and never answers the hub's dials. A dial ends at its
/// deadline, more callers than there are places are still dialled for, and a stop
/// does not wait for the relay.
#[test]
fn a_relay_that_stays_quiet_keeps_no_place_and_no_stop() {
    let pairing = Duration::from_secs(2);
    let quiet = |callers| {
        let relay = OddRelay::start(callers, false);
        let home = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(home.path()).unwrap());
        let link = Arc::new(RelayLink::default());
        let gate = ScriptedGate {
            script: Arc::new(|method, _| panic!("{method}")),
            asked: Mutex::new(channel().0),
        };
        let registration = RelayRegistration {
            endpoint: relay.endpoint.clone(),
            server_id: SERVER_ID.to_string(),
            certificate: Arc::clone(&certificate),
        };
        let tls = listener::server_config(&certificate).unwrap();
        let clocks = Clocks { pairing, ..CLOCKS };
        let gate = Arc::new(gate);
        start_with(&link, registration, tls, gate, Arc::default(), clocks);
        (relay, link)
    };
    let wait = Duration::from_secs(30);

    let (relay, link) = quiet(1);
    let (_, mut dial) = relay.dials.recv_timeout(wait).expect("a dial");
    dial.set_read_timeout(Some(pairing * 4)).unwrap();
    let end = dial.read(&mut [0]);
    assert!(
        dial_ended(&end, cfg!(windows)),
        "the hub still waits: {end:?}"
    );
    link.stop();
    link.join();

    let callers = places::TEAM.threads() * 2;
    let (relay, link) = quiet(callers);
    let mut held = Vec::new();
    for _ in 0..callers {
        let (hello, dial) = relay.dials.recv_timeout(wait).expect("another dial");
        assert_eq!(hello.role, RelayRole::HubData, "a caller was declined");
        held.push(dial);
    }
    let stopped = Instant::now();
    link.stop();
    link.join();
    assert!(stopped.elapsed() < Duration::from_secs(10));
}

/// Whoever dials and proves nothing shares a pool, and the oldest of them goes. A
/// member comes in past more of them than there are threads, without waiting for
/// one of them to run out of time.
#[test]
fn strangers_who_say_nothing_keep_no_member_out() {
    let hosted = Hosted::start(answering);
    let started = Instant::now();
    let mut strangers: Vec<_> = (0..places::TEAM.threads() + 4)
        .map(|_| hosted.session())
        .collect();
    let call = QueryCall::open(&hosted.host, sign).expect("a member comes in");
    assert!(call.ask(QUERY).is_ok());
    assert_eq!(end_of(&mut strangers[0]), End::Cut);
    let took = started.elapsed();
    assert!(took < CONNECTION_TIMEOUT / 2, "took {took:?}");
}

/// One member's app uses up its own places, and is told when to come back.
#[test]
fn a_device_whose_places_are_taken_is_told_the_host_is_busy() {
    let hosted = Hosted::start(answering);
    let held: Vec<_> = (0..8)
        .map(|_| QueryCall::open(&hosted.host, as_caller("mdev-1")).expect("a place"))
        .collect();
    let after = busy(QueryCall::open(&hosted.host, as_caller("mdev-1")).err());
    assert!((2000..=6000).contains(&after), "{after} ms");
    let waits: BTreeSet<_> = (0..8)
        .map(|_| busy(QueryCall::open(&hosted.host, as_caller("mdev-1")).err()))
        .collect();
    assert!(waits.len() > 1, "everyone is told to come back at once");

    QueryCall::open(&hosted.host, as_caller("mdev-2")).expect("another member's place");
    drop(held);
    let deadline = Instant::now() + Duration::from_secs(10);
    while QueryCall::open(&hosted.host, as_caller("mdev-1")).is_err() {
        assert!(Instant::now() < deadline, "no place came back");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The busy answer is all the host says, and it ends the connection itself. Cut off
/// instead, the caller could lose the answer and would not know when to come back.
#[test]
fn a_busy_host_says_so_once_and_ends_the_connection_in_order() {
    let hosted = Hosted::start(answering);
    let _held: Vec<_> = (0..8)
        .map(|_| QueryCall::open(&hosted.host, as_caller("mdev-1")).expect("a place"))
        .collect();
    let mut tls = hosted.session();
    greet(&mut tls, TeamKind::Query);
    hello::read_ack(&mut tls).expect("acknowledged");
    let refused = frame::read_bytes(&mut tls, MAX_TEAM_REQUEST_BYTES).expect("refused");
    busy(Some(HubClientError::Refused(refused)));
    assert_eq!(end_of(&mut tls), End::InOrder);
}

/// Whoever holds a link, waits for the owner or was removed has few places, and
/// none of a member's. However long they stay, no member is told that the host is
/// busy.
#[test]
fn nobody_beside_the_members_makes_a_member_wait() {
    let hosted = Hosted::start(answering);
    let join = |invite| JoinCall::open(&hosted.host, as_caller(invite));
    let _joins = [
        join("inv-1").expect("a join"),
        join("inv-2").expect("a join"),
    ];
    busy(join("inv-1").err());
    busy(join("inv-3").err());
    let ask = |device| QueryCall::open(&hosted.host, as_caller(device));
    let _aside = ["wait-1", "gone-1"].map(|device| ask(device).expect("a place aside"));
    for device in ["wait-1", "wait-2", "gone-1", "gone-2"] {
        busy(ask(device).err());
    }
    // Two places each stay free for the two other organizations of this host.
    let other = TeamHost {
        organization_id: "org-2".to_string(),
        ..hosted.host.clone()
    };
    let _others =
        ["inv-4", "inv-5"].map(|invite| JoinCall::open(&other, as_caller(invite)).expect("a join"));

    // So do four members' places each.
    let members: Vec<_> = (0..24)
        .map(|device| {
            let device = format!("mdev-{device}");
            QueryCall::open(&hosted.host, move |session| Ok(token(&device, session)))
        })
        .collect();
    assert!(members.iter().all(Result::is_ok));
    busy(ask("mdev-29").err());
}

/// Two people with links keep both places for joins. Whoever is told to come back
/// meanwhile is judged, and the host is never asked to open: an invite's ten hellos
/// are counted there, so those two use up nobody else's invite.
#[test]
fn a_join_that_is_told_to_come_back_is_never_opened() {
    let opened = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&opened);
    let hosted = Hosted::start(move |method, frames| {
        *counted.lock().unwrap() += usize::from(method == "open");
        answering(method, frames)
    });
    let join = |invite| JoinCall::open(&hosted.host, as_caller(invite));
    let _joins = [
        join("inv-1").expect("a join"),
        join("inv-2").expect("a join"),
    ];
    for _ in 0..12 {
        busy(join("inv-3").err());
    }
    assert_eq!(hosted.asked.try_iter().count(), 14);
    assert_eq!(*opened.lock().unwrap(), 2);
}

fn answering(method: &str, _: &[&[u8]]) -> Reply {
    frame_of(match method {
        "open" => OPEN,
        _ => br#"{"frame":"answer"}"#,
    })
}

fn as_caller(id: &'static str) -> impl FnOnce(&SessionValue) -> Result<String, String> {
    move |session| Ok(token(id, session))
}

/// The milliseconds a busy host asked for.
fn busy(outcome: Option<HubClientError>) -> u64 {
    let Some(HubClientError::Refused(frame)) = outcome else {
        panic!("not refused: {outcome:?}");
    };
    let frame: serde_json::Value = serde_json::from_slice(&frame).unwrap();
    frame["retryAfterMs"].as_u64().expect("when to come back")
}

/// The call has one end, though each of its reads stays short.
#[test]
fn a_member_who_sends_a_byte_at_a_time_does_not_hold_the_call_open() {
    let call = Duration::from_secs(2);
    let clocks = Clocks { call, ..CLOCKS };
    let hosted = Hosted::with_clocks(clocks, |_, _| frame_of(OPEN));
    let mut tls = hosted.session();
    let started = Instant::now();
    greet(&mut tls, TeamKind::Query);
    hello::read_ack(&mut tls).expect("acknowledged");
    let _ = tls.write_all(&1000_u32.to_be_bytes());
    while tls.write_all(b" ").and_then(|()| tls.flush()).is_ok() {
        assert!(started.elapsed() < call * 5, "the hub still reads");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(started.elapsed() >= call, "cut early");
}

/// A page over its bound is not written, and its connection ends.
#[test]
fn an_answer_over_its_bound_is_not_sent() {
    let hosted = Hosted::start(|method, _| match method {
        "open" => frame_of(OPEN),
        _ => frame_of(&vec![b' '; MAX_TEAM_PAGE_BYTES + 1]),
    });
    let call = QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(call.ask(QUERY), Err(HubClientError::ConnectionLost));
}

/// A refusal has its own bound, also where a small frame belongs.
#[test]
fn a_large_refusal_is_sent_in_place_of_open() {
    let proof = "p".repeat(MAX_TEAM_REQUEST_BYTES - 64);
    let refusal = format!(r#"{{"frame":"refused","document":"{proof}"}}"#).into_bytes();
    let sent = refusal.clone();
    let hosted = Hosted::start(move |_, _| Reply::Refused(sent.clone()));
    let outcome = CommandCall::open(&hosted.host, "client-1", sign);
    assert_eq!(outcome.err(), Some(HubClientError::Refused(refusal)));
}

/// Each frame a client writes, one byte over its bound: the gate never sees it.
#[test]
fn a_clients_frame_over_its_bound_does_not_reach_the_gate() {
    const SMALL: usize = MAX_TEAM_SMALL_BYTES;
    const REQUEST: usize = MAX_TEAM_REQUEST_BYTES;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let hosted = Hosted::start(move |method, _| {
        seen.lock().unwrap().push(method.to_string());
        frame_of(br#"{"frame":"next"}"#)
    });
    for (kind, before, bound, reached) in [
        (TeamKind::Query, 0, REQUEST, ["open"].as_slice()),
        (TeamKind::Command, 0, REQUEST, &["open"]),
        (TeamKind::Command, 1, SMALL, &["open"]),
        (TeamKind::Join, 0, SMALL, &["open"]),
        (TeamKind::Join, 1, REQUEST, &["open", "commit"]),
    ] {
        asked.lock().unwrap().clear();
        let mut tls = hosted.session();
        greet(&mut tls, kind);
        hello::read_ack(&mut tls).expect("acknowledged");
        for _ in 0..before {
            let small = frame::encode_bytes(b"{}", SMALL).unwrap();
            tls.write_all(&small).unwrap();
        }
        // The second frame of a command is read together with the first.
        let mut over = frame::encode_bytes(&vec![b' '; bound + 1], bound + 1).unwrap();
        over.extend(frame::encode_bytes(b"{}", SMALL).unwrap());
        // The hub may go while this is still being written.
        let _ = tls.write_all(&over).and_then(|()| tls.flush());
        let _ = tls.read_to_end(&mut Vec::new());
        assert_eq!(*asked.lock().unwrap(), reached, "{kind:?} after {before}");
    }
}

/// When a client pipelines extra frames while the host writes `revoked` and
/// closes, the host drains those unread bytes before shutting down so the
/// client still reads `revoked` and a clean close across repeated attempts.
#[test]
fn a_refusal_survives_pipelined_client_bytes_when_closing() {
    let hosted = Hosted::start(|method, _| match method {
        "open" => Reply::Refused(REFUSED.to_vec()),
        other => panic!("{other} after a refusal"),
    });
    let pipelined = frame::encode_bytes(QUERY, MAX_TEAM_REQUEST_BYTES).expect("encodes");

    for attempt in 0..50 {
        let mut tls = hosted.session();
        greet(&mut tls, TeamKind::Query);
        hello::read_ack(&mut tls).unwrap_or_else(|err| panic!("attempt {attempt} ack: {err:?}"));
        // Pipeline frames immediately after ack while the host is already
        // writing `revoked` and closing the session.
        for _ in 0..3 {
            let _ = tls.write_all(&pipelined);
        }
        let _ = tls.flush();
        let refused = frame::read_bytes(&mut tls, MAX_TEAM_REQUEST_BYTES)
            .unwrap_or_else(|err| panic!("attempt {attempt} refused: {err:?}"));
        assert_eq!(refused, REFUSED, "attempt {attempt}");
        assert_eq!(end_of(&mut tls), End::InOrder, "attempt {attempt}");
    }
}

/// The close-drain helper must not hang if a peer keeps writing or stays open
/// indefinitely after the host sends `close_notify`.
#[test]
fn close_drain_is_bounded_by_bytes_and_timeout() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
    let address = listener.local_addr().expect("bound");
    let writer = std::thread::spawn(move || {
        let mut peer = TcpStream::connect(address).expect("connected");
        let chunk = [b'x'; 4096];
        while peer.write_all(&chunk).is_ok() {}
    });
    let (mut server, _) = listener.accept().expect("accepted");
    let started = Instant::now();
    drain_after_close_notify(&mut server, Duration::from_secs(5), 8 * 1024);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "drain did not stop at its byte bound"
    );
    drop(server);
    writer.join().expect("writer finished");

    let _idle_peer = TcpStream::connect(address).expect("connected");
    let (mut server, _) = listener.accept().expect("accepted");
    let started = Instant::now();
    drain_after_close_notify(&mut server, Duration::from_millis(80), 8 * 1024);
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(60), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}
