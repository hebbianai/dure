//! The team calls against a scripted host. The documents are stand-ins: the
//! client moves them as bytes.

use super::support::{Hub, Identity, Served, SlowRelay, start_relay};
use dure_hub_client::team::{
    CommandCall, JoinCall, QueryCall, TeamClocks, TeamHost, Watch, WatchFrame,
};
use dure_hub_client::{HubAddress, HubClientError};
use dure_hub_protocol::frame::{encode_bytes, read_bytes};
use dure_hub_protocol::hello::{self, HubHello, HubRequest};
use dure_hub_protocol::team::{
    HELLO_EXPORTER_LABEL, MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES,
    SessionValue,
};
use rustls::version::{TLS12, TLS13};
use std::io::Write as _;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const ORGANIZATION: &str = "org-1";
const OPEN: &[u8] = br#"{ "frame": "open", "uses": 17 }"#;
const REFUSED: &[u8] = br#"{ "frame": "refused", "document": { "refused": "frozen" } }"#;

/// Stands in for a signature over the session value: only the two ends of one
/// session can agree on it.
fn token(value: &SessionValue) -> String {
    let hex: String = value.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("dk1.mdev-1.{hex}")
}

#[allow(clippy::unnecessary_wraps)] // The shape a signer has.
fn sign(value: &SessionValue) -> Result<String, String> {
    Ok(token(value))
}

/// A host that takes a hello whose token was made for this session, and then
/// follows `script`. Each hello it took is reported.
fn hosting(
    relay: &str,
    script: impl Fn(&mut Served) + Send + Sync + 'static,
) -> (Hub, TeamHost, Receiver<HubHello>) {
    let identity = Identity::generate();
    let (seen, hellos) = channel();
    let hub = Hub::start(
        relay,
        &identity,
        identity.serving(&[&TLS13, &TLS12]),
        move |mut tls| {
            let Ok(hello) = hello::read_hello(&mut tls) else {
                return;
            };
            let value = tls
                .conn
                .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
                .expect("the host's end exports");
            assert_eq!(hello.token, token(&value), "a token for another session");
            let _ = seen.send(hello);
            script(&mut tls);
        },
    );
    let host = TeamHost {
        address: hub.address.clone(),
        organization_id: ORGANIZATION.to_string(),
        clocks: TeamClocks::default(),
    };
    (hub, host, hellos)
}

fn acknowledge(tls: &mut Served) {
    tls.write_all(&hello::encode_ack("mdev-1", "").expect("encodes"))
        .and_then(|()| tls.flush())
        .expect("acknowledged");
}

fn write(tls: &mut Served, body: &[u8]) {
    let framed = encode_bytes(body, MAX_TEAM_PAGE_BYTES).expect("encodes");
    let _ = tls.write_all(&framed).and_then(|()| tls.flush());
}

fn opens(tls: &mut Served) {
    acknowledge(tls);
    write(tls, OPEN);
}

/// Read the next frame, which has to be `expected`.
fn takes(tls: &mut Served, expected: &[u8], limit: usize) {
    let frame = read_bytes(tls, limit).expect("the client's frame");
    assert_eq!(frame, expected, "{}", String::from_utf8_lossy(&frame));
}

fn next<T>(reports: &Receiver<T>) -> T {
    reports
        .recv_timeout(Duration::from_secs(20))
        .expect("the host reported")
}

#[test]
fn a_query_is_asked_and_its_answer_arrives_unchanged() {
    const QUERY: &[u8] = br#"{ "frame": "query", "requires": [], "document": {} }"#;
    const ANSWER: &[u8] = br#"{ "frame": "answer",  "document": { "b": 1, "a": 2 } }"#;
    let (_hub, host, hellos) = hosting(&start_relay(), |tls| {
        opens(tls);
        takes(tls, QUERY, MAX_TEAM_REQUEST_BYTES);
        write(tls, ANSWER);
    });

    let call = QueryCall::open(&host, sign).expect("opened");
    assert_eq!(call.opened(), OPEN);
    assert_eq!(call.ask(QUERY), Ok(ANSWER.to_vec()));

    let organization_id = ORGANIZATION.to_string();
    let expected = HubRequest::TeamQueryV1 { organization_id };
    assert_eq!(next(&hellos).request, expected);
}

/// What a team token rests on. Both ends of one session derive the same value,
/// which `hosting` checks of every hello, and no other session has it: a hello
/// captured from one connection is worth nothing on another.
#[test]
fn no_two_sessions_share_the_value_a_token_is_signed_over() {
    let (_hub, host, hellos) = hosting(&start_relay(), opens);

    for _ in 0..2 {
        QueryCall::open(&host, sign).expect("opened");
    }

    assert_ne!(next(&hellos).token, next(&hellos).token);
}

#[test]
fn a_command_goes_with_its_attestation_and_its_client_id() {
    const COMMAND: &[u8] = br#"{ "frame": "command", "document": {} }"#;
    const ATTESTATION: &[u8] = br#"{ "frame": "attestation" }"#;
    const REPLY: &[u8] = br#"{ "frame": "reply" }"#;
    let (_hub, host, hellos) = hosting(&start_relay(), |tls| {
        opens(tls);
        takes(tls, COMMAND, MAX_TEAM_REQUEST_BYTES);
        takes(tls, ATTESTATION, MAX_TEAM_SMALL_BYTES);
        write(tls, REPLY);
    });

    let call = CommandCall::open(&host, "client-1", sign).expect("opened");
    assert_eq!(call.opened(), OPEN);
    assert_eq!(call.send(COMMAND, ATTESTATION), Ok(REPLY.to_vec()));

    let expected = HubRequest::TeamCommandV1 {
        organization_id: ORGANIZATION.to_string(),
        client_id: "client-1".to_string(),
    };
    assert_eq!(next(&hellos).request, expected);
}

#[test]
fn a_join_is_three_frames_and_the_hosts_answer() {
    const COMMIT: &[u8] = br#"{ "frame": "commit" }"#;
    const CHALLENGE: &[u8] = br#"{ "frame": "challenge", "device": "mdev-9" }"#;
    const REQUEST: &[u8] = br#"{ "frame": "request" }"#;
    const JOINED: &[u8] = br#"{ "frame": "joined", "handle": "theo" }"#;
    let (_hub, host, hellos) = hosting(&start_relay(), |tls| {
        opens(tls);
        takes(tls, COMMIT, MAX_TEAM_SMALL_BYTES);
        write(tls, CHALLENGE);
        takes(tls, REQUEST, MAX_TEAM_REQUEST_BYTES);
        write(tls, JOINED);
    });

    let call = JoinCall::open(&host, sign).expect("opened");
    let (challenge, rest) = call.commit(COMMIT).expect("challenged");
    assert_eq!(challenge, CHALLENGE);
    assert_eq!(rest.request(REQUEST), Ok(JOINED.to_vec()));

    let organization_id = ORGANIZATION.to_string();
    let expected = HubRequest::TeamJoinV1 { organization_id };
    assert_eq!(next(&hellos).request, expected);
}

/// In place of `open`, and in place of the answer.
#[test]
fn a_refusal_is_told_wherever_it_comes() {
    let refused = || HubClientError::Refused(REFUSED.to_vec());
    let relay = start_relay();
    let (_hub, host, _) = hosting(&relay, |tls| {
        acknowledge(tls);
        write(tls, REFUSED);
    });
    assert_eq!(QueryCall::open(&host, sign).err(), Some(refused()));

    let (_hub, host, _) = hosting(&start_relay(), |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_REQUEST_BYTES).expect("the query");
        write(tls, REFUSED);
    });
    let call = QueryCall::open(&host, sign).expect("opened");
    assert_eq!(call.ask(br#"{"frame":"query"}"#), Err(refused()));
}

/// A host need not read what it refuses. Writes to it then fail, and the
/// refusal that was already there still counts: rustls would hold on to the
/// failed write and never read it. The refusal is large, so that most of it is
/// still in the socket when the second ping fails.
#[test]
fn a_refusal_that_had_arrived_is_not_lost_when_writes_fail() {
    let proof = "p".repeat(50_000);
    let refusal = format!(r#"{{"frame":"refused","document":"{proof}"}}"#).into_bytes();
    let sent = refusal.clone();
    let (_hub, mut host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the watch");
        write(tls, br#"{"frame":"quiet"}"#);
        write(tls, &sent);
    });
    host.clocks.ping = Duration::from_millis(1);

    let mut watch = Watch::open(&host, br#"{"frame":"watch"}"#, sign).expect("opened");
    // Everything has arrived and the host has gone before the first ping.
    std::thread::sleep(Duration::from_millis(300));
    let quiet = watch.next_frame();
    std::thread::sleep(Duration::from_millis(300));
    let outcome = watch.next_frame();
    // Windows may drop what had arrived when the connection is reset. The watch
    // is then lost, and the next one is told at `open`.
    if cfg!(windows) && outcome == Err(HubClientError::ConnectionLost) {
        return;
    }
    assert!(matches!(quiet, Ok(WatchFrame::Quiet(_))));
    assert_eq!(outcome, Err(HubClientError::Refused(refusal)));
}

/// A refusal has its own bound, also where a small frame belongs.
#[test]
fn a_large_refusal_is_read_in_place_of_a_small_frame() {
    let refusal = format!(
        r#"{{"frame":"refused","document":"{}"}}"#,
        "e".repeat(MAX_TEAM_REQUEST_BYTES - 64)
    );
    let refused = || HubClientError::Refused(refusal.clone().into_bytes());
    let sent = refusal.clone();
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        acknowledge(tls);
        write(tls, sent.as_bytes());
    });
    assert_eq!(QueryCall::open(&host, sign).err(), Some(refused()));

    let sent = refusal.clone();
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the commit");
        write(tls, br#"{"frame":"challenge"}"#);
        read_bytes(tls, MAX_TEAM_REQUEST_BYTES).expect("the request");
        write(tls, sent.as_bytes());
    });
    let call = JoinCall::open(&host, sign).expect("opened");
    let (_, rest) = call.commit(br#"{"frame":"commit"}"#).expect("challenged");
    assert_eq!(rest.request(br#"{"frame":"request"}"#), Err(refused()));
}

/// Each frame keeps its own bound, though a refusal's larger one was read with.
#[test]
fn a_frame_over_its_own_bound_is_a_protocol_error() {
    let over = |name: &str, bound: usize| {
        format!(r#"{{"frame":"{name}","filler":"{}"}}"#, "f".repeat(bound)).into_bytes()
    };
    let broken = |outcome: Option<HubClientError>| {
        assert!(
            matches!(outcome, Some(HubClientError::Protocol(_))),
            "{outcome:?}"
        );
    };

    let open = over("open", MAX_TEAM_SMALL_BYTES);
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        acknowledge(tls);
        write(tls, &open);
    });
    broken(QueryCall::open(&host, sign).err());

    let joined = over("joined", MAX_TEAM_SMALL_BYTES);
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the commit");
        write(tls, br#"{"frame":"challenge"}"#);
        read_bytes(tls, MAX_TEAM_REQUEST_BYTES).expect("the request");
        write(tls, &joined);
    });
    let call = JoinCall::open(&host, sign).expect("opened");
    let (_, rest) = call.commit(br#"{"frame":"commit"}"#).expect("challenged");
    broken(rest.request(br#"{"frame":"request"}"#).err());

    for frame in [
        over("quiet", MAX_TEAM_SMALL_BYTES),
        over("refused", MAX_TEAM_REQUEST_BYTES),
    ] {
        let (_hub, host, _) = hosting(&start_relay(), move |tls| {
            opens(tls);
            read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the watch");
            write(tls, &frame);
        });
        let mut watch = Watch::open(&host, br#"{"frame":"watch"}"#, sign).expect("opened");
        broken(watch.next_frame().err());
    }
}

#[test]
fn a_frame_in_the_wrong_place_is_a_protocol_error() {
    let long_name = format!(r#"{{"frame":"{}"}}"#, "n".repeat(1_000_000));
    for wrong in [r#"{"frame":"reply"}"#, "{}", "not json", &long_name] {
        let wrong = wrong.to_string();
        let (_hub, host, _) = hosting(&start_relay(), move |tls| {
            opens(tls);
            read_bytes(tls, MAX_TEAM_REQUEST_BYTES).expect("the query");
            write(tls, wrong.as_bytes());
        });
        let call = QueryCall::open(&host, sign).expect("opened");
        let Err(HubClientError::Protocol(text)) = call.ask(br#"{"frame":"query"}"#) else {
            panic!("the wrong frame was taken");
        };
        assert!(text.len() < 200, "a log line of {} bytes", text.len());
    }
}

/// Nothing is sent that the host would not read.
#[test]
fn a_frame_over_its_bound_stays_here() {
    let (reads, read) = channel();
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        let _ = reads.send(read_bytes(tls, MAX_TEAM_PAGE_BYTES).is_err());
    });
    let call = CommandCall::open(&host, "client-1", sign).expect("opened");
    let outcome = call.send(b"{}", &vec![b' '; MAX_TEAM_SMALL_BYTES + 1]);
    assert!(
        matches!(outcome, Err(HubClientError::Protocol(_))),
        "{outcome:?}"
    );
    assert!(next(&read), "part of the command was sent");
}

#[test]
fn a_signer_that_gives_no_token_sends_nothing() {
    let (_hub, host, hellos) = hosting(&start_relay(), |_| {});
    let outcome = QueryCall::open(&host, |_| Err("the keystore is locked".to_string()));
    let error = HubClientError::NotSigned("the keystore is locked".to_string());
    assert_eq!(outcome.err(), Some(error));
    assert!(hellos.recv_timeout(Duration::from_millis(300)).is_err());
}

/// The host's silence is a close in order before any frame, and only the host
/// can do it. A relay that cuts the connection, however often, makes none.
#[test]
fn the_hosts_silence_is_told_apart_from_a_lost_connection() {
    let (_hub, host, _) = hosting(&start_relay(), |tls| {
        tls.conn.send_close_notify();
        let _ = tls.flush();
    });
    let error = QueryCall::open(&host, sign).err().expect("closed");
    assert_eq!(error, HubClientError::Silent);
    assert_eq!(error.code(), "hub_silent");

    let (_hub, host, _) = hosting(&start_relay(), |_| {});
    for _ in 0..5 {
        let error = QueryCall::open(&host, sign).err();
        assert_eq!(error, Some(HubClientError::ConnectionLost));
    }

    // Once the host has spoken, a close in order is an end like any other.
    let (_hub, host, _) = hosting(&start_relay(), |tls| {
        acknowledge(tls);
        tls.conn.send_close_notify();
        let _ = tls.flush();
    });
    let error = QueryCall::open(&host, sign).err();
    assert_eq!(error, Some(HubClientError::ConnectionLost));
}

/// Each read stays short, and the call still ends when its time is up.
#[test]
fn a_call_ends_on_time_though_bytes_keep_arriving() {
    let call_limit = Duration::from_secs(3);
    let relay = start_relay();
    let (_hub, mut host, _) = hosting(&relay, |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_REQUEST_BYTES).expect("the query");
        write(tls, br#"{"frame":"answer"}"#);
    });
    let slow = SlowRelay::in_front_of(&relay);
    host.address = HubAddress {
        relay_endpoint: slow.endpoint.clone(),
        ..host.address
    };
    host.clocks.call = call_limit;

    let call = QueryCall::open(&host, sign).expect("opened");
    slow.slow_down(Duration::from_millis(250));
    let started = Instant::now();
    let outcome = call.ask(br#"{"frame":"query"}"#);

    let took = started.elapsed();
    assert!(
        matches!(outcome, Err(HubClientError::Unreachable(_))),
        "{outcome:?}"
    );
    assert!(took < call_limit * 3, "ended late, after {took:?}");
}

#[test]
fn a_watch_is_told_what_changed_until_the_host_ends_it() {
    const WATCH: &[u8] = br#"{ "frame": "watch", "requires": ["watch.v1"] }"#;
    const QUIET: &[u8] = br#"{ "frame": "quiet", "cursor": "c-1" }"#;
    const WATCHED: &[u8] = br#"{ "frame": "watched", "document": {} }"#;
    let (_hub, host, hellos) = hosting(&start_relay(), |tls| {
        opens(tls);
        takes(tls, WATCH, MAX_TEAM_SMALL_BYTES);
        write(tls, QUIET);
        write(tls, br#"{ "frame": "from_a_later_host" }"#);
        write(tls, WATCHED);
        write(tls, REFUSED);
    });

    let mut watch = Watch::open(&host, WATCH, sign).expect("opened");
    assert_eq!(watch.opened(), OPEN);
    assert_eq!(watch.next_frame(), Ok(WatchFrame::Quiet(QUIET.to_vec())));
    assert_eq!(
        watch.next_frame(),
        Ok(WatchFrame::Watched(WATCHED.to_vec()))
    );
    let refused = HubClientError::Refused(REFUSED.to_vec());
    assert_eq!(watch.next_frame(), Err(refused));
    assert_eq!(watch.next_frame(), Err(HubClientError::ConnectionLost));

    let organization_id = ORGANIZATION.to_string();
    let expected = HubRequest::TeamWatchV1 { organization_id };
    assert_eq!(next(&hellos).request, expected);
}

/// The client speaks while it only listens, or the relay would cut the watch.
/// A watch also outlives the limit of a call.
#[test]
fn a_watch_pings_and_has_no_end_of_its_own() {
    let (pings, pinged) = channel();
    let (_hub, mut host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the watch");
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(500));
            write(tls, br#"{"frame":"quiet"}"#);
            let _ = pings.send(read_bytes(tls, MAX_TEAM_SMALL_BYTES));
        }
        // Held until the client leaves.
        let _ = read_bytes(tls, MAX_TEAM_SMALL_BYTES);
    });
    host.clocks = TeamClocks {
        call: Duration::from_millis(1500),
        ping: Duration::from_millis(200),
    };

    let mut watch = Watch::open(&host, br#"{"frame":"watch"}"#, sign).expect("opened");
    for _ in 0..4 {
        assert!(matches!(watch.next_frame(), Ok(WatchFrame::Quiet(_))));
        std::thread::sleep(Duration::from_millis(10));
    }
    // The last ping goes out with the next wait, which nothing answers.
    assert!(matches!(
        watch.next_frame(),
        Err(HubClientError::Unreachable(_))
    ));
    for _ in 0..4 {
        assert_eq!(next(&pinged), Ok(br#"{"frame":"ping"}"#.to_vec()));
    }
}

#[test]
fn a_waiting_watch_can_be_ended_from_another_thread() {
    let (_hub, host, _) = hosting(&start_relay(), |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the watch");
        let _ = read_bytes(tls, MAX_TEAM_SMALL_BYTES);
    });
    let mut watch = Watch::open(&host, br#"{"frame":"watch"}"#, sign).expect("opened");
    let closer = watch.closer().expect("a second handle");
    let started = Instant::now();
    let waiting = std::thread::spawn(move || watch.next_frame());
    std::thread::sleep(Duration::from_millis(200));
    closer.close();
    let outcome = waiting.join().expect("no panic");
    assert_eq!(outcome, Err(HubClientError::ConnectionLost));
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// The closer is a second handle to the socket. A watch that is dropped while
/// someone holds one still ends for the host.
#[test]
fn a_dropped_watch_ends_though_its_closer_is_kept() {
    let (ended, end) = channel();
    let (_hub, host, _) = hosting(&start_relay(), move |tls| {
        opens(tls);
        read_bytes(tls, MAX_TEAM_SMALL_BYTES).expect("the watch");
        let _ = read_bytes(tls, MAX_TEAM_SMALL_BYTES);
        let _ = ended.send(());
    });
    let watch = Watch::open(&host, br#"{"frame":"watch"}"#, sign).expect("opened");
    let _closer = watch.closer().expect("a second handle");
    drop(watch);
    next(&end);
}
