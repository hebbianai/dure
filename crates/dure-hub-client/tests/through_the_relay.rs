//! This client against a hub behind a real relay.

mod support;

use dure_hub_client::{HubAddress, HubClientError, HubStream, connect, handshake};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::relay::RelayUnavailable;
use rustls::ProtocolVersion;
use rustls::version::{TLS12, TLS13};
use std::io::Write as _;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use support::{Hub, Identity, Served, start_relay};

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
    let mut stream = connect(address).expect("the pinned hub");
    let ack = handshake(&mut stream, CREDENTIAL, HubRequest::LaunchOffer).expect("acknowledged");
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
fn assert_not_this_hub(outcome: Result<HubStream, HubClientError>) {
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

/// As the hub refuses a caller it does not know: it reads the hello and drops
/// the connection (`phone-hub/src/server.rs`, `serve_one`).
#[test]
fn a_hub_that_reads_the_hello_and_drops_the_connection_refused() {
    let identity = Identity::generate();
    let tls = identity.serving(HUB_VERSIONS);
    let hub = Hub::start(&start_relay(), &identity, tls, |mut tls| {
        hello::read_hello(&mut tls).expect("a hello");
    });

    let mut stream = connect(&hub.address).expect("the pinned hub");
    let outcome = handshake(&mut stream, CREDENTIAL, HubRequest::LaunchOffer);

    assert_eq!(outcome, Err(HubClientError::Refused));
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
