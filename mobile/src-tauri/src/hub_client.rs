//! Phone hub requests on top of [`dure_hub_client`].
//!
//! Relay dialing, certificate fingerprint pinning (`dure_hub_client::tls::PinnedCertificate`,
//! TLS 1.3 only), deadline sockets and greeting framing live in
//! `crates/dure-hub-client`, shared with the desktop app, the backend and the
//! team hub. This module maps those errors onto the phone's stable screen codes
//! and runs each phone-specific hub request.

use crate::hub_store::HubEntry;
use dure_hub_client::HubAddress;
pub use dure_hub_client::{HubPin, HubStream, TimedSocket, TimedStream, OPEN_BUDGET};
use dure_hub_protocol::catalog::{self, HubCatalog, HUB_CATALOG_VERSION};
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::{self, HelloError, HubHelloAck, HubRequest};
use dure_hub_protocol::redemption::{self, KnownAs, RedemptionId};
use dure_hub_protocol::relay::RelayUnavailable;
use dure_hub_protocol::versioned::DocumentError;
use hmux_client::transport::{AttachedTransport, FrameWriter, TransportInterrupt};
use hmux_ssh_transport::session_resolution::{self, SessionResolution};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = hello::CLIENT_READ_TIMEOUT;

#[derive(Debug)]
pub enum HubClientError {
    /// The stored fingerprint does not have a fingerprint's shape. Checked
    /// before any socket is opened.
    UnusablePin,
    /// Could not resolve, reach, or finish reading from the hub.
    Unreachable(String),
    /// TLS failed, including a certificate fingerprint mismatch.
    NotThisMachine(String),
    /// The peer speaks another version or broke a frame.
    Protocol(String),
    /// The hub closed cleanly on this device token without answering.
    Refused,
    /// The computer did not take a one-time pairing code. It does not say why
    /// (`dure_hub_protocol::redemption`), and for the person every reason has
    /// one way on: a new code.
    OfferSpent,
    /// The relay knows this computer, and it is not connected right now.
    ComputerOffline,
    /// An older pairing without an internet relay never touches private
    /// addresses on the local network.
    RelayRequired,
    /// The computer lists its sessions in a newer format than this phone
    /// reads. Nothing on it is broken, and asking again changes nothing: only
    /// an update of this phone reads it (#1923).
    PhoneOutdated,
    Gateway(hmux_ssh_transport::CatalogError),
}

impl std::fmt::Display for HubClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gateway(error) => write!(formatter, "{error}"),
            Self::UnusablePin => write!(
                formatter,
                "이 컴퓨터의 인증서 지문이 저장되어 있지 않습니다. 다시 페어링하세요"
            ),
            Self::Unreachable(detail) => {
                write!(formatter, "컴퓨터에 연결하지 못했습니다: {detail}")
            }
            Self::NotThisMachine(detail) => write!(
                formatter,
                "페어링한 그 컴퓨터가 아닙니다. 연결을 끊었습니다: {detail}"
            ),
            Self::Protocol(detail) => write!(formatter, "{detail}"),
            Self::Refused => write!(
                formatter,
                "이 기기가 컴퓨터에서 취소되었거나 등록되어 있지 않습니다. 다시 \
                 페어링하세요"
            ),
            Self::OfferSpent => write!(
                formatter,
                "This pairing code has expired or was already used. Show a new code on the \
                 computer and try again"
            ),
            Self::ComputerOffline => write!(
                formatter,
                "컴퓨터가 꺼져 있거나 인터넷에 연결되어 있지 않습니다"
            ),
            Self::RelayRequired => {
                formatter.write_str("인터넷 릴레이가 없는 연결입니다. 다시 페어링하세요")
            }
            Self::PhoneOutdated => formatter.write_str(
                "This computer's Dure is newer than this phone can read. Update Dure on this phone",
            ),
        }
    }
}

impl std::error::Error for HubClientError {}

impl HubClientError {
    /// Stable code the phone screens switch on; never translated.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Gateway(error) => error.code(),
            Self::UnusablePin => "hub_unusable_pin",
            Self::Unreachable(_) => "hub_unreachable",
            Self::NotThisMachine(_) => "hub_not_this_machine",
            Self::Protocol(_) => "hub_protocol",
            Self::Refused => "hub_refused",
            Self::OfferSpent => "hub_offer_spent",
            Self::ComputerOffline => "hub_computer_offline",
            Self::RelayRequired => "hub_relay_required",
            Self::PhoneOutdated => "hub_phone_outdated",
        }
    }
}

impl From<dure_hub_client::HubClientError> for HubClientError {
    fn from(error: dure_hub_client::HubClientError) -> Self {
        match error {
            dure_hub_client::HubClientError::UnusablePin => Self::UnusablePin,
            dure_hub_client::HubClientError::Unreachable(detail) => Self::Unreachable(detail),
            dure_hub_client::HubClientError::Relay(RelayUnavailable::Offline) => {
                Self::ComputerOffline
            }
            dure_hub_client::HubClientError::Relay(
                reason @ (RelayUnavailable::Timeout | RelayUnavailable::Busy),
            ) => Self::Unreachable(format!("relay: {reason:?}")),
            dure_hub_client::HubClientError::Relay(RelayUnavailable::Unknown) => {
                Self::Protocol("relay: Unknown".to_string())
            }
            dure_hub_client::HubClientError::NotThisHub(detail) => Self::NotThisMachine(detail),
            dure_hub_client::HubClientError::Protocol(detail) => Self::Protocol(detail),
            // A dropped connection after the hello is transient on the phone:
            // keep `hub_unreachable` so queued sends and screens handle it as
            // a network failure rather than a protocol error.
            dure_hub_client::HubClientError::ConnectionLost => Self::Unreachable(error.to_string()),
            // The phone sends `removal_notice: true`, so a clean TLS
            // `close_notify` before any acknowledgement is the hub's explicit
            // removal notice (or a spent one-time code during pairing).
            dure_hub_client::HubClientError::Silent => Self::Refused,
            dure_hub_client::HubClientError::NotSigned(detail) => Self::Protocol(detail),
            dure_hub_client::HubClientError::Refused(_) => Self::Protocol(error.to_string()),
        }
    }
}

impl From<HelloError> for HubClientError {
    fn from(error: HelloError) -> Self {
        match error {
            HelloError::Frame(FrameError::Closed) => Self::Refused,
            HelloError::Frame(FrameError::TimedOut) => {
                Self::Unreachable("컴퓨터가 제때 답하지 않았습니다".to_string())
            }
            HelloError::Frame(FrameError::Truncated(detail)) => {
                Self::Unreachable(detail.to_string())
            }
            other => Self::Protocol(other.to_string()),
        }
    }
}

/// Establish a pinned TLS 1.3 session over `transport` via `dure-hub-client`'s
/// `PinnedCertificate` verifier.
pub fn attach_tls(
    transport: TimedSocket,
    pinned_fingerprint: &str,
) -> Result<TimedStream, HubClientError> {
    let pin = HubPin::new(pinned_fingerprint)?;
    Ok(dure_hub_client::attach_tls(transport, &pin)?)
}

/// Dial the relay and ask it to pair this socket with `server_id` within `budget`.
pub fn dial_relay(
    relay_endpoint: &str,
    server_id: &str,
    budget: Duration,
) -> Result<TimedSocket, HubClientError> {
    Ok(dure_hub_client::dial_relay(
        relay_endpoint,
        server_id,
        budget,
    )?)
}

/// Send the phone's catalog greeting and read the hub's acknowledgement.
pub fn handshake<S: Read + Write>(
    stream: &mut S,
    token: &str,
) -> Result<HubHelloAck, HubClientError> {
    handshake_for(stream, token, HubRequest::Catalog)
}

/// Send the phone's greeting for `request` and read the hub's acknowledgement.
pub fn handshake_for<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    Ok(dure_hub_client::greet_phone(stream, token, request)?)
}

/// Send the phone's greeting on a deadline-bound TLS stream and return the
/// opened session without the opening deadline.
pub fn handshake_timed(
    stream: TimedStream,
    token: &str,
    request: HubRequest,
) -> Result<(HubHelloAck, HubStream), HubClientError> {
    Ok(dure_hub_client::handshake_phone(stream, token, request)?)
}

/// Read one catalog document from an acknowledged hub stream.
pub fn read_catalog<S: Read + Write>(stream: &mut S) -> Result<HubCatalog, HubClientError> {
    catalog::read(stream).map_err(|error| match error {
        // A list from a newer computer, not a broken one. An older
        // computer's stays a format error: updating this phone won't read it.
        DocumentError::UnsupportedVersion { found, .. } if found > HUB_CATALOG_VERSION => {
            HubClientError::PhoneOutdated
        }
        other => HubClientError::Protocol(other.to_string()),
    })
}

/// Connect through the relay, greet the hub and fetch its session catalog.
///
/// Older pairings without an internet relay are refused before opening any
/// socket so iOS Local Network permission is never triggered.
pub fn fetch_catalog(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
) -> Result<(HubHelloAck, HubCatalog), HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (ack, mut stream) = handshake_timed(tls, token, HubRequest::Catalog)?;
    let catalog = read_catalog(&mut stream)?;
    Ok((ack, catalog))
}

/// Query source-control state or actions for one session.
pub fn send_git_status(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::HubGitStatusResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::git_status::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read the diff patch for one file in a session.
pub fn send_file_diff(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::HubFileDiffResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::file_diff::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read or create a local folder on the hub computer.
pub fn send_folder_browser(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::folder_browser::HubFolderBrowserResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::folder_browser::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read or switch one session's provider account.
pub fn send_session_account(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::session_account::HubSessionAccountResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::session_account::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Change one setting of an agent on the paired computer.
pub fn send_agent_setting(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_setting::HubAgentSettingResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::agent_setting::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Raise an agent's read mark on the paired computer (`MarkAgentReadV1`, #2056).
pub fn send_agent_read(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_read::HubAgentReadResult, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, mut stream) = handshake_timed(tls, token, request)?;
    dure_hub_protocol::agent_read::read(&mut stream)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read one notice's words (`NoticeV1`) by its exact id over the pinned link,
/// keeping relay pairing, TLS, greeting and answer all under `deadline`.
pub fn read_notice(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    notice: &str,
    deadline: Instant,
) -> Result<dure_hub_protocol::notice::HubNoticeAnswer, HubClientError> {
    let pin = HubPin::new(pinned_fingerprint)?;
    let (relay_endpoint, server_id) = relay.ok_or(HubClientError::RelayRequired)?;
    let budget = time_left(deadline)?;
    let transport = dure_hub_client::dial_relay(relay_endpoint, server_id, budget)?;
    notice_through(transport, &pin, token, notice)
}

/// [`read_notice`] on a socket already open to the computer.
pub fn notice_on(
    transport: TcpStream,
    _host: &str,
    pinned_fingerprint: &str,
    token: &str,
    notice: &str,
    deadline: Instant,
) -> Result<dure_hub_protocol::notice::HubNoticeAnswer, HubClientError> {
    let pin = HubPin::new(pinned_fingerprint)?;
    notice_through(TimedSocket::new(transport, deadline), &pin, token, notice)
}

fn notice_through(
    transport: TimedSocket,
    pin: &HubPin,
    token: &str,
    notice: &str,
) -> Result<dure_hub_protocol::notice::HubNoticeAnswer, HubClientError> {
    let mut tls = dure_hub_client::attach_tls(transport, pin)?;
    let request = HubRequest::NoticeV1 {
        notice: notice.to_string(),
    };
    handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::notice::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

fn time_left(deadline: Instant) -> Result<Duration, HubClientError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(HubClientError::Unreachable(
            "The time for this alert ran out".to_string(),
        ));
    }
    Ok(left)
}

/// Redeems a one-time pairing code: the computer registers this phone under
/// `device_label` and answers with the device token it takes from then on.
pub fn redeem_offer(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    secret: &str,
    redemption_id: RedemptionId,
    device_label: String,
    known_as: Option<KnownAs>,
) -> Result<String, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let request = HubRequest::RedeemOfferV1 {
        redemption_id,
        device_label,
        known_as,
    };
    let (_ack, mut stream) =
        handshake_timed(tls, secret, request).map_err(|error| match error {
            // A clean close, which only the computer can send.
            HubClientError::Refused => HubClientError::OfferSpent,
            other => other,
        })?;
    redemption::read(&mut stream).map_err(|error| match error {
        HelloError::Frame(FrameError::Closed) => HubClientError::Unreachable(
            "The computer closed the connection before it finished pairing".to_string(),
        ),
        other => other.into(),
    })
}

/// A fresh pinned TLS connection to a paired computer, through its relay.
pub(crate) fn dial(entry: &HubEntry) -> Result<HubStream, HubClientError> {
    let relay = entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref());
    dial_tls(&entry.endpoint, relay, &entry.fingerprint)
}

fn dial_timed(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
) -> Result<TimedStream, HubClientError> {
    let pin = HubPin::new(pinned_fingerprint)?;
    let (relay_endpoint, server_id) = relay.ok_or(HubClientError::RelayRequired)?;
    let address = HubAddress {
        relay_endpoint: relay_endpoint.to_string(),
        server_id: server_id.to_string(),
        pin,
    };
    Ok(dure_hub_client::connect(&address)?)
}

pub(crate) fn dial_tls(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
) -> Result<HubStream, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    Ok(HubStream::new(tls.conn, tls.sock.opened()))
}

fn gateway_tls(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    writable: bool,
    box_id: &str,
) -> Result<HubStream, HubClientError> {
    let tls = dial_timed(relay, pinned_fingerprint)?;
    let (_ack, stream) = handshake_timed(
        tls,
        token,
        HubRequest::Attach {
            writable,
            box_id: box_id.to_string(),
        },
    )?;
    Ok(stream)
}

pub fn resolve_session_successor(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    box_id: &str,
    source: &hmux_client::SessionFence,
) -> Result<SessionResolution<crate::catalog::RemoteSession>, HubClientError> {
    let started = Instant::now();
    let tls = gateway_tls(relay, pinned_fingerprint, token, false, box_id)?;
    resolve_gateway_session(
        tls,
        source,
        REQUEST_TIMEOUT.saturating_sub(started.elapsed()),
    )
}

fn resolve_gateway_session(
    tls: HubStream,
    source: &hmux_client::SessionFence,
    budget: Duration,
) -> Result<SessionResolution<crate::catalog::RemoteSession>, HubClientError> {
    let (reader, writer, interrupt) = dure_hub_protocol::tls::split(tls)
        .map_err(|error| HubClientError::Unreachable(error.to_string()))?;
    let (mut reader, mut writer, interrupt) =
        crate::hub_transport::frame_halves(reader, writer, interrupt);
    let watchdog = crate::relay::Watchdog::arm(interrupt, budget);
    let answer = session_resolution::request(source)
        .map_err(HubClientError::Gateway)
        .and_then(|request| {
            writer
                .write_frame(&request)
                .map_err(|error| HubClientError::Unreachable(error.to_string()))?;
            session_resolution::read(&mut reader, source).map_err(HubClientError::Gateway)
        });
    if watchdog.fired() {
        return Err(HubClientError::Unreachable(
            "Session resolution timed out; reconnect to check again".into(),
        ));
    }
    answer
}

pub fn open_transport(
    _endpoint: &str,
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    writable: bool,
    box_id: &str,
) -> Result<(AttachedTransport, Arc<dyn TransportInterrupt>), HubClientError> {
    let tls = gateway_tls(relay, pinned_fingerprint, token, writable, box_id)?;
    let (reader, writer, interrupt) = dure_hub_protocol::tls::split(tls)
        .map_err(|error| HubClientError::Unreachable(error.to_string()))?;
    let (reader, writer, interrupt) = crate::hub_transport::frame_halves(reader, writer, interrupt);
    let handle = Arc::clone(&interrupt) as Arc<dyn TransportInterrupt>;
    Ok((
        AttachedTransport::relayed(Box::new(reader), Box::new(writer), interrupt),
        handle,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::fingerprint;
    use dure_hub_protocol::hello::HUB_HELLO_VERSION;
    use std::io::Cursor;

    struct Duplex {
        incoming: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Duplex {
        fn new(incoming: Vec<u8>) -> Self {
            Self {
                incoming: Cursor::new(incoming),
                written: Vec::new(),
            }
        }
    }

    impl Read for Duplex {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.incoming.read(buffer)
        }
    }

    impl Write for Duplex {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn every_shared_client_error_maps_to_its_phone_code() {
        use dure_hub_client::HubClientError as Shared;
        for (shared, expected) in [
            (Shared::UnusablePin, "hub_unusable_pin"),
            (Shared::Unreachable("down".into()), "hub_unreachable"),
            (
                Shared::Relay(RelayUnavailable::Offline),
                "hub_computer_offline",
            ),
            (Shared::Relay(RelayUnavailable::Timeout), "hub_unreachable"),
            (Shared::Relay(RelayUnavailable::Busy), "hub_unreachable"),
            (Shared::Relay(RelayUnavailable::Unknown), "hub_protocol"),
            (Shared::NotThisHub("wrong".into()), "hub_not_this_machine"),
            (Shared::Protocol("bad".into()), "hub_protocol"),
            (Shared::ConnectionLost, "hub_unreachable"),
            (Shared::Silent, "hub_refused"),
            (Shared::NotSigned("no".into()), "hub_protocol"),
            (Shared::Refused(Vec::new()), "hub_protocol"),
        ] {
            let mapped = HubClientError::from(shared);
            assert_eq!(mapped.code(), expected, "{mapped:?}");
        }
    }

    #[test]
    fn fetching_refuses_an_unusable_pin_before_opening_a_socket() {
        let outcome = fetch_catalog("127.0.0.1:9", None, "not a fingerprint", "token-1");

        assert!(matches!(outcome, Err(HubClientError::UnusablePin)));
    }

    #[test]
    fn a_hub_without_an_internet_relay_is_refused_before_local_network_dial() {
        let outcome = fetch_catalog(
            "192.168.0.12:47823",
            None,
            &fingerprint::of_der(b"the laptop"),
            "token-1",
        );

        assert_eq!(
            outcome.expect_err("relay is required").code(),
            "hub_relay_required"
        );
    }

    #[test]
    fn the_handshake_sends_the_token_the_hub_will_read() {
        let ack = hello::encode_ack("device-1", "내 폰").expect("ack");
        let mut stream = Duplex::new(ack);

        let received = handshake(&mut stream, "token-1").expect("reads ack");

        assert_eq!(received.device_id, "device-1");
        assert_eq!(received.hub_hello_version, HUB_HELLO_VERSION);
        let sent = hello::read_hello(&mut stream.written.as_slice()).expect("hub reads hello");
        assert_eq!(sent.token, "token-1");
        // This phone drops only what a computer granted when it says the
        // phone was removed (`unpair::take_back_grant`), so it may be told.
        assert!(sent.removal_notice && sent.tells_held_hosts);
    }

    #[test]
    fn a_hub_that_closes_without_answering_reads_as_a_refusal() {
        let mut stream = Duplex::new(Vec::new());

        let outcome = handshake(&mut stream, "token-1");

        assert!(
            matches!(outcome, Err(HubClientError::Refused)),
            "{outcome:?}"
        );
        assert_eq!(HubClientError::Refused.code(), "hub_refused");
    }

    #[test]
    fn the_catalog_the_hub_wrote_is_the_catalog_the_phone_reads() {
        let sent = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            chat_sessions: Vec::new(),
            hub_catalog_version: HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: vec![dure_hub_protocol::catalog::UnreachableBox {
                box_id: "gate1".to_string(),
                box_label: "Gate1".to_string(),
                detail: "시간이 초과되었습니다".to_string(),
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let mut stream = Duplex::new(catalog::encode(&sent).expect("encodes"));

        let received = read_catalog(&mut stream).expect("reads catalog");

        assert_eq!(received, sent);
    }

    #[test]
    fn a_list_in_a_newer_format_asks_for_a_phone_update() {
        let listed = |hub_catalog_version| {
            let catalog = HubCatalog {
                boxes: Vec::new(),
                held_hosts: false,
                chat_sessions: Vec::new(),
                hub_catalog_version,
                layout: None,
                push_registration: None,
                sessions: Vec::new(),
                unreachable: Vec::new(),
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                personal: None,
                agent_spawn: None,
            };
            let mut stream = Duplex::new(catalog::encode(&catalog).expect("encodes"));
            read_catalog(&mut stream)
                .map(|_| ())
                .map_err(|error| error.code())
        };

        assert_eq!(listed(HUB_CATALOG_VERSION + 1), Err("hub_phone_outdated"));
        assert_eq!(listed(HUB_CATALOG_VERSION - 1), Err("hub_protocol"));
        assert_eq!(listed(HUB_CATALOG_VERSION), Ok(()));
    }
}
