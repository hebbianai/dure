//! This client against a hub behind a real relay.

mod support;

use dure_hub_client::{
    HubAddress, HubClientError, HubStream, OpeningStream, attach_tls, connect, dial_relay,
    handshake, read_answer,
};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::relay::RelayUnavailable;
use rustls::ProtocolVersion;
use rustls::version::{TLS12, TLS13};
use std::io::Write as _;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use support::{Hub, Identity, Served, SlowRelay, start_relay};

/// What a hub allows today: both versions, so the client's own choice decides.
const HUB_VERSIONS: &[&rustls::SupportedProtocolVersion] = &[&TLS13, &TLS12];

const CREDENTIAL: &str = "credential-1";

/// A label and a context of this test's own. The label of a real credential
/// belongs to the contract that defines the credential.
const LABEL: &[u8] = b"EXPORTER-dure-hub-client-test";
const CONTEXT: Option<&[u8]> = Some(b"context");

/// What a hub that acknowledges saw of one connection.
struct Seen {
    token: String,
    request: HubRequest,
    version: Option<ProtocolVersion>,
    keying_material: [u8; 32],
}

/// A hub that acknowledges every hello and reports what it saw.
fn acknowledging(relay: &str, identity: &Identity) -> (Hub, Receiver<Seen>) {
    let (seen, received) = channel();
    let hub = Hub::start(
        relay,
        identity,
        identity.serving(HUB_VERSIONS),
        move |mut tls: Served| {
            let hello = hello::read_hello(&mut tls).expect("a hello");
            let keying_material = tls
                .conn
                .export_keying_material([0; 32], LABEL, CONTEXT)
                .expect("the hub's end exports");
            tls.write_all(&hello::encode_ack("device-1", "My laptop").expect("encodes"))
                .expect("acknowledged");
            tls.flush().expect("flushed");
            let _ = seen.send(Seen {
                token: hello.token,
                request: hello.request,
                version: tls.conn.protocol_version(),
                keying_material,
            });
        },
    );
    (hub, received)
}

fn greet(address: &HubAddress) -> (HubStream, String) {
    let stream = connect(address).expect("the pinned hub");
    let (ack, stream) =
        handshake(stream, CREDENTIAL, HubRequest::LaunchOffer).expect("acknowledged");
    (stream, ack.device_id)
}

fn exported(stream: &HubStream) -> [u8; 32] {
    stream
        .conn
        .export_keying_material([0; 32], LABEL, CONTEXT)
        .expect("the client's end exports")
}

fn next(seen: &Receiver<Seen>) -> Seen {
    seen.recv_timeout(Duration::from_secs(20))
        .expect("the hub served it")
}

#[test]
fn the_pinned_hub_reads_the_hello_and_acknowledges_it() {
    let identity = Identity::generate();
    let (hub, seen) = acknowledging(&start_relay(), &identity);

    let (_stream, device_id) = greet(&hub.address);

    assert_eq!(device_id, "device-1");
    let seen = next(&seen);
    assert_eq!(seen.token, CREDENTIAL);
    assert_eq!(seen.request, HubRequest::LaunchOffer);
}

/// What a credential bound to the TLS session rests on: both ends of one
/// session derive the same value from it, and no other session has that value.
/// A hello captured from one connection is then worth nothing on another.
#[test]
fn both_ends_export_the_same_keying_material_and_no_other_session_shares_it() {
    let identity = Identity::generate();
    let (hub, seen) = acknowledging(&start_relay(), &identity);

    let (first, _) = greet(&hub.address);
    let first_seen = next(&seen);
    let (second, _) = greet(&hub.address);
    let second_seen = next(&seen);

    assert_eq!(
        first.conn.protocol_version(),
        Some(ProtocolVersion::TLSv1_3)
    );
    assert_eq!(first_seen.version, Some(ProtocolVersion::TLSv1_3));
    assert_eq!(exported(&first), first_seen.keying_material);
    assert_eq!(exported(&second), second_seen.keying_material);
    assert_ne!(exported(&first), exported(&second));
}

/// Whoever answers in the hub's place gets no hello to read.
fn assert_not_this_hub(outcome: Result<OpeningStream, HubClientError>) {
    let error = outcome.expect_err("refused before any hello");
    assert!(matches!(error, HubClientError::NotThisHub(_)), "{error:?}");
    assert_eq!(error.code(), "hub_not_this_machine");
}

#[test]
fn another_certificate_is_not_this_hub() {
    let identity = Identity::generate();
    let (hub, _seen) = acknowledging(&start_relay(), &identity);

    assert_not_this_hub(connect(&HubAddress {
        pin: Identity::generate().pin(),
        ..hub.address.clone()
    }));
}

/// A certificate is public, so presenting the pinned one proves nothing. The
/// key does.
#[test]
fn the_pinned_certificate_without_its_key_is_not_this_hub() {
    let pinned = Identity::generate();
    let impostor = Identity::generate();
    let tls = impostor.presenting(&pinned.certificate, HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &impostor, tls, |mut tls| {
        let _ = hello::read_hello(&mut tls);
    });

    assert_not_this_hub(connect(&HubAddress {
        pin: pinned.pin(),
        ..hub.address.clone()
    }));
}

#[test]
fn a_server_that_speaks_nothing_newer_than_tls_1_2_is_not_this_hub() {
    let identity = Identity::generate();
    let tls = identity.serving(&[&TLS12]);
    let hub = Hub::start(&start_relay(), &identity, tls, |mut tls| {
        let _ = hello::read_hello(&mut tls);
    });

    assert_not_this_hub(connect(&hub.address));
}

/// The hub closes like this on a caller it does not know
/// (`phone-hub/src/server.rs`, `serve_one`), and so does one that restarts at
/// that moment. Nothing tells the two apart, so it is no refusal.
#[test]
fn a_hub_that_closes_after_the_hello_is_a_lost_connection() {
    let identity = Identity::generate();
    let tls = identity.serving(HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &identity, tls, |mut tls| {
        hello::read_hello(&mut tls).expect("a hello");
    });

    let stream = connect(&hub.address).expect("the pinned hub");
    let error = handshake(stream, CREDENTIAL, HubRequest::LaunchOffer).expect_err("closed");

    assert_eq!(error, HubClientError::ConnectionLost);
    assert_eq!(error.code(), "hub_connection_lost");
}

#[test]
fn a_hub_that_sends_a_refusal_refused_and_its_words_arrive_unchanged() {
    const REFUSAL: &[u8] = br#"{ "frame": "refused", "document": { "refused": "revoked" } }"#;
    let identity = Identity::generate();
    let tls = identity.serving(HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &identity, tls, |mut tls| {
        hello::read_hello(&mut tls).expect("a hello");
        let length = u32::try_from(REFUSAL.len()).expect("short");
        tls.write_all(&hello::encode_ack("device-1", "").expect("encodes"))
            .and_then(|()| tls.write_all(&length.to_be_bytes()))
            .and_then(|()| tls.write_all(REFUSAL))
            .and_then(|()| tls.flush())
            .expect("refused");
    });

    let (mut stream, _) = greet(&hub.address);
    let error = read_answer(&mut stream, 1024).expect_err("refused");

    assert_eq!(error, HubClientError::Refused(REFUSAL.to_vec()));
    assert_eq!(error.code(), "hub_refused");
    // The hub has closed by now. That adds nothing to what it said.
    assert_eq!(
        read_answer(&mut stream, 1024),
        Err(HubClientError::ConnectionLost)
    );
}

#[test]
fn a_hub_that_drops_the_connection_before_tls_is_unreachable() {
    let identity = Identity::generate();
    let tls = identity.serving(HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &identity, tls, drop);

    let error = connect(&hub.address).expect_err("dropped");

    assert!(matches!(error, HubClientError::Unreachable(_)), "{error:?}");
}

/// "Your computer is offline" is the one a person can act on, so it stays
/// apart from a hub the relay never heard of.
#[test]
fn the_relay_says_whether_the_hub_is_unknown_or_offline() {
    let relay = start_relay();
    let identity = Identity::generate();
    let unregistered = HubAddress {
        relay_endpoint: relay.clone(),
        server_id: support::SERVER_ID.to_string(),
        pin: identity.pin(),
    };
    assert_eq!(
        connect(&unregistered).err(),
        Some(HubClientError::Relay(RelayUnavailable::Unknown))
    );

    let (hub, _seen) = acknowledging(&relay, &identity);
    let address = hub.address.clone();
    greet(&address);
    drop(hub);

    // The relay notices on a thread of its own.
    let deadline = Instant::now() + Duration::from_secs(20);
    let offline = HubClientError::Relay(RelayUnavailable::Offline);
    while connect(&address).err().as_ref() != Some(&offline) {
        assert!(Instant::now() < deadline, "the relay still offers the hub");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(offline.code(), "hub_computer_offline");
}

/// Long enough to open a connection on a busy machine, and shorter than any
/// step takes at [`DRIP`].
const BUDGET: Duration = Duration::from_secs(3);

/// Well inside the wait of one read, so only the deadline ends a step.
const DRIP: Duration = Duration::from_millis(250);

/// `outcome` is what a step of opening came to when the relay slowed down, and
/// `started` when the connection was dialled.
fn assert_given_up_at_the_deadline<T>(started: Instant, outcome: Result<T, HubClientError>) {
    let took = started.elapsed();
    let error = outcome.err().map(|error| error.code());
    assert_eq!(error, Some("hub_unreachable"));
    // A system's timer may end a wait a moment early.
    let early = BUDGET - Duration::from_millis(100);
    assert!(took >= early, "given up early, after {took:?}");
    assert!(took < BUDGET * 3, "given up late, after {took:?}");
}

/// A relay that sends a byte now and then keeps every single read short. Each
/// step of opening is slowed in turn, and the one deadline ends all of them.
#[test]
fn a_dripping_relay_cannot_hold_the_introduction_past_the_deadline() {
    let identity = Identity::generate();
    let (_hub, relay, address) = behind_a_slow_relay(&identity);
    relay.slow_down(DRIP);
    let started = Instant::now();
    let outcome = dial_relay(&address.relay_endpoint, &address.server_id, BUDGET);
    assert_given_up_at_the_deadline(started, outcome);
}

#[test]
fn a_dripping_relay_cannot_hold_tls_past_the_deadline() {
    let identity = Identity::generate();
    let (_hub, relay, address) = behind_a_slow_relay(&identity);
    let started = Instant::now();
    let socket = dial_relay(&address.relay_endpoint, &address.server_id, BUDGET).expect("joined");
    relay.slow_down(DRIP);
    assert_given_up_at_the_deadline(started, attach_tls(socket, &address.pin));
}

#[test]
fn a_dripping_relay_cannot_hold_the_acknowledgement_past_the_deadline() {
    let identity = Identity::generate();
    let (_hub, relay, address) = behind_a_slow_relay(&identity);
    let started = Instant::now();
    let socket = dial_relay(&address.relay_endpoint, &address.server_id, BUDGET).expect("joined");
    let stream = attach_tls(socket, &address.pin).expect("the pinned hub");
    relay.slow_down(DRIP);
    let outcome = handshake(stream, CREDENTIAL, HubRequest::LaunchOffer);
    assert_given_up_at_the_deadline(started, outcome);
}

/// The wait of a read shrinks to what is left: a relay that goes silent is
/// given up at the deadline, not at the end of that read's own 20 seconds.
#[test]
fn a_silent_relay_is_given_up_at_the_deadline() {
    let identity = Identity::generate();
    let (_hub, relay, address) = behind_a_slow_relay(&identity);
    relay.slow_down(Duration::from_secs(3600));
    let started = Instant::now();
    let outcome = dial_relay(&address.relay_endpoint, &address.server_id, BUDGET);
    assert_given_up_at_the_deadline(started, outcome);
}

/// The deadline is for opening. An open connection outlives it, with the
/// protocol's wait for each read.
#[test]
fn an_open_connection_outlives_the_deadline() {
    const ANSWER: &[u8] = br#"{"frame":"answer"}"#;
    let identity = Identity::generate();
    let tls = identity.serving(HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &identity, tls, |mut tls| {
        hello::read_hello(&mut tls).expect("a hello");
        tls.write_all(&hello::encode_ack("device-1", "").expect("encodes"))
            .expect("acknowledged");
        tls.flush().expect("flushed");
        std::thread::sleep(BUDGET + Duration::from_millis(500));
        let length = u32::try_from(ANSWER.len()).expect("short");
        tls.write_all(&length.to_be_bytes())
            .and_then(|()| tls.write_all(ANSWER))
            .and_then(|()| tls.flush())
            .expect("answered");
    });
    let address = &hub.address;
    let socket = dial_relay(&address.relay_endpoint, &address.server_id, BUDGET).expect("joined");
    let stream = attach_tls(socket, &address.pin).expect("the pinned hub");
    let (_, mut stream) =
        handshake(stream, CREDENTIAL, HubRequest::LaunchOffer).expect("acknowledged");

    assert_eq!(read_answer(&mut stream, 1024), Ok(ANSWER.to_vec()));
    let wait = Some(hello::CLIENT_READ_TIMEOUT);
    assert_eq!(stream.sock.read_timeout().expect("set"), wait);
    assert_eq!(stream.sock.write_timeout().expect("set"), wait);
}

/// A hub that acknowledges, and an address that reaches it through a relay the
/// test can slow down.
fn behind_a_slow_relay(identity: &Identity) -> (Hub, SlowRelay, HubAddress) {
    let relay = start_relay();
    let (hub, _seen) = acknowledging(&relay, identity);
    let slow = SlowRelay::in_front_of(&relay);
    let address = HubAddress {
        relay_endpoint: slow.endpoint.clone(),
        ..hub.address.clone()
    };
    (hub, slow, address)
}
