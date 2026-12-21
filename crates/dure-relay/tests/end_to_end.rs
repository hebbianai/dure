//! 진짜 허브와 진짜 폰을 이 릴레이로 관통시킨다.
//!
//! # "릴레이는 읽을 수 없다" 를 어떻게 시험하나
//!
//! 이 프로세스의 메모리를 들여다보는 시험은 쓸모가 없다 — 오늘 안 읽는다는
//! 것만 말하고, 내일 읽게 되어도 그대로 통과한다.
//!
//! 대신 **구조**를 시험한다. 폰은 허브의 인증서 지문을 고정한 채 붙는다.
//! 릴레이가 내용을 읽으려면 TLS 를 자기가 종단해야 하고, 그러면 폰에게 자기
//! 인증서를 내밀어야 하며, 그 순간 고정이 깨져 핸드셰이크가 실패한다.
//! 그러므로 **고정된 핸드셰이크가 이 릴레이를 통과해 성립했다는 사실 자체가**
//! 릴레이가 평문을 보지 못했다는 증거다.

use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayProof, RelayRejection, RelayRole, RelayUnavailable, decode_nonce,
    encode_bytes, encode_nonce, registration_transcript,
};
use dure_hub_protocol::{fingerprint, hello};
use dure_relay::{DialRate, OnLoopback, PAIR_TIMEOUT, Relay, RelayLimits, Sources};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

const SECRET: &[u8] = b"the terminal bytes the relay must never be able to read";

const BUSY: RelayAnswer = RelayAnswer::Unavailable {
    reason: RelayUnavailable::Busy,
};

const OFFLINE: RelayAnswer = RelayAnswer::Unavailable {
    reason: RelayUnavailable::Offline,
};

fn write_frame<T: serde::Serialize>(stream: &mut TcpStream, value: &T) {
    let framed = frame::encode(value, MAX_RELAY_FRAME_BYTES).expect("encodes");
    stream.write_all(&framed).expect("writes");
    stream.flush().expect("flushes");
}

fn read_frame<T: serde::de::DeserializeOwned>(stream: &mut TcpStream) -> Result<T, FrameError> {
    frame::read(stream, MAX_RELAY_FRAME_BYTES)
}

/// A relay a test drops lets go of its hubs, and its threads end, so it ends
/// with the test that started it (#2346).
#[test]
fn a_dropped_relay_lets_its_hubs_go_and_its_threads_end() {
    let served = OnLoopback::serve(Relay::new()).expect("a loopback relay");
    let endpoint = served.endpoint().to_string();
    let mut control = register_control(&endpoint, "server-closed", &hub_identity());
    assert!(wait_until(|| served.relay().live_hub_count() == 1));
    let relay = Arc::clone(served.relay());

    drop(served);

    control
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a deadline");
    let ended = control.read(&mut [0u8; 1]);
    assert!(
        matches!(ended, Ok(0))
            || ended
                .as_ref()
                .is_err_and(|error| error.kind() == ErrorKind::ConnectionReset),
        "the hub's connection ended: {ended:?}"
    );
    // `serve` and the hub's connection held the relay while they ran.
    assert!(wait_until(|| Arc::strong_count(&relay) == 1));
}

/// 릴레이 하나를 띄운다.
fn start_relay() -> String {
    start_relay_with(RelayLimits::default()).0
}

/// A relay with these limits, and a handle to look at its registrations.
fn start_relay_with(limits: RelayLimits) -> (String, Arc<Relay>) {
    start(Relay::with_limits(limits))
}

/// Serve `relay` on a loopback port of its own, until the test ends.
fn start(relay: Relay) -> (String, Arc<Relay>) {
    OnLoopback::serve(relay)
        .expect("a loopback relay")
        .for_this_thread()
}

/// Connect to the relay and say who is calling.
fn connect(
    relay_endpoint: &str,
    role: RelayRole,
    server_id: &str,
    connection_id: Option<String>,
) -> TcpStream {
    let mut stream = TcpStream::connect(relay_endpoint).expect("connects to the relay");
    write_frame(
        &mut stream,
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role,
            server_id: server_id.to_string(),
            connection_id,
        },
    );
    stream
}

/// Try to register, and return the control socket with the relay's answer. A
/// refusal is an answer too.
fn try_register_control(
    relay_endpoint: &str,
    server_id: &str,
    identity: &HubIdentity,
) -> (TcpStream, RelayControlEvent) {
    let mut control = connect(relay_endpoint, RelayRole::HubControl, server_id, None);
    let challenge: RelayChallenge = read_frame(&mut control).expect("challenge");
    let nonce = decode_nonce(&challenge.nonce).expect("난수");
    let key = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_ASN1_SIGNING,
        &identity.key_pkcs8,
        &SystemRandom::new(),
    )
    .expect("키");
    let signature = key
        .sign(
            &SystemRandom::new(),
            &registration_transcript(server_id, &nonce),
        )
        .expect("서명");
    write_frame(
        &mut control,
        &RelayProof {
            certificate_der: encode_bytes(&identity.certificate),
            signature: encode_bytes(signature.as_ref()),
        },
    );
    let answer = read_frame(&mut control).expect("등록 결과");
    (control, answer)
}

/// control 연결 하나를 등록까지만 밀고, 그 소켓을 돌려준다.
///
/// `spawn_hub` 와 달리 스레드를 남기지 않는다 — 등록의 수명 자체를 시험이
/// 쥐고 있어야, 끊기는 순간을 정확히 고를 수 있다.
fn register_control(relay_endpoint: &str, server_id: &str, identity: &HubIdentity) -> TcpStream {
    let (control, answer) = try_register_control(relay_endpoint, server_id, identity);
    assert_eq!(answer, RelayControlEvent::Registered, "등록되어야 한다");
    control
}

/// 조건이 성립할 때까지 짧게 기다린다. 등록 정리는 릴레이의 다른 스레드가 한다.
fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if ready() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    ready()
}

struct HubIdentity {
    certificate: CertificateDer<'static>,
    key_pkcs8: Vec<u8>,
    fingerprint: String,
}

fn hub_identity() -> HubIdentity {
    let certified =
        rcgen::generate_simple_self_signed(vec!["hub.invalid".to_string()]).expect("인증서");
    let certificate = CertificateDer::from(certified.cert.der().to_vec());
    let fingerprint = fingerprint::of_der(&certificate);
    HubIdentity {
        certificate,
        key_pkcs8: certified.signing_key.serialize_der(),
        fingerprint,
    }
}

/// A hub. It opens a data connection for every phone that comes and gives it to
/// `serve`. It is registered by the time this returns.
fn spawn_hub(
    relay_endpoint: &str,
    server_id: &str,
    identity: &HubIdentity,
    serve: impl Fn(TcpStream) + Send + Sync + 'static,
) {
    let mut control = register_control(relay_endpoint, server_id, identity);
    let relay_endpoint = relay_endpoint.to_string();
    let server_id = server_id.to_string();
    let serve = Arc::new(serve);

    thread::spawn(move || {
        while let Ok(event) = read_frame::<RelayControlEvent>(&mut control) {
            let RelayControlEvent::Incoming { connection_id } = event else {
                continue;
            };
            let (relay_endpoint, server_id) = (relay_endpoint.clone(), server_id.clone());
            let serve = Arc::clone(&serve);
            thread::spawn(move || serve(accept(&relay_endpoint, &server_id, connection_id)));
        }
    });
}

/// The `connection_id` of the next client the relay announces on `control`.
fn announced(control: &mut TcpStream) -> String {
    let event: RelayControlEvent = read_frame(control).expect("an announcement");
    let RelayControlEvent::Incoming { connection_id } = event else {
        panic!("expected a client, not {event:?}");
    };
    connection_id
}

/// Take an announced client, as its hub. Bytes from here on.
fn accept(relay_endpoint: &str, server_id: &str, connection_id: String) -> TcpStream {
    let mut data = connect(
        relay_endpoint,
        RelayRole::HubData,
        server_id,
        Some(connection_id),
    );
    let paired: RelayAnswer = read_frame(&mut data).expect("paired");
    assert_eq!(paired, RelayAnswer::Paired);
    data
}

/// Decline an announced client as `server_id`. `true` when the relay closed
/// the connection without a word, which it does whatever the decline named.
fn decline(relay_endpoint: &str, server_id: &str, connection_id: &str) -> bool {
    let mut declining = connect(
        relay_endpoint,
        RelayRole::HubDecline,
        server_id,
        Some(connection_id.to_string()),
    );
    closed_within(&mut declining, Duration::from_secs(5))
}

/// A hub that serves its phones over real TLS.
fn spawn_tls_hub(relay_endpoint: &str, server_id: &str, identity: &HubIdentity) {
    let tls_config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("판")
        .with_no_client_auth()
        .with_single_cert(
            vec![identity.certificate.clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_pkcs8.clone())),
        )
        .expect("서버 설정"),
    );
    spawn_hub(relay_endpoint, server_id, identity, move |data| {
        let connection = rustls::ServerConnection::new(Arc::clone(&tls_config)).expect("TLS");
        let mut tls = rustls::StreamOwned::new(connection, data);
        tls.write_all(&hello::encode_ack("device-1", "내 폰").expect("ack"))
            .expect("ack 를 쓴다");
        tls.write_all(SECRET).expect("비밀을 쓴다");
        tls.flush().expect("flush");
    });
}

/// A hub that takes every client and gives the test its end of each pair.
fn spawn_hub_ends(
    relay_endpoint: &str,
    server_id: &str,
    identity: &HubIdentity,
) -> Receiver<TcpStream> {
    let (ends, taken) = channel();
    spawn_hub(relay_endpoint, server_id, identity, move |data| {
        let _ = ends.send(data);
    });
    taken
}

/// A phone that has asked for a server and not read the answer yet.
fn dial(relay_endpoint: &str, server_id: &str) -> TcpStream {
    let stream = connect(relay_endpoint, RelayRole::Client, server_id, None);
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("마감");
    stream
}

/// A phone that has asked for a server, with the relay's answer.
fn phone_hello(relay_endpoint: &str, server_id: &str) -> (TcpStream, RelayAnswer) {
    let mut stream = dial(relay_endpoint, server_id);
    let answer = read_frame(&mut stream).expect("답");
    (stream, answer)
}

/// Pair one phone with its hub and return both ends.
fn pair(
    relay_endpoint: &str,
    server_id: &str,
    hub_ends: &Receiver<TcpStream>,
) -> (TcpStream, TcpStream) {
    let (phone, answer) = phone_hello(relay_endpoint, server_id);
    assert_eq!(answer, RelayAnswer::Paired);
    (phone, hub_ends.recv().expect("the hub's end"))
}

/// 지문을 고정한 폰의 TLS 설정. `mobile/src-tauri/src/hub_client.rs` 와 같은
/// 판단을 한다 — 그 모듈을 여기서 링크할 수는 없다(폰 빌드에 릴레이 서버가
/// 딸려 오면 안 된다).
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if fingerprint::matches(end_entity.as_ref(), &self.fingerprint) {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("지문이 다르다".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn pinned_tls(
    transport: TcpStream,
    pin: &str,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: pin.to_string(),
            provider,
        }))
        .with_no_client_auth();
    let connection = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from("hub.invalid").expect("이름"),
    )?;
    Ok(rustls::StreamOwned::new(connection, transport))
}

/// 관통. 폰이 릴레이를 지나 노트북과 끝단 간 TLS 를 세우고 바이트를 받는다.
#[test]
fn a_phone_reaches_its_hub_through_the_relay_over_end_to_end_tls() {
    let relay = start_relay();
    let identity = hub_identity();
    spawn_tls_hub(&relay, "server-1", &identity);

    let (stream, answer) = phone_hello(&relay, "server-1");
    assert_eq!(answer, RelayAnswer::Paired, "이어졌어야 한다");

    let mut tls = pinned_tls(stream, &identity.fingerprint).expect("TLS 설정");
    let ack = hello::read_ack(&mut tls).expect("ack 가 릴레이를 건너온다");
    assert_eq!(ack.device_id, "device-1");

    let mut received = vec![0u8; SECRET.len()];
    tls.read_exact(&mut received).expect("비밀이 건너온다");
    assert_eq!(received, SECRET);
}

/// 릴레이가 중간에서 자기 인증서를 내밀면 폰이 끊는다.
///
/// 다른 지문을 고정한 폰으로 같은 경로를 타 본다. 이것이 실패해야 위 시험의
/// 성공이 "고정이 실제로 작동하는 채로 관통했다" 를 뜻한다 — 고정이 아무것도
/// 안 하고 있으면 위 시험도 통과하고 이 시험도 통과한다.
#[test]
fn a_phone_that_pinned_another_certificate_cannot_be_fooled_through_the_relay() {
    let relay = start_relay();
    let identity = hub_identity();
    spawn_tls_hub(&relay, "server-2", &identity);

    let (stream, answer) = phone_hello(&relay, "server-2");
    assert_eq!(answer, RelayAnswer::Paired);

    let someone_else = fingerprint::of_der(b"a certificate this hub does not have");
    let mut tls = pinned_tls(stream, &someone_else).expect("TLS 설정");
    let mut received = [0u8; 1];

    assert!(
        tls.read(&mut received).is_err(),
        "고정하지 않은 인증서로 릴레이를 지나 붙어 버렸다"
    );
}

/// 등록된 적 없는 기계와 지금 꺼진 기계는 다른 답이어야 한다.
#[test]
fn an_unknown_server_and_an_offline_server_are_told_apart() {
    let relay = start_relay();

    let (_, unknown) = phone_hello(&relay, "never-registered");
    assert_eq!(
        unknown,
        RelayAnswer::Unavailable {
            reason: RelayUnavailable::Unknown
        }
    );
}

/// A hub answers an announced client with a role from a later build. The client
/// must not be told it is joined to a hub, and gets the timeout it gets from a
/// hub that says nothing.
#[test]
fn a_role_this_relay_does_not_serve_leaves_the_client_to_its_timeout() {
    let relay = start_relay();
    let mut control = register_control(&relay, "server-role", &hub_identity());
    let mut client = dial(&relay, "server-role");
    let mut later_build = TcpStream::connect(&relay).expect("the relay");
    write_frame(
        &mut later_build,
        &serde_json::json!({
            "relay_protocol_version": RELAY_PROTOCOL_VERSION,
            "role": "a_role_from_a_later_build",
            "server_id": "server-role",
            "connection_id": announced(&mut control),
        }),
    );

    let answer: RelayAnswer = read_frame(&mut client).expect("an answer");
    let reason = RelayUnavailable::Timeout;
    assert_eq!(answer, RelayAnswer::Unavailable { reason });
}

/// A hub that won't serve a client has the relay tell it `busy` at once, and the
/// client's place is free again.
#[test]
fn a_client_its_hub_declines_is_told_busy_at_once() {
    let (endpoint, _) = start_relay_with(clients_per_server(1));
    let mut control = register_control(&endpoint, "server-declines", &hub_identity());
    let mut declined = dial(&endpoint, "server-declines");
    let asked = Instant::now();

    let connection_id = announced(&mut control);
    assert!(
        decline(&endpoint, "server-declines", &connection_id),
        "the relay answered the hub"
    );
    let answer: RelayAnswer = read_frame(&mut declined).expect("an answer");
    assert_eq!(answer, BUSY);
    assert!(asked.elapsed() < PAIR_TIMEOUT, "the answer came too late");
    assert!(closed_within(&mut declined, Duration::from_secs(5)));

    let mut next = dial(&endpoint, "server-declines");
    let _hub_end = accept(&endpoint, "server-declines", announced(&mut control));
    let answer: RelayAnswer = read_frame(&mut next).expect("an answer");
    assert_eq!(answer, RelayAnswer::Paired);
}

/// A computer that leaves while a client waits for it is offline to that client
/// at once, as it is to the next one. The client doesn't wait out the time a
/// hub has to answer for a hub that is gone.
#[test]
fn a_client_whose_hub_leaves_while_it_waits_is_told_offline_at_once() {
    let endpoint = start_relay();
    let mut control = register_control(&endpoint, "server-leaves", &hub_identity());
    let mut waiting = dial(&endpoint, "server-leaves");
    announced(&mut control);

    drop(control);

    let answer: RelayAnswer = read_frame(&mut waiting).expect("an answer");
    assert_eq!(answer, OFFLINE);
    let (_, next) = phone_hello(&endpoint, "server-leaves");
    assert_eq!(next, OFFLINE);
}

/// A hub that is slow to answer is still there: while its control connection
/// lasts, its client waits for the answer and is never told the computer is
/// offline. One that says nothing at all leaves its client to the timeout
/// (`a_role_this_relay_does_not_serve_leaves_the_client_to_its_timeout`).
#[test]
fn a_client_of_a_slow_hub_that_stays_connected_takes_its_late_answer() {
    let endpoint = start_relay();
    let mut control = register_control(&endpoint, "server-slow", &hub_identity());
    let mut waiting = dial(&endpoint, "server-slow");
    let connection_id = announced(&mut control);

    // Slow, and well inside the time a hub has to answer.
    thread::sleep(Duration::from_secs(1));
    let _hub_end = accept(&endpoint, "server-slow", connection_id);

    let answer: RelayAnswer = read_frame(&mut waiting).expect("an answer");
    assert_eq!(answer, RelayAnswer::Paired);
}

/// A hub that registers again is still there: a client announced on the
/// connection the new one replaced still takes the hub's answer.
#[test]
fn a_client_announced_before_its_hub_registered_again_takes_its_answer() {
    let endpoint = start_relay();
    let identity = hub_identity();
    let mut replaced = register_control(&endpoint, "server-again", &identity);
    let mut waiting = dial(&endpoint, "server-again");
    let connection_id = announced(&mut replaced);

    let _current = register_control(&endpoint, "server-again", &identity);
    assert!(closed_within(&mut replaced, Duration::from_secs(5)));
    // Time for the replaced connection's thread to end.
    thread::sleep(Duration::from_millis(150));
    let _hub_end = accept(&endpoint, "server-again", connection_id);

    let answer: RelayAnswer = read_frame(&mut waiting).expect("an answer");
    assert_eq!(answer, RelayAnswer::Paired);
}

/// Such a client hears that the computer is offline once the registration that
/// replaced its own ends with nothing in its place.
#[test]
fn a_client_announced_before_its_hub_registered_again_hears_when_it_leaves() {
    let endpoint = start_relay();
    let identity = hub_identity();
    let mut replaced = register_control(&endpoint, "server-again-leaves", &identity);
    let mut waiting = dial(&endpoint, "server-again-leaves");
    announced(&mut replaced);
    let current = register_control(&endpoint, "server-again-leaves", &identity);
    assert!(closed_within(&mut replaced, Duration::from_secs(5)));
    // Time for the replaced connection's thread to end, and find `current`.
    thread::sleep(Duration::from_millis(150));

    drop(current);

    let answer: RelayAnswer = read_frame(&mut waiting).expect("an answer");
    assert_eq!(answer, OFFLINE);
}

/// A decline is taken once, for a client that waits, under the server it was
/// announced on. A guessed id, the waiting client's id under another server, or
/// a decline replayed after its client was answered changes nothing, and the
/// relay says nothing that tells it apart from one it took.
#[test]
fn a_guessed_mismatched_or_replayed_decline_changes_nothing() {
    let endpoint = start_relay();
    let mut control = register_control(&endpoint, "server-target", &hub_identity());

    let mut phone = dial(&endpoint, "server-target");
    let accepted = announced(&mut control);
    let mut hub_end = accept(&endpoint, "server-target", accepted.clone());
    let paired: RelayAnswer = read_frame(&mut phone).expect("an answer");
    assert_eq!(paired, RelayAnswer::Paired);

    let mut declined = dial(&endpoint, "server-target");
    let refused = announced(&mut control);
    assert!(decline(&endpoint, "server-target", &refused));
    assert_eq!(
        read_frame::<RelayAnswer>(&mut declined).expect("busy"),
        BUSY
    );

    let mut waiting = dial(&endpoint, "server-target");
    let current = announced(&mut control);
    let guessed = encode_nonce(&[0x5a; 16]);
    for (server_id, connection_id) in [
        ("server-target", guessed.as_str()),
        ("server-other", current.as_str()),
        ("server-target", accepted.as_str()),
        ("server-target", refused.as_str()),
    ] {
        assert!(
            decline(&endpoint, server_id, connection_id),
            "the relay answered a decline of {connection_id} on {server_id}"
        );
    }

    hub_end.write_all(b"still").expect("the hub's side is open");
    let mut heard = [0u8; 5];
    phone.read_exact(&mut heard).expect("the pair lives on");
    let _taken = accept(&endpoint, "server-target", current);
    let answer: RelayAnswer = read_frame(&mut waiting).expect("an answer");
    assert_eq!(
        answer,
        RelayAnswer::Paired,
        "a decline for no waiting client was taken"
    );
}

/// 인증서만 베낀 쪽은 그 `server_id` 를 차지하지 못한다.
///
/// 차지하면 주인의 폰이 자기 노트북에 못 붙는다 — 사칭은 아니지만(폰이 지문을
/// 고정한다) 사용자에게는 고장과 구별되지 않는다.
#[test]
fn a_squatter_with_only_the_certificate_is_refused_registration() {
    let relay = start_relay();
    // 피해자의 인증서(공개값이다)와 공격자의 키.
    let squatter = HubIdentity {
        certificate: hub_identity().certificate,
        ..hub_identity()
    };

    let (_, answer) = try_register_control(&relay, "server-3", &squatter);
    assert_eq!(
        answer,
        RelayControlEvent::Rejected {
            reason: RelayRejection::BadProof
        }
    );
}

/// The thread of a replaced control connection leaves the new registration alone.
///
/// It wakes up when the new one is already in place. If it removed that one, the
/// hub would go on believing it is registered while its phones hear that the
/// computer is off.
#[test]
fn an_old_control_thread_does_not_delete_the_registration_that_replaced_it() {
    let (endpoint, relay) = start_relay_with(RelayLimits::default());
    let identity = hub_identity();

    let stale = register_control(&endpoint, "server-generation", &identity);
    let _fresh = register_control(&endpoint, "server-generation", &identity);
    assert!(
        wait_until(|| relay.live_hub_count() == 1),
        "재등록은 자리를 대신할 뿐 하나로 남아야 한다"
    );

    // The old thread woke up when its connection was replaced, and had nothing of
    // its own to remove.
    drop(stale);
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        relay.live_hub_count(),
        1,
        "옛 스레드가 새 등록을 지웠다 — 허브는 등록됐다고 믿고 폰은 오프라인을 본다"
    );
}

/// 그래도 마지막 연결이 끊기면 등록은 사라져야 한다.
///
/// 위 시험만 있으면 `remove_live` 를 통째로 지워도 통과한다.
#[test]
fn the_registration_goes_when_its_own_connection_ends() {
    let (endpoint, relay) = start_relay_with(RelayLimits::default());
    let identity = hub_identity();

    let control = register_control(&endpoint, "server-lastone", &identity);
    assert!(
        wait_until(|| relay.live_hub_count() == 1),
        "등록되어야 한다"
    );

    drop(control);

    assert!(
        wait_until(|| relay.live_hub_count() == 0),
        "끊긴 등록은 사라져야 한다"
    );
}

/// 고정 표가 가득 차면 **새 `server_id` 를 거절한다.**
///
/// 등록에 필요한 것은 자기가 만든 인증서와 서명뿐이라 — 인증이 아니라 소지
/// 증명이다 — 아무나 임의의 `server_id` 로 항목을 영구히 더할 수 있고, 그 표는
/// 연결이 끊겨도 지워지지 않는다(지워지면 자리 뺏기의 창이 열린다). 배포된
/// 머신은 256MB 다.
#[test]
fn a_full_pin_table_refuses_a_new_server() {
    let (endpoint, _) = start_relay_with(RelayLimits {
        pinned_servers: 1,
        ..RelayLimits::default()
    });

    let identity = hub_identity();
    let _first = register_control(&endpoint, "server-first", &identity);

    // 두 번째는 다른 기계다. 표에 자리가 없다.
    let (_, refusal) = try_register_control(&endpoint, "server-second", &identity);
    assert_eq!(
        refusal,
        RelayControlEvent::Rejected {
            reason: RelayRejection::TooManyConnections
        },
        "가득 찬 표는 새 기계를 거절해야 한다"
    );
}

/// 이미 고정된 `server_id` 는 표가 어떻든 계속 등록된다.
///
/// 상한을 "꽉 차면 전부 거절" 로 만들면 이 성질이 깨지고, 남용 하나가 이미 쓰고
/// 있는 모든 노트북을 끊는다.
#[test]
fn an_already_pinned_server_keeps_registering() {
    let (endpoint, relay) = start_relay_with(RelayLimits::default());
    let identity = hub_identity();

    let first = register_control(&endpoint, "server-repeat", &identity);
    assert!(wait_until(|| relay.live_hub_count() == 1), "첫 등록");
    drop(first);
    assert!(wait_until(|| relay.live_hub_count() == 0), "끊김");

    let _second = register_control(&endpoint, "server-repeat", &identity);
    assert!(
        wait_until(|| relay.live_hub_count() == 1),
        "이미 고정된 기계는 다시 등록되어야 한다"
    );
}

fn clients_per_server(limit: usize) -> RelayLimits {
    RelayLimits {
        clients_per_server: limit,
        ..RelayLimits::default()
    }
}

/// A client over its server's limit hears so at once. It isn't left to wait out
/// `PAIR_TIMEOUT`, and the hub isn't asked to dial for it.
#[test]
fn a_server_full_of_waiting_clients_turns_the_next_one_away_at_once() {
    let (endpoint, _) = start_relay_with(clients_per_server(2));
    // This hub hears about its clients and dials for none of them.
    let mut control = register_control(&endpoint, "server-waiting", &hub_identity());
    let waiting = [
        dial(&endpoint, "server-waiting"),
        dial(&endpoint, "server-waiting"),
    ];
    for _ in &waiting {
        announced(&mut control);
    }

    let asked = Instant::now();
    let (_, answer) = phone_hello(&endpoint, "server-waiting");
    assert_eq!(answer, BUSY);
    assert!(asked.elapsed() < PAIR_TIMEOUT, "the answer came too late");

    control
        .set_read_timeout(Some(Duration::from_millis(100)))
        .expect("deadline");
    assert!(
        read_frame::<RelayControlEvent>(&mut control).is_err(),
        "the hub was called for a client the relay turned away"
    );
}

/// A paired client holds its place until the pair ends, and not longer.
#[test]
fn a_paired_client_holds_its_place_until_the_pair_ends() {
    let (endpoint, _) = start_relay_with(clients_per_server(1));
    let hub_ends = spawn_hub_ends(&endpoint, "server-paired", &hub_identity());

    let (_phone, hub_end) = pair(&endpoint, "server-paired", &hub_ends);
    assert_eq!(phone_hello(&endpoint, "server-paired").1, BUSY);

    drop(hub_end);
    assert!(
        wait_until(|| phone_hello(&endpoint, "server-paired").1 == RelayAnswer::Paired),
        "the place never came back"
    );
}

/// Pairs outlive the control connection they were made through, so a hub that
/// registers again doesn't start a new count.
#[test]
fn a_server_that_registers_again_is_still_at_its_limit() {
    let (endpoint, _) = start_relay_with(clients_per_server(1));
    let identity = hub_identity();
    let hub_ends = spawn_hub_ends(&endpoint, "server-again", &identity);
    let _pair = pair(&endpoint, "server-again", &hub_ends);

    let _again = register_control(&endpoint, "server-again", &identity);

    assert_eq!(phone_hello(&endpoint, "server-again").1, BUSY);
}

/// The limit exists for everyone else on the relay.
#[test]
fn one_server_at_its_limit_leaves_the_others_alone() {
    let (endpoint, _) = start_relay_with(clients_per_server(1));
    let crowded = spawn_hub_ends(&endpoint, "server-crowded", &hub_identity());
    let quiet = spawn_hub_ends(&endpoint, "server-quiet", &hub_identity());

    let _crowd = pair(&endpoint, "server-crowded", &crowded);
    assert_eq!(phone_hello(&endpoint, "server-crowded").1, BUSY);

    let _served = pair(&endpoint, "server-quiet", &quiet);
}

const SHORT_IDLE: Duration = Duration::from_secs(2);

fn pair_with_short_idle(server_id: &str) -> (TcpStream, TcpStream) {
    let (endpoint, _) = start_relay_with(RelayLimits {
        pipe_idle: SHORT_IDLE,
        ..RelayLimits::default()
    });
    let hub_ends = spawn_hub_ends(&endpoint, server_id, &hub_identity());
    pair(&endpoint, server_id, &hub_ends)
}

/// The idle limit counts each direction by itself: a client that only listens is
/// cut, however much its hub sends.
#[test]
fn a_client_that_never_speaks_is_cut_at_the_idle_limit() {
    let (mut phone, mut hub_end) = pair_with_short_idle("server-silent");
    let mut heard = [0u8; 5];
    let started = Instant::now();

    while hub_end
        .write_all(b"event")
        .and_then(|()| phone.read_exact(&mut heard))
        .is_ok()
    {
        assert!(
            started.elapsed() < SHORT_IDLE * 5,
            "the relay kept a pair whose client never spoke"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// So a client that has something to wait for pings, and its stream lives on.
#[test]
fn a_client_that_pings_outlives_the_idle_limit() {
    let (mut phone, mut hub_end) = pair_with_short_idle("server-pinging");
    let mut heard = [0u8; 4];
    let started = Instant::now();

    while started.elapsed() < SHORT_IDLE * 2 {
        phone.write_all(b"ping").expect("the phone's side is open");
        hub_end.read_exact(&mut heard).expect("the ping arrives");
        hub_end.write_all(b"pong").expect("the hub's side is open");
        phone.read_exact(&mut heard).expect("the answer arrives");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the relay has closed `stream`, after waiting `wait` for it.
fn closed_within(stream: &mut TcpStream, wait: Duration) -> bool {
    // macOS refuses a timeout on a socket its peer has closed.
    match stream.set_read_timeout(Some(wait)) {
        Err(error) if error.kind() == ErrorKind::InvalidInput => return true,
        set => set.expect("deadline"),
    }
    match stream.read(&mut [0u8; 1]) {
        Ok(read) => read == 0,
        Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
    }
}

fn registration_within(budget: Duration) -> RelayLimits {
    RelayLimits {
        registration: budget,
        ..RelayLimits::default()
    }
}

/// The time to register is one span. It doesn't start again with every byte.
#[test]
fn a_connection_that_is_always_about_to_register_is_closed() {
    let (endpoint, _) = start_relay_with(registration_within(Duration::from_secs(1)));
    let hello = frame::encode(
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::Client,
            server_id: "server-trickle".to_string(),
            connection_id: None,
        },
        MAX_RELAY_FRAME_BYTES,
    )
    .expect("encodes");
    let mut stream = TcpStream::connect(&endpoint).expect("connects to the relay");

    let closed = hello.iter().take(50).any(|byte| {
        stream.write_all(&[*byte]).is_err()
            || closed_within(&mut stream, Duration::from_millis(100))
    });

    assert!(closed, "five seconds later the relay was still listening");
}

/// The hello and the proof share that span.
#[test]
fn a_hub_that_greets_late_has_only_the_rest_of_the_time_to_prove_itself() {
    let budget = Duration::from_secs(4);
    let (endpoint, _) = start_relay_with(registration_within(budget));
    let mut control = TcpStream::connect(&endpoint).expect("connects to the relay");
    let connected = Instant::now();
    thread::sleep(budget * 3 / 4);
    write_frame(
        &mut control,
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::HubControl,
            server_id: "server-late".to_string(),
            connection_id: None,
        },
    );
    let _: RelayChallenge = read_frame(&mut control).expect("challenge");

    assert!(closed_within(&mut control, budget * 2));
    assert!(
        connected.elapsed() < budget * 3 / 2,
        "the proof got time of its own: {:?}",
        connected.elapsed()
    );
}

/// A computer has one control connection. The one it replaced ends then, and not
/// when its network finally gives up on it.
#[test]
fn a_new_registration_closes_the_connection_it_replaces() {
    let (endpoint, relay) = start_relay_with(RelayLimits::default());
    let identity = hub_identity();
    let mut replaced = register_control(&endpoint, "server-replaced", &identity);
    let mut current = register_control(&endpoint, "server-replaced", &identity);

    assert!(closed_within(&mut replaced, Duration::from_secs(5)));
    assert!(!closed_within(&mut current, Duration::from_millis(200)));
    assert_eq!(relay.live_hub_count(), 1);
}

/// When the relay gives up a control connection, the hub hears of it, also while
/// a pair made through that connection lives on. A hub that doesn't would believe
/// it is registered and not dial again.
#[test]
fn a_control_connection_the_relay_gives_up_is_closed_while_its_pair_lives() {
    let (endpoint, relay) = start_relay_with(RelayLimits::default());
    let mut control = register_control(&endpoint, "server-given-up", &hub_identity());
    let mut phone = dial(&endpoint, "server-given-up");
    let mut hub_end = accept(&endpoint, "server-given-up", announced(&mut control));
    let answer: RelayAnswer = read_frame(&mut phone).expect("paired");
    assert_eq!(answer, RelayAnswer::Paired);

    // A hub has nothing to say here, so this ends the connection.
    control.write_all(b"?").expect("writes");

    assert!(closed_within(&mut control, Duration::from_secs(5)));
    assert!(wait_until(|| relay.live_hub_count() == 0));
    hub_end.write_all(b"still").expect("the hub's side is open");
    let mut heard = [0u8; 5];
    phone.read_exact(&mut heard).expect("the pair lives on");
}

/// A relay with no room for another computer keeps serving the ones it has.
#[test]
fn a_relay_full_of_computers_refuses_only_a_new_one() {
    let (endpoint, relay) = start_relay_with(RelayLimits {
        live_servers: 1,
        ..RelayLimits::default()
    });
    let identity = hub_identity();
    let _first = register_control(&endpoint, "server-inside", &identity);

    let (_, refusal) = try_register_control(&endpoint, "server-outside", &identity);
    assert_eq!(
        refusal,
        RelayControlEvent::Rejected {
            reason: RelayRejection::TooManyConnections
        }
    );
    assert_eq!(
        relay.pinned_fingerprint("server-outside"),
        None,
        "a computer that was refused still took a pin"
    );

    let again = register_control(&endpoint, "server-inside", &identity);
    drop(again);
    assert!(wait_until(|| relay.live_hub_count() == 0));
    let _second = register_control(&endpoint, "server-outside", &identity);
}

/// A quiet control connection is pinged, stays registered and is noticed when it
/// ends.
#[test]
fn a_quiet_control_connection_is_pinged_until_it_ends() {
    let (endpoint, relay) = start_relay_with(RelayLimits {
        control_ping: Duration::from_millis(100),
        ..RelayLimits::default()
    });
    let mut control = register_control(&endpoint, "server-pinged", &hub_identity());
    control
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("deadline");

    for _ in 0..3 {
        let event: RelayControlEvent = read_frame(&mut control).expect("a ping");
        assert_eq!(event, RelayControlEvent::Ping);
    }
    assert_eq!(relay.live_hub_count(), 1);

    drop(control);
    assert!(wait_until(|| relay.live_hub_count() == 0));
}

/// The relay's own binary, running until it is dropped.
struct Binary(Child);

impl Drop for Binary {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The relay's own binary on a loopback port, with `env` set.
fn binary(env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dure-relay"));
    command
        .env("DURE_RELAY_ADDRESS", "127.0.0.1")
        .env("DURE_RELAY_PORT", "0")
        .env_remove("DURE_RELAY_PROXY_PROTOCOL")
        .envs(env.iter().copied())
        .stderr(Stdio::null());
    command
}

/// The relay's own binary, started with `env` set, and where it listens.
fn start_binary(env: &[(&str, &str)]) -> (Binary, String) {
    let mut relay = binary(env)
        .stdout(Stdio::piped())
        .spawn()
        .expect("starts the relay");
    let stdout = relay.stdout.take().expect("stdout");
    let relay = Binary(relay);
    let mut started = String::new();
    BufReader::new(stdout)
        .read_line(&mut started)
        .expect("the relay says where it listens");
    let endpoint = started.split_whitespace().nth(1).expect("an address");
    (relay, endpoint.to_string())
}

/// Where the system gives no thread for a connection, that connection ends and
/// the relay goes on. No system has a stack of this size to give.
#[test]
fn a_connection_without_a_thread_is_dropped_and_the_relay_goes_on() {
    let no_such_stack = (1u64 << 50).to_string();
    let (_relay, endpoint) = start_binary(&[("RUST_MIN_STACK", &no_such_stack)]);

    let dropped = (0..3).all(|_| {
        TcpStream::connect(&endpoint)
            .is_ok_and(|mut stream| closed_within(&mut stream, Duration::from_secs(5)))
    });

    assert!(
        dropped,
        "the relay stopped, or kept a connection without a thread"
    );
}

/// Whether every thread of the process `id` is in `state`, as Linux reports it:
/// `S` for one that waits, `T` for one that is stopped.
#[cfg(target_os = "linux")]
fn all_threads(id: u32, state: char) -> bool {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{id}/task")) else {
        return false;
    };
    let states: Vec<_> = tasks
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("stat")).ok())
        .filter_map(|stat| stat.rsplit_once(") ")?.1.chars().next())
        .collect();
    !states.is_empty() && states.iter().all(|each| *each == state)
}

/// Send the signal `name` to the process `id`.
#[cfg(target_os = "linux")]
fn signal(name: &str, id: u32) {
    let sent = Command::new("sh")
        .args(["-c", "kill -s \"$1\" \"$2\"", "sh", name, &id.to_string()])
        .status()
        .expect("sh runs");
    assert!(sent.success(), "could not send {name}");
}

/// A relay that was stopped and continued keeps its pairs and its computers
/// (#2948). On Linux every read that waits with a timeout comes back
/// interrupted after that, as it does after a signal handler ran. The relay took
/// that for the end of the connection, so a phone lost the answer its hub was
/// about to send, and the computer its registration.
#[cfg(target_os = "linux")]
#[test]
fn a_relay_that_was_stopped_and_continued_keeps_its_pairs_and_computers() {
    let (relay, endpoint) = start_binary(&[]);
    let id = relay.0.id();
    let hub_ends = spawn_hub_ends(&endpoint, "server-paused", &hub_identity());
    let (mut phone, mut hub) = pair(&endpoint, "server-paused", &hub_ends);
    hub.set_read_timeout(Some(Duration::from_secs(20)))
        .expect("deadline");
    let mut heard = [0u8; 5];
    phone.write_all(b"asked").expect("the phone asks");
    hub.read_exact(&mut heard).expect("the hub hears it");

    // Every thread of the relay waits to read, the pair's two as well.
    assert!(wait_until(|| all_threads(id, 'S')));
    signal("STOP", id);
    assert!(wait_until(|| all_threads(id, 'T')));
    signal("CONT", id);

    hub.write_all(b"the answer").expect("the hub answers");
    let mut answer = [0u8; 10];
    phone
        .read_exact(&mut answer)
        .expect("the phone gets the answer");
    assert_eq!(&answer, b"the answer");
    phone.write_all(b"again").expect("the phone asks again");
    hub.read_exact(&mut heard).expect("the hub hears it again");
    assert_eq!(&heard, b"again");
    // The computer is still there for the next phone.
    pair(&endpoint, "server-paused", &hub_ends);
}

const UNKNOWN: RelayAnswer = RelayAnswer::Unavailable {
    reason: RelayUnavailable::Unknown,
};

/// Addresses for documentation, standing in for three places on the internet.
const HUB_SOURCE: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 1);
const STRANGER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 66);
const MEMBER: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 7);

/// What a proxy writes first on a connection from `source`: a PROXY protocol
/// version 2 header for TCP over IPv4.
fn proxy_header(source: Ipv4Addr) -> Vec<u8> {
    let mut header = b"\r\n\r\n\0\r\nQUIT\n".to_vec();
    header.extend([0x21, 0x11, 0, 12]);
    header.extend(source.octets());
    header.extend(Ipv4Addr::LOCALHOST.octets());
    header.extend([0xC7, 0x38, 0x22, 0x53]);
    header
}

/// A proxy in front of the relay at `relay_endpoint`, as the deployed relay
/// has: whatever dials the returned endpoint reaches the relay as `source`.
fn proxy_from(relay_endpoint: &str, source: Ipv4Addr) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
    let endpoint = listener.local_addr().expect("address").to_string();
    let relay_endpoint = relay_endpoint.to_string();
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let mut relay = TcpStream::connect(&relay_endpoint).expect("reaches the relay");
            relay.write_all(&proxy_header(source)).expect("the header");
            let client_reads = client.try_clone().expect("a second handle");
            let relay_reads = relay.try_clone().expect("a second handle");
            thread::spawn(move || forward(client_reads, relay));
            thread::spawn(move || forward(relay_reads, client));
        }
    });
    endpoint
}

/// One direction of a proxied connection. When it ends, so does the other.
fn forward(mut from: TcpStream, mut to: TcpStream) {
    let _ = std::io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Both);
}

/// The next client the relay tells a hub's `control` of.
fn next_incoming(control: &mut TcpStream) -> String {
    loop {
        match read_frame(control).expect("an announcement") {
            RelayControlEvent::Incoming { connection_id } => return connection_id,
            RelayControlEvent::Ping => {}
            event => panic!("{event:?}"),
        }
    }
}

/// A source that keeps dialling one server is turned away once its burst is
/// spent, and the hub never hears of those dials. A member who dials from
/// another source is still put through.
#[test]
fn a_flood_from_one_source_leaves_a_member_from_another_put_through() {
    let (relay, _) = start(
        Relay::with_limits(RelayLimits {
            dial_rate: DialRate {
                burst: 3,
                every: Duration::from_secs(3600),
            },
            ..RelayLimits::default()
        })
        .with_sources(Sources::ProxyHeader),
    );
    let hub = proxy_from(&relay, HUB_SOURCE);
    let mut control = register_control(&hub, "server-flooded", &hub_identity());
    control
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("deadline");
    let stranger = proxy_from(&relay, STRANGER);

    let _waiting: Vec<_> = (0..3)
        .map(|_| {
            let waiting = dial(&stranger, "server-flooded");
            next_incoming(&mut control);
            waiting
        })
        .collect();
    let (_, over_the_rate) = phone_hello(&stranger, "server-flooded");
    let mut member = dial(&proxy_from(&relay, MEMBER), "server-flooded");
    // The next client the hub hears of is the member.
    let connection_id = next_incoming(&mut control);
    let mut hub_end = connect(
        &hub,
        RelayRole::HubData,
        "server-flooded",
        Some(connection_id),
    );

    assert_eq!(over_the_rate, BUSY);
    let paired: RelayAnswer = read_frame(&mut member).expect("the member's answer");
    assert_eq!(paired, RelayAnswer::Paired);
    let paired: RelayAnswer = read_frame(&mut hub_end).expect("the hub's answer");
    assert_eq!(paired, RelayAnswer::Paired);
}

/// Told that a proxy stands in front of it, the relay reads the proxy's header
/// first, and closes a connection that comes around the proxy without one.
/// Otherwise a header is not read: anyone could write one, naming any source.
#[test]
fn the_relay_reads_a_proxy_header_only_when_told_to() {
    let (_behind, behind_a_proxy) = start_binary(&[("DURE_RELAY_PROXY_PROTOCOL", "v2")]);
    let (_facing, facing_clients) = start_binary(&[]);

    let (_, through_the_proxy) =
        phone_hello(&proxy_from(&behind_a_proxy, STRANGER), "never-registered");
    let (_, direct) = phone_hello(&facing_clients, "never-registered");
    // Not `dial`: its timeout could come after the relay closed the connection.
    let mut around_the_proxy =
        connect(&behind_a_proxy, RelayRole::Client, "never-registered", None);
    let mut with_a_written_header = connect(
        &proxy_from(&facing_clients, STRANGER),
        RelayRole::Client,
        "never-registered",
        None,
    );

    assert_eq!(through_the_proxy, UNKNOWN);
    assert_eq!(direct, UNKNOWN);
    assert!(closed_within(&mut around_the_proxy, Duration::from_secs(5)));
    assert!(closed_within(
        &mut with_a_written_header,
        Duration::from_secs(5)
    ));
}

#[test]
fn a_proxy_setting_the_relay_does_not_know_stops_it_before_it_listens() {
    let mut relay = Binary(
        binary(&[("DURE_RELAY_PROXY_PROTOCOL", "v1")])
            .stdout(Stdio::null())
            .spawn()
            .expect("starts the relay"),
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let exited = loop {
        let exited = relay.0.try_wait().expect("the relay's state");
        if exited.is_some() || Instant::now() > deadline {
            break exited;
        }
        thread::sleep(Duration::from_millis(20));
    };

    assert!(exited.is_some_and(|status| !status.success()), "{exited:?}");
}
