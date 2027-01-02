//! The phone's end of a paired computer's hub.
//!
//! Reaching the computer and proving it is the paired one is
//! `dure_hub_client`'s, which the desktop app and the backend use as well: the
//! relay, TLS 1.3 and the one certificate the phone pinned when it scanned the
//! code. This module adds what is the phone's own:
//!
//! - the greeting, sent inside that TLS session with the device token. It asks
//!   to be told when the computer removed this phone ([`handshake_for`]);
//! - the code its screens branch on for each way this can fail
//!   ([`HubClientError::code`]);
//! - the requests, each one greeting and one answer.

use crate::hub_store::HubEntry;
use dure_hub_client::{HubPin, HubStream, TimedStream, OPEN_BUDGET};
use dure_hub_protocol::attach::{Failure, Outcome};
use dure_hub_protocol::catalog::{self, HubCatalog, HUB_CATALOG_VERSION};
use dure_hub_protocol::catalog_changes::Request;
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::{self, HelloError, HubHelloAck, HubRequest};
use dure_hub_protocol::redemption::{self, KnownAs, RedemptionId};
use dure_hub_protocol::relay::RelayUnavailable;
use dure_hub_protocol::versioned::DocumentError;
use hmux_client::transport::{AttachedTransport, FrameWriter, TransportInterrupt};
use hmux_ssh_transport::session_resolution::{self, SessionResolution};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 소켓 하나가 조용히 있을 수 있는 시간.
///
/// 목록 한 번은 짧다. 이 값은 "노트북이 답하지 않는다" 를 사용자에게 말해 주기
/// 까지의 상한이고, attach 가 붙는 슬라이스에서는 그쪽이 자기 값을 갖는다 —
/// 붙어서 보고만 있는 화면은 조용한 것이 정상이다. The hub answers inside it,
/// so the value is the protocol's, not this client's.
const REQUEST_TIMEOUT: Duration = dure_hub_protocol::hello::CLIENT_READ_TIMEOUT;

#[derive(Debug)]
pub enum HubClientError {
    /// 고정해 둔 지문이 지문의 모양이 아니다. **소켓을 열기 전에** 걸러진다.
    UnusablePin,
    /// 주소를 풀지 못했거나 붙지 못했다.
    Unreachable(String),
    /// TLS refused the other side: another certificate than the pinned one, or
    /// that one without its key.
    NotThisMachine(String),
    /// 붙긴 했는데 상대가 이 판을 말하지 않거나 프레임이 깨졌다.
    Protocol(String),
    /// 허브가 이 기기를 받아들이지 않고 끊었다.
    Refused,
    /// The computer did not take a one-time pairing code. It does not say why
    /// (`dure_hub_protocol::redemption`), and for the person every reason has
    /// one way on: a new code.
    OfferSpent,
    /// 릴레이는 이 컴퓨터를 알지만 지금 붙어 있지 않다.
    ///
    /// 다른 실패와 뭉치지 않는다. 사용자가 **고칠 수 있는** 유일한 실패이고,
    /// 밖에서 폰을 꺼낸 사람이 가장 먼저 알아야 하는 것이다.
    ComputerOffline,
    /// 인터넷 릴레이가 없는 옛 페어링은 사설 주소를 건드리지 않는다.
    RelayRequired,
    /// The computer lists its sessions in a newer format than this phone
    /// reads. Nothing on it is broken, and asking again changes nothing: only
    /// an update of this phone reads it (#1923).
    PhoneOutdated,
    Gateway(hmux_ssh_transport::CatalogError),
    Attach(Failure),
}

impl std::fmt::Display for HubClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Attach(code) => {
                let value = serde_json::to_value(code).map_err(|_| std::fmt::Error)?;
                formatter.write_str(value.as_str().unwrap_or("unknown"))
            }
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
    /// 화면이 분기에 쓰는 값. 문구는 번역되지만 이것은 아니다.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Gateway(error) => error.code(),
            Self::Attach(_) => "hub_attach_failed",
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

impl From<HelloError> for HubClientError {
    fn from(error: HelloError) -> Self {
        match error {
            // A clean close before any answer is the hub's TLS `close_notify`
            // (`end_unaccepted` in its listener), sent with no reason. For a
            // device token it comes only for a token the hub removed, and only
            // because this phone's greeting asks (`removal_notice`). For a
            // one-time code it means the code is spent (`redeem_offer`). Every
            // other refusal ends the connection without it, which reads as
            // `Truncated` below.
            HelloError::Frame(FrameError::Closed) => Self::Refused,
            // 시간 초과와 중간 끊김은 거절이 아니다. 여기를 `Refused` 로 뭉치면,
            // 핸드셰이크 직후 와이파이를 벗어난 사용자에게 "이 기기가
            // 취소되었습니다. 다시 페어링하세요" 라고 말하게 된다 — 재페어링은
            // 책상까지 걸어가는 일이고, 잠깐 끊긴 사람에게 시킬 일이 아니다.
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

impl From<dure_hub_client::HubClientError> for HubClientError {
    /// What can go wrong before the greeting, in the phone's codes.
    fn from(error: dure_hub_client::HubClientError) -> Self {
        use dure_hub_client::HubClientError as Shared;
        match error {
            Shared::UnusablePin => Self::UnusablePin,
            Shared::Unreachable(detail) => Self::Unreachable(detail),
            Shared::NotThisHub(detail) => Self::NotThisMachine(detail),
            Shared::Protocol(detail) => Self::Protocol(detail),
            // The one relay reason a person can do something about.
            Shared::Relay(RelayUnavailable::Offline) => Self::ComputerOffline,
            Shared::Relay(reason) => Self::Protocol(format!("릴레이: {reason:?}")),
            // These come of the shared crate's own greeting, which the phone
            // does not send. None may read as [`Self::Refused`], on which the
            // phone drops its pairing.
            Shared::ConnectionLost | Shared::Silent | Shared::NotSigned(_) | Shared::Refused(_) => {
                Self::Unreachable(error.to_string())
            }
        }
    }
}

/// Greet the computer with the device token on a session [`dial_tls`] opened.
///
/// It takes that session and no other stream, so a token can't leave the phone
/// before the certificate was checked.
///
/// # Errors
/// [`HubClientError::Refused`] when the computer removed this phone,
/// [`HubClientError::Unreachable`] when the connection ended any other way.
pub fn greet(
    stream: &mut HubStream,
    token: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    handshake_for(stream, token, request)
}

/// [`greet`] for this crate, whose tests greet a stream in memory.
pub(crate) fn handshake_for<S: Read + Write>(
    stream: &mut S,
    token: &str,
    request: HubRequest,
) -> Result<HubHelloAck, HubClientError> {
    // The phone's greeting: a computer that removed this phone may say so
    // (`take_back_grant` acts on it).
    send_greeting(stream, hello::encode_phone_hello_for(token, request))
}

fn send_greeting(
    stream: &mut (impl Read + Write),
    framed: Result<Vec<u8>, FrameError>,
) -> Result<HubHelloAck, HubClientError> {
    write_greeting(stream, framed)?;
    Ok(hello::read_ack(stream)?)
}

/// A background sender can release the mutation guard before awaiting the answer.
pub(crate) fn write_greeting(
    stream: &mut impl Write,
    framed: Result<Vec<u8>, FrameError>,
) -> Result<(), HubClientError> {
    let framed = framed.map_err(|error| HubClientError::Protocol(error.to_string()))?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        // 여기서의 쓰기 실패는 대개 상대가 이미 끊은 것이다. TLS 는 섰는데
        // 인사에서 끊긴다면 등록되지 않은 기기라는 뜻이 아니라 — 허브는 인사를
        // *읽고* 나서 끊는다 — 네트워크가 사라진 것이다.
        .map_err(|error| HubClientError::Unreachable(error.to_string()))
}

/// 목록 한 덩이.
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

/// 붙어서 목록을 받아 오는 것 전부.
///
/// 인터넷 릴레이가 없는 옛 페어링은 연결하지 않는다. 사설 주소를 먼저 만지는
/// 것만으로 iOS Local Network 권한이 필요해지고, 제품의 연결 모델도 네트워크
/// 변경에 다시 묶이기 때문이다.
pub fn fetch_catalog(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
) -> Result<(HubHelloAck, HubCatalog), HubClientError> {
    fetch_catalog_with(relay, pinned_fingerprint, token, Request::Whole)
}

pub(crate) fn fetch_catalog_with(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: Request<'_>,
) -> Result<(HubHelloAck, HubCatalog), HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let ack = match request {
        Request::Whole => handshake_for(&mut tls, token, HubRequest::Catalog)?,
        Request::Changes(mark) => send_greeting(&mut tls, hello::encode_list_changes(token, mark))?,
    };
    let catalog = read_catalog(&mut tls)?;
    Ok((ack, catalog))
}

/// Fetches the whole catalog with the entire dial, handshake, and read bounded
/// by `budget` (used by iOS background wakes so the completion handler always
/// runs before the OS deadline).
#[cfg(any(target_os = "ios", test))]
pub(crate) fn fetch_catalog_within(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    budget: Duration,
) -> Result<(HubHelloAck, HubCatalog), HubClientError> {
    let mut tls = dial_within(relay, pinned_fingerprint, budget)?;
    let ack = handshake_for(&mut tls, token, HubRequest::Catalog)?;
    let catalog = read_catalog(&mut tls)?;
    Ok((ack, catalog))
}

/// 세션 하나의 변경 목록을 묻는다.
///
/// 다른 hub request와 같은 모양이고 같은 이유다 — 한 번의 TLS 왕복, 한 번의
/// 악수, 그리고 노트북이 돌려주는 문서 하나. 다른 것은 읽는 문서의 종류뿐이다.
///
/// # Errors
/// 지문이 쓸 수 없거나, 붙지 못하거나, 노트북이 모르는 판을 돌려주면.
pub fn send_git_status(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::HubGitStatusResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::git_status::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// 파일 하나의 패치를 묻는다. [`send_git_status`] 와 같은 왕복, 다른 답 문서다.
///
/// 한 함수로 묶지 않는 이유는 답이 다른 봉투이기 때문이다 — 하나로 묶으면
/// 어느 문서를 읽을지 요청의 종류로 다시 갈라야 하고, 그 분기가 틀리면
/// 프레임이 어긋나 다음 읽기까지 조용히 깨진다.
pub fn send_file_diff(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::HubFileDiffResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::file_diff::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read or create a local folder on the hub computer.
pub fn send_folder_browser(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::folder_browser::HubFolderBrowserResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::folder_browser::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read or switch one session's provider account.
///
/// The same round trip as the others; a switch is a write, and its
/// `action_id` lets the desktop recognise a retry after a lost answer.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read. A desktop too old to know the question
/// closes after the greeting, which arrives here as a protocol error.
pub fn send_session_account(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::session_account::HubSessionAccountResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::session_account::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Read where an agent can go on with another provider, let it, or take a
/// waiting move back (#2857).
///
/// The same round trip as an account switch, with an answer document of its
/// own; a press's `action_id` lets the desktop recognise a retry.
///
/// # Errors
/// As for [`send_session_account`].
pub fn send_provider_move(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::provider_move::HubProviderMoveResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::provider_move::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Change one setting of an agent on the paired computer, such as muting its
/// notifications. The same round trip as the others; the setting carries its
/// value, so a retry sets the same value again.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read.
pub fn send_agent_setting(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_setting::HubAgentSettingResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::agent_setting::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Stop and remove an agent on the paired computer while preserving its
/// workspace and conversation history (`RemoveAgentV1`).
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read.
pub fn send_agent_remove(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_remove::HubAgentRemoveResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::agent_remove::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Raise an agent's read mark on the paired computer (`MarkAgentReadV1`,
/// #2056). A mark only rises, so a retry changes nothing.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read.
pub fn send_agent_read(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_read::HubAgentReadResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::agent_read::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Settle an agent's wait after a passing fault on the paired computer
/// (`SettleFaultV1`, #4529). It counts for that one wait, so a retry changes
/// nothing more.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read.
pub fn send_fault_choice(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::fault_choice::HubFaultChoiceResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::fault_choice::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// Dismiss an unfinished-agent notice for its current episode on the paired
/// computer (`DismissUnfinishedV1`, #4859). Repeating the same dismissal is
/// idempotent.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable, or it answers in a
/// version this build does not read.
pub fn send_dismiss_unfinished(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<dure_hub_protocol::agent_unfinished::HubDismissUnfinishedResult, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let _ack = handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::agent_unfinished::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// One notice's words from the computer that keeps them (`NoticeV1`), asked
/// by its exact id over the pinned link, with the relay's pairing, the TLS
/// handshake, the greeting and the answer all done by `deadline`: every read
/// and write waits only for what is left ([`TimedStream`]). A computer that
/// predates notices, or keeps none, closes the connection. Only looking up the
/// relay's name can run past it, as for every dial.
///
/// # Errors
/// When the pin is unusable, the computer is unreachable or out of time, or
/// it answers in a shape this build does not read.
pub fn read_notice(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    notice: &str,
    deadline: Instant,
) -> Result<dure_hub_protocol::notice::HubNoticeAnswer, HubClientError> {
    let mut tls = dial_within(relay, pinned_fingerprint, time_left(deadline)?)?;
    let request = HubRequest::NoticeV1 {
        notice: notice.to_string(),
    };
    handshake_for(&mut tls, token, request)?;
    dure_hub_protocol::notice::read(&mut tls)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

/// What is left until `deadline`, or the error that says it passed.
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
///
/// `redemption_id` names this redemption, so asking again after a lost answer
/// gets the same token instead of registering a second device.
///
/// # Errors
/// [`HubClientError::OfferSpent`] when the computer does not take the code. An
/// answer lost after it did is [`HubClientError::Unreachable`]: asking again
/// is then the right thing to do.
pub fn redeem_offer(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    secret: &str,
    redemption_id: RedemptionId,
    device_label: String,
    known_as: Option<KnownAs>,
    public_key: Option<dure_hub_protocol::server_key::ServerKey>,
) -> Result<String, HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let request = HubRequest::RedeemOfferV1 {
        redemption_id,
        device_label,
        known_as,
        public_key,
    };
    handshake_for(&mut tls, secret, request).map_err(|error| match error {
        // A clean close, which only the computer can send.
        HubClientError::Refused => HubClientError::OfferSpent,
        other => other,
    })?;
    redemption::read(&mut tls).map_err(|error| match error {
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
    dial_tls(relay, &entry.fingerprint)
}

/// A pinned TLS session with the computer `relay` names, before any greeting.
/// Each read and write on it has [`REQUEST_TIMEOUT`].
///
/// # Errors
/// When the pin is unusable, the pairing has no relay, the relay or the
/// computer can't be reached, or what answered is not the pinned computer.
pub fn dial_tls(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
) -> Result<HubStream, HubClientError> {
    dial_within(relay, pinned_fingerprint, OPEN_BUDGET).map(dure_hub_client::opened)
}

/// [`dial_tls`] with everything on the session done within `budget`. The pin
/// and the relay are checked before a socket is opened.
pub(crate) fn dial_within(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    budget: Duration,
) -> Result<TimedStream, HubClientError> {
    let pin = HubPin::new(pinned_fingerprint)?;
    let (relay_endpoint, server_id) = relay.ok_or(HubClientError::RelayRequired)?;
    let transport = dure_hub_client::dial_relay(relay_endpoint, server_id, budget).map_err(
        |error| match error {
            // Whatever answered in the relay's place, nothing reached the
            // computer: a queued prompt waits for the next try.
            dure_hub_client::HubClientError::Protocol(detail) => {
                HubClientError::Unreachable(detail)
            }
            error => error.into(),
        },
    )?;
    Ok(dure_hub_client::attach_tls(transport, &pin)?)
}

fn gateway_hello(
    stream: &mut (impl Read + Write),
    token: &str,
    writable: bool,
    box_id: &str,
    attach_outcome: bool,
) -> Result<bool, HubClientError> {
    let ack = handshake_for(
        stream,
        token,
        HubRequest::Attach {
            writable,
            box_id: box_id.to_string(),
            attach_outcome,
        },
    )?;
    Ok(attach_outcome && ack.attach_outcome)
}

// After acknowledgement even a clean close is a lost connection. Only the
// greeting can say that this computer removed the phone.
fn read_outcome(reader: &mut impl Read) -> Result<(), HubClientError> {
    match Outcome::read(reader) {
        Ok(Outcome::Opened) => Ok(()),
        Ok(Outcome::Failed { code }) => Err(HubClientError::Attach(code)),
        Err(_) => Err(HubClientError::Attach(Failure::Unknown)),
    }
}

fn await_outcome(
    reader: &mut impl Read,
    interrupt: Arc<dyn TransportInterrupt>,
    budget: Duration,
) -> Result<(), HubClientError> {
    let watchdog = crate::relay::Watchdog::arm(interrupt, budget);
    let outcome = read_outcome(reader);
    if watchdog.fired() {
        return Err(HubClientError::Attach(Failure::Unknown));
    }
    outcome
}

pub fn resolve_session_successor(
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    box_id: &str,
    source: &hmux_client::SessionFence,
) -> Result<SessionResolution<crate::catalog::RemoteSession>, HubClientError> {
    let started = Instant::now();
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    gateway_hello(&mut tls, token, false, box_id, false)?;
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
    let (reader, writer, interrupt) = tls
        .split()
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
    relay: Option<(&str, &str)>,
    pinned_fingerprint: &str,
    token: &str,
    writable: bool,
    box_id: &str,
    waiting: impl FnOnce(Arc<dyn TransportInterrupt>),
) -> Result<(AttachedTransport, Arc<dyn TransportInterrupt>), HubClientError> {
    let mut tls = dial_tls(relay, pinned_fingerprint)?;
    let promised = gateway_hello(&mut tls, token, writable, box_id, true)?;
    let (reader, writer, interrupt) = tls
        .split()
        .map_err(|error| HubClientError::Unreachable(error.to_string()))?;
    let (mut reader, writer, interrupt) =
        crate::hub_transport::frame_halves(reader, writer, interrupt);
    let handle = Arc::clone(&interrupt) as Arc<dyn TransportInterrupt>;
    if promised {
        // Splitting removes the socket deadlines. Bound the whole frame, even
        // if it arrives a byte at a time, before starting the Hmux handshake.
        waiting(Arc::clone(&handle));
        await_outcome(&mut reader, Arc::clone(&handle), REQUEST_TIMEOUT)?;
    }
    Ok((
        AttachedTransport::relayed(Box::new(reader), Box::new(writer), interrupt),
        handle,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::hello::HUB_HELLO_VERSION;
    use std::io::Cursor;

    /// 읽을 것을 미리 넣어 두고, 쓴 것을 모아 두는 스트림.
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
    fn attach_outcome_only_follows_a_promise_and_never_consumes_terminal_data() {
        let old = hello::encode_ack("d", "p").unwrap();
        let framed = |body: &[u8]| dure_hub_protocol::frame::encode_bytes(body, 1024).unwrap();
        let new = framed(
            br#"{"hub_hello_version":2,"device_id":"d","device_label":"p","attach_outcome":true}"#,
        );
        let terminal = framed(br#"{"kind":"failed","code":"verify"}"#);
        let opened = framed(br#"{"kind":"opened","extra":true}"#);
        for (ask, prefix) in [
            (false, old.clone()),
            (true, old),
            (true, [new.clone(), opened].concat()),
        ] {
            let mut stream = Duplex::new([prefix, terminal.clone()].concat());
            if gateway_hello(&mut stream, "t", false, "b", ask).unwrap() {
                read_outcome(&mut stream).unwrap();
            }
            let mut remaining = Vec::new();
            stream.read_to_end(&mut remaining).unwrap();
            assert_eq!(remaining, terminal);
            let flag = if ask { r#","attach_outcome":true"# } else { "" };
            let greeting = format!(
                r#"{{"hub_hello_version":2,"token":"t","request":{{"kind":"attach","writable":false,"box_id":"b"{flag}}},"removal_notice":true,"tells_held_hosts":true,"sends_server_key":true}}"#
            );
            assert_eq!(stream.written, framed(greeting.as_bytes()));
        }
    }

    #[test]
    fn attach_outcome_deadline_interrupts_a_silent_peer_as_a_loss() {
        use std::net::{Shutdown, TcpListener, TcpStream};
        struct Stop(TcpStream);
        impl TransportInterrupt for Stop {
            fn interrupt(&self) {
                let _ = self.0.shutdown(Shutdown::Both);
            }
        }
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(20));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _silent = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut phone, _) = listener.accept().unwrap();
        phone
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let stop = Arc::new(Stop(phone.try_clone().unwrap()));
        let error = await_outcome(&mut phone, stop, Duration::ZERO).unwrap_err();
        assert!(matches!(error, HubClientError::Attach(Failure::Unknown)));
        assert_eq!(phone.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn attach_outcome_after_ack_never_signals_removal() {
        use dure_hub_protocol::frame::encode_bytes;
        for (body, code) in [
            (
                encode_bytes(br#"{"kind":"failed","code":"verify"}"#, 1024).unwrap(),
                "verify",
            ),
            (
                encode_bytes(br#"{"kind":"failed","code":"future","extra":42}"#, 1024).unwrap(),
                "unknown",
            ),
            (Vec::new(), "unknown"),
            (u32::MAX.to_be_bytes().to_vec(), "unknown"),
        ] {
            let error = read_outcome(&mut body.as_slice()).unwrap_err();
            assert_eq!(error.code(), "hub_attach_failed");
            assert_eq!(error.to_string(), code);
        }
    }

    /// The codes the phone's screens branch on, for everything the shared client
    /// can say. Nothing it says may cost a pairing (`hub_refused`): that is
    /// only the computer's answer to the phone's own greeting.
    #[test]
    fn every_way_a_dial_can_fail_keeps_its_phone_code() {
        use dure_hub_client::HubClientError as Shared;
        for (shared, code) in [
            (Shared::UnusablePin, "hub_unusable_pin"),
            (Shared::Unreachable("down".into()), "hub_unreachable"),
            (Shared::NotThisHub("other".into()), "hub_not_this_machine"),
            (Shared::Protocol("broken".into()), "hub_protocol"),
            (
                Shared::Relay(RelayUnavailable::Offline),
                "hub_computer_offline",
            ),
            (Shared::Relay(RelayUnavailable::Timeout), "hub_protocol"),
            (Shared::Relay(RelayUnavailable::Busy), "hub_protocol"),
            (Shared::Relay(RelayUnavailable::Unknown), "hub_protocol"),
            (Shared::ConnectionLost, "hub_unreachable"),
            (Shared::Silent, "hub_unreachable"),
            (Shared::NotSigned("no".into()), "hub_unreachable"),
            (Shared::Refused(Vec::new()), "hub_unreachable"),
        ] {
            let error = HubClientError::from(shared);
            assert_eq!(error.code(), code, "{error:?}");
        }
    }

    /// A hotel's sign-in page, say. The queue keeps a prompt on this code, as
    /// nothing was sent (`NOT_SENT_CODES` in `mobile/src/chatQueue.ts`).
    #[test]
    fn an_answer_no_relay_gives_reads_as_unreachable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let endpoint = listener.local_addr().expect("bound").to_string();
        let other = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("the phone");
            stream
                .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
                .expect("answered");
            // Read to the end, so that closing does not reset the connection.
            let _ = stream.read_to_end(&mut Vec::new());
        });

        let pin = dure_hub_protocol::fingerprint::of_der(b"the laptop");
        let outcome = fetch_catalog(Some((&endpoint, "server-1")), &pin, "token-1");

        assert_eq!(
            outcome.expect_err("no relay answered").code(),
            "hub_unreachable"
        );
        other.join().expect("the other side ended");
    }

    #[test]
    fn fetching_refuses_an_unusable_pin_before_opening_a_socket() {
        // Without a relay either, the pin is what the phone names.
        let outcome = fetch_catalog(None, "not a fingerprint", "token-1");

        assert!(matches!(outcome, Err(HubClientError::UnusablePin)));
    }

    #[test]
    fn a_hub_without_an_internet_relay_is_refused_before_local_network_dial() {
        let pin = dure_hub_protocol::fingerprint::of_der(b"the laptop");
        let outcome = fetch_catalog(None, &pin, "token-1");

        assert_eq!(
            outcome.expect_err("relay is required").code(),
            "hub_relay_required"
        );
    }

    #[test]
    fn the_handshake_sends_the_token_the_hub_will_read() {
        let ack = hello::encode_ack("device-1", "내 폰").expect("ack");
        let mut stream = Duplex::new(ack);

        let received =
            handshake_for(&mut stream, "token-1", HubRequest::Catalog).expect("ack 를 읽는다");

        assert_eq!(received.device_id, "device-1");
        assert_eq!(received.hub_hello_version, HUB_HELLO_VERSION);
        // 보낸 바이트가 허브의 읽는 쪽에 그대로 먹혀야 한다.
        let sent = hello::read_hello(&mut stream.written.as_slice()).expect("허브가 읽는다");
        assert_eq!(sent.token, "token-1");
        // This phone drops only what a computer granted when it says the
        // phone was removed (`unpair::take_back_grant`), so it may be told.
        assert!(sent.removal_notice && sent.tells_held_hosts);
    }

    /// A hub that removed this phone closes cleanly before any answer and says
    /// no more. Read as a broken format, that close would send the person to
    /// look at the network.
    #[test]
    fn a_hub_that_closes_without_answering_reads_as_a_refusal() {
        let mut stream = Duplex::new(Vec::new());

        let outcome = handshake_for(&mut stream, "token-1", HubRequest::Catalog);

        assert!(
            matches!(outcome, Err(HubClientError::Refused)),
            "{outcome:?}"
        );
        assert_eq!(
            HubClientError::Refused.code(),
            "hub_refused",
            "화면이 분기하는 값"
        );
    }

    #[test]
    fn the_catalog_the_hub_wrote_is_the_catalog_the_phone_reads() {
        let sent = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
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
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let mut stream = Duplex::new(catalog::encode(&sent).expect("encodes"));

        let received = read_catalog(&mut stream).expect("목록을 읽는다");

        assert_eq!(received, sent);
    }

    /// A computer newer than this phone says what to do: update the phone. One
    /// older than it keeps the format error, since that update would not help.
    #[test]
    fn a_list_in_a_newer_format_asks_for_a_phone_update() {
        let listed = |hub_catalog_version| {
            let catalog = HubCatalog {
                boxes: Vec::new(),
                held_hosts: false,
                needs_server_key: false,
                direct_hosts: None,
                chat_sessions: Vec::new(),
                changes: None,
                hub_catalog_version,
                now_unix_ms: None,
                layout: None,
                push_registration: None,
                sessions: Vec::new(),
                unreachable: Vec::new(),
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                folder_questions: Vec::new(),
                server_folder_questions: Vec::new(),
                folder_answer: false,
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
