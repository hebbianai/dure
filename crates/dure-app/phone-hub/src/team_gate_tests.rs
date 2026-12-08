//! The gate's carrier with the client a member's app uses, through a real relay.
//! The gate is scripted and the documents are stand-ins: the hub moves them as
//! bytes.

use super::*;
use crate::identity::load_or_create_certificate;
use crate::test_phone;
use dure_hub_client::team::{CommandCall, JoinCall, QueryCall, TeamClocks, TeamHost, Watch};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayChallenge, RelayControlEvent, encode_nonce,
};
use std::io::{ErrorKind, Read as _};
use std::net::TcpListener;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

const SERVER_ID: &str = "team-server-1";
const ORGANIZATION: &str = "org-1";
const OPEN: &[u8] = br#"{"frame":"open","uses":1}"#;
const REFUSED: &[u8] = br#"{ "frame": "refused", "document": { "refused": "revoked" } }"#;
const QUERY: &[u8] = br#"{ "frame": "query" }"#;

type Script = dyn Fn(&str, &[&[u8]]) -> Reply + Send + Sync;

/// Admits `mdev-1` when it signed this session as [`token`] does, and answers
/// with a script. For `mdev-broken` it fails, and it knows nobody else.
struct ScriptedGate {
    script: Arc<Script>,
    asked: Mutex<Sender<(String, TeamKind, String)>>,
}

struct ScriptedCaller(Arc<Script>);

impl TeamGate for ScriptedGate {
    fn admit(&self, hello: &TeamHello<'_>) -> Admission {
        let asked = (
            hello.organization_id.to_string(),
            hello.kind,
            hello.token.to_string(),
        );
        let _ = self.asked.lock().unwrap().send(asked);
        if hello.token == token("mdev-1", hello.session) {
            Admission::Admitted(Box::new(ScriptedCaller(Arc::clone(&self.script))))
        } else if hello.token == token("mdev-broken", hello.session) {
            Admission::NotJudged
        } else {
            Admission::Unknown
        }
    }
}

impl TeamCaller for ScriptedCaller {
    fn id(&self) -> &str {
        "mdev-1"
    }
    fn open(&mut self) -> Reply {
        (self.0)("open", &[])
    }
    fn query(&mut self, query: &[u8]) -> Reply {
        (self.0)("query", &[query])
    }
    fn command(&mut self, client_id: &str, command: &[u8], attestation: &[u8]) -> Reply {
        (self.0)("command", &[client_id.as_bytes(), command, attestation])
    }
    fn commit(&mut self, commit: &[u8]) -> Reply {
        (self.0)("commit", &[commit])
    }
    fn request(&mut self, request: &[u8]) -> Reply {
        (self.0)("request", &[request])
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
    for _ in 0..PLACES + 1 {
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
/// so it must not get one here. The gate is not asked.
#[test]
fn a_phone_brought_to_the_team_link_is_cut_off_and_not_told_it_was_removed() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let paired = "A".repeat(43);
    for request in [HubRequest::Catalog, HubRequest::LaunchOffer] {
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

    QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(hosted.faults.organizations(), [""; 0]);
}

#[test]
fn the_list_of_faults_is_bounded() {
    let faults = TeamFaults::default();
    for organization in 0..MAX_FAULTS * 2 {
        faults.note(&format!("org-{organization}"), &Admission::NotJudged);
    }
    assert_eq!(faults.organizations().len(), MAX_FAULTS);
}

/// A kind that is not served yet says nothing about the member who asks. Read as
/// the host's silence, it would count towards offering to remove the workspace.
#[test]
fn a_members_watch_is_a_lost_connection_until_it_is_served() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let outcome = Watch::open(&hosted.host, br#"{"frame":"watch"}"#, sign);
    assert_eq!(outcome.err(), Some(HubClientError::ConnectionLost));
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

/// A relay announces callers and never answers the hub's dials. Each place comes
/// back at the deadline, and a stop does not wait for the relay.
#[test]
fn a_relay_that_stays_quiet_keeps_no_place_and_no_stop() {
    let home = tempfile::tempdir().unwrap();
    let certificate = Arc::new(load_or_create_certificate(home.path()).unwrap());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let (dialled, dials) = channel();
    std::thread::spawn(move || {
        let (mut control, _) = listener.accept().unwrap();
        register_anyone(&mut control);
        let _held = announce_to_no_end(&mut control, &listener, &dialled);
    });
    let link = Arc::new(RelayLink::default());
    let gate = ScriptedGate {
        script: Arc::new(|method, _| panic!("{method}")),
        asked: Mutex::new(channel().0),
    };
    let clocks = Clocks {
        pairing: Duration::from_secs(2),
        ..CLOCKS
    };
    let registration = RelayRegistration {
        endpoint,
        server_id: SERVER_ID.to_string(),
        certificate: Arc::clone(&certificate),
    };
    let tls = listener::server_config(&certificate).unwrap();
    start_with(
        &link,
        registration,
        tls,
        Arc::new(gate),
        Arc::default(),
        clocks,
    );

    // One more than there are places: one of them came back.
    for _ in 0..=PLACES {
        dials
            .recv_timeout(Duration::from_secs(30))
            .expect("another dial");
    }
    let stopped = Instant::now();
    link.stop();
    link.join();
    assert!(stopped.elapsed() < Duration::from_secs(10));
}

/// The relay's side of a registration, without looking at the proof.
fn register_anyone(control: &mut TcpStream) {
    frame::read_bytes(control, MAX_RELAY_FRAME_BYTES).unwrap();
    let challenge = RelayChallenge {
        relay_protocol_version: RELAY_PROTOCOL_VERSION,
        nonce: encode_nonce(&[1; 32]),
    };
    let challenge = frame::encode(&challenge, MAX_RELAY_FRAME_BYTES).unwrap();
    control.write_all(&challenge).unwrap();
    frame::read_bytes(control, MAX_RELAY_FRAME_BYTES).unwrap();
    let registered = frame::encode(&RelayControlEvent::Registered, MAX_RELAY_FRAME_BYTES).unwrap();
    control.write_all(&registered).unwrap();
}

/// Announce callers until the hub leaves, holding every dial and answering none.
fn announce_to_no_end(
    control: &mut TcpStream,
    listener: &TcpListener,
    dialled: &Sender<()>,
) -> Vec<TcpStream> {
    let mut held = Vec::new();
    listener.set_nonblocking(true).unwrap();
    for caller in 0.. {
        let incoming = RelayControlEvent::Incoming {
            connection_id: format!("caller-{caller}"),
        };
        let incoming = frame::encode(&incoming, MAX_RELAY_FRAME_BYTES).unwrap();
        if control.write_all(&incoming).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        while let Ok((data, _)) = listener.accept() {
            held.push(data);
            let _ = dialled.send(());
        }
    }
    held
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
