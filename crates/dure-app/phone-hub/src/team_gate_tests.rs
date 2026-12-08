//! The gate's carrier with the client a member's app uses, through a real relay.
//! The gate is scripted and the documents are stand-ins: the hub moves them as
//! bytes.

use super::*;
use crate::identity::load_or_create_certificate;
use crate::test_phone;
use dure_hub_client::team::{CommandCall, JoinCall, QueryCall, TeamClocks, TeamHost};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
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

/// Admits whoever signed this session as [`token`] does, unless they ask as
/// `mdev-unknown`, and answers with a script.
struct ScriptedGate {
    script: Arc<Script>,
    asked: Mutex<Sender<(String, TeamKind, String)>>,
}

struct ScriptedCaller(Arc<Script>);

impl TeamGate for ScriptedGate {
    fn admit(&self, hello: &TeamHello<'_>) -> Option<Box<dyn TeamCaller>> {
        let asked = (
            hello.organization_id.to_string(),
            hello.kind,
            hello.token.to_string(),
        );
        let _ = self.asked.lock().unwrap().send(asked);
        (hello.token == token("mdev-1", hello.session))
            .then(|| Box::new(ScriptedCaller(Arc::clone(&self.script))) as Box<dyn TeamCaller>)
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

/// A hello of `mdev-1` for a query, on a session the client did not open.
fn greet(tls: &mut test_phone::PhoneStream) {
    let session = tls
        .conn
        .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
        .unwrap();
    let request = HubRequest::TeamQueryV1 {
        organization_id: ORGANIZATION.to_string(),
    };
    let hello = hello::encode_hello_for(&token("mdev-1", &session), request).unwrap();
    tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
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
    greet(&mut tls);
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

/// A phone's kinds are not served on the team's link, and the gate is not asked
/// about them, whatever token comes along.
#[test]
fn a_phones_request_gets_nothing_on_the_team_link() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    for request in [HubRequest::Catalog, HubRequest::LaunchOffer] {
        let mut tls = hosted.session();
        let hello = hello::encode_hello_for(&"A".repeat(43), request).unwrap();
        tls.write_all(&hello).and_then(|()| tls.flush()).unwrap();
        assert_eq!(end_of(&mut tls), End::InOrder);
    }
    assert!(hosted.asked.try_recv().is_err());
}

/// Before 1.3 a token is not bound to its session, so none is looked at.
#[test]
fn a_team_hello_below_tls_1_3_meets_silence_and_the_gate_is_not_asked() {
    let hosted = Hosted::start(|method, _| panic!("{method}"));
    let mut tls = hosted.session_over(&[&rustls::version::TLS12]);
    greet(&mut tls);
    assert_eq!(end_of(&mut tls), End::InOrder);
    assert!(hosted.asked.try_recv().is_err());
}

/// The close in order is this host's word about a hello it judged. A hello that
/// never came whole gets no such word: the app would take it for one.
#[test]
fn a_hello_that_did_not_come_whole_ends_without_the_hosts_word() {
    let clocks = Clocks {
        hello: Duration::from_millis(1500),
        ..CLOCKS
    };
    let hosted = Hosted::with_clocks(clocks, |method, _| panic!("{method}"));
    let request = HubRequest::TeamQueryV1 {
        organization_id: ORGANIZATION.to_string(),
    };
    let hello = hello::encode_hello_for("dk1.mdev-1.00", request).unwrap();

    let mut silent = hosted.session();
    let mut halfway = hosted.session();
    halfway.write_all(&hello[..20]).unwrap();
    halfway.flush().unwrap();
    let mut unreadable = hosted.session();
    unreadable.write_all(b"\0\0\0\x02{}").unwrap();
    unreadable.flush().unwrap();
    for tls in [&mut silent, &mut halfway, &mut unreadable] {
        assert_eq!(end_of(tls), End::Cut);
    }
    assert!(hosted.asked.try_recv().is_err());
}

/// The call has one end, though each of its reads stays short.
#[test]
fn a_member_who_sends_a_byte_at_a_time_does_not_hold_the_call_open() {
    let call = Duration::from_secs(2);
    let clocks = Clocks { call, ..CLOCKS };
    let hosted = Hosted::with_clocks(clocks, |_, _| frame_of(OPEN));
    let mut tls = hosted.session();
    greet(&mut tls);
    hello::read_ack(&mut tls).expect("acknowledged");
    let started = Instant::now();
    let _ = tls.write_all(&1000_u32.to_be_bytes());
    while tls.write_all(b" ").and_then(|()| tls.flush()).is_ok() {
        assert!(started.elapsed() < call * 5, "the hub still reads");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(started.elapsed() >= call / 2, "cut early");
}

/// Neither side gets a frame over its bound across.
#[test]
fn a_frame_over_its_bound_ends_the_connection() {
    let hosted = Hosted::start(|method, _| match method {
        "open" => frame_of(OPEN),
        "query" => frame_of(&vec![b' '; MAX_TEAM_PAGE_BYTES + 1]),
        other => panic!("{other} got a frame over its bound"),
    });
    let call = QueryCall::open(&hosted.host, sign).expect("opened");
    assert_eq!(call.ask(QUERY), Err(HubClientError::ConnectionLost));

    let mut tls = hosted.session();
    greet(&mut tls);
    hello::read_ack(&mut tls).expect("acknowledged");
    frame::read_bytes(&mut tls, MAX_TEAM_SMALL_BYTES).expect("open");
    let over = u32::try_from(MAX_TEAM_REQUEST_BYTES + 1).unwrap();
    tls.write_all(&over.to_be_bytes())
        .and_then(|()| tls.flush())
        .unwrap();
    assert_eq!(end_of(&mut tls), End::Cut);
}
