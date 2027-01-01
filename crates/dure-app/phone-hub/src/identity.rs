//! 허브가 자신을 증명하는 것과, 폰이 자신을 증명하는 것.
//!
//! A phone reaches the hub through the relay, not over SSH, so the hub carries
//! the two things sshd gave: that the phone reached the **right machine**, and
//! that what reached it is an **allowed device**.
//!
//! - 기계의 증명: 자체 서명 인증서. 페어링 때 그 지문을 폰이 고정하고, 이후
//!   지문이 다르면 붙지 않는다. 인증서 기관이 없으므로 신뢰의 출발점은 책상에서
//!   QR 을 스캔한 그 순간 하나뿐이다 — SSH 호스트 키를 고정하는 것과 같은 모양이고,
//!   폰은 이미 그 방식을 쓰고 있다.
//! - 기기의 증명: 기기마다 다른 토큰. 상수 시간으로 비교한다.
//!
//! # 인증서를 왜 만들어 두고 재사용하나
//!
//! 앱을 켤 때마다 새로 만들면 지문이 매번 바뀌고, 폰이 고정해 둔 값과 어긋나
//! 페어링이 켤 때마다 깨진다. 그래서 한 번 만들어 앱 데이터 디렉터리에 두고
//! 재사용한다 — 그 파일이 이 기계의 신원이다.
//!
//! # 토큰을 왜 기기마다 두나
//!
//! 하나를 공유하면 기기 하나를 취소할 때 나머지가 함께 죽는다. `hmux pair
//! revoke` 가 서버별로 키를 지우는 것과 같은 이유다.

use crate::push::{AlertRoute, AlertState, PushApi};
use base64::Engine as _;
use dure_hub_protocol::held_hosts::HeldHost;
use dure_hub_protocol::push::PushSubscription;
use dure_hub_protocol::redemption::KnownAs;
use dure_hub_protocol::server_key::ServerKey;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq as _;

/// 인증서와 그 개인키. 파일에서 읽거나 새로 만든다.
pub struct HubCertificate {
    /// DER. rustls 가 그대로 받는다.
    pub der: Vec<u8>,
    /// PKCS#8 DER.
    pub private_key_der: Vec<u8>,
}

/// 개인키를 찍지 않는다.
///
/// `#[derive(Debug)]` 였다면 이 구조체를 로그에 넣는 순간 개인키 바이트가
/// 함께 나간다 — 그 키를 가진 쪽은 이 기계인 척할 수 있고, 폰은 지문만 보고
/// 믿는다. 지문은 어차피 공개값이라 그것만 보여준다.
impl std::fmt::Debug for HubCertificate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HubCertificate")
            .field("fingerprint", &self.fingerprint())
            .field("private_key_der", &"<redacted>")
            .finish()
    }
}

impl HubCertificate {
    /// 폰이 고정하는 값. `SHA256:<base64>` — 이 저장소가 SSH 호스트 키 지문에
    /// 쓰는 것과 같은 표기라, 화면과 페이로드가 한 가지 모양만 다룬다.
    ///
    /// DER 전체를 해싱한다. 공개키만 해싱하는 방식(SPKI 고정)도 있지만, 그러면
    /// 같은 키로 다른 이름의 인증서를 만든 것을 같은 것으로 본다. 여기서는
    /// 인증서가 곧 이 기계이므로 구별하는 편이 맞다.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        fingerprint_of_der(&self.der)
    }
}

/// DER 한 덩이의 지문.
///
/// 계산은 [`dure_hub_protocol::fingerprint::of_der`] 하나가 소유한다. 폰은 붙을
/// 때마다 상대가 내민 인증서에서 같은 값을 다시 계산해 비교하므로, 두 계산이
/// 갈리면 QR 스캔은 되는데 접속만 안 되는 상태가 된다 — 그 화면은 "이 컴퓨터가
/// 아닙니다" 라고 말하고, 사용자는 네트워크를 의심하게 된다.
pub use dure_hub_protocol::fingerprint::of_der as fingerprint_of_der;

#[derive(Debug)]
pub enum IdentityError {
    Io(std::io::Error),
    /// 인증서를 만들지 못했다.
    Generate(String),
    /// 저장된 파일이 인증서가 아니다.
    Corrupt(&'static str),
    /// A file of an identity a host was given is gone. The host stops rather
    /// than become a new hub that no paired phone can pin.
    Missing(&'static str),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "Could not access the hub identity file: {error}"),
            Self::Generate(detail) => {
                write!(formatter, "Could not generate a certificate: {detail}")
            }
            Self::Corrupt(detail) => write!(
                formatter,
                "Could not read the saved hub identity: {detail}. Deleting the file regenerates it, but paired devices must be paired again with the new fingerprint"
            ),
            Self::Missing(file) => write!(
                formatter,
                "The hub identity is incomplete: {file} is missing. Paired phones reach this computer again once it is restored"
            ),
        }
    }
}

impl std::error::Error for IdentityError {}

impl From<std::io::Error> for IdentityError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// The certificate's file, in whichever directory holds the identity.
pub const CERTIFICATE_FILE: &str = "hub-certificate.der";

fn certificate_path(root: &Path) -> PathBuf {
    root.join(CERTIFICATE_FILE)
}

fn key_path(root: &Path) -> PathBuf {
    root.join("hub-certificate-key.der")
}

/// A name the relay finds this hub by: its file, and what is said when the
/// file holds no name. Each says which file it is, so nobody mends one by
/// deleting the other.
struct RelayName {
    file: &'static str,
    not_text: &'static str,
    empty: &'static str,
}

/// The name the relay finds this hub's phones by.
const SERVER_ID: RelayName = RelayName {
    file: "hub-server-id",
    not_text: "The saved server ID is not text",
    empty: "The saved server ID is empty",
};

/// The name the relay finds the team organizations this hub hosts by (team
/// contract D0, 9.1). It is never the phones' name, so an invite link hands
/// nobody the name the owner's phones use. It belongs to the home it was
/// made in: an identity moved from the app has none, and starting over takes
/// it away with the certificate, which every member's pin names anyway.
pub const TEAM_SERVER_ID_FILE: &str = "hub-team-server-id";

const TEAM_SERVER_ID: RelayName = RelayName {
    file: TEAM_SERVER_ID_FILE,
    not_text: "The saved team server ID (hub-team-server-id) is not text",
    empty: "The saved team server ID (hub-team-server-id) is empty",
};

/// 릴레이에서 이 기계를 찾는 이름.
///
/// # 왜 인증서 지문이 아닌가
///
/// 지문을 그대로 랑데부 주소로 쓰면 식별자가 하나로 줄어 깔끔해 보이지만,
/// 인증서를 회전하는 순간 주소가 같이 움직여서 페어링된 폰 전부가 길을 잃는다.
/// **신원과 주소는 다른 수명을 가진다.**
///
/// The identifier must be unguessable: knowing it lets a relay caller probe
/// whether this hub is online. The QR invitation discloses it to the recipient.
pub fn load_or_create_server_id(root: &Path) -> Result<String, IdentityError> {
    load_or_create_relay_name(root, &SERVER_ID)
}

/// The server ID of an identity a host was given. Unlike
/// [`load_or_create_server_id`], a missing file is an error, never a new name.
pub fn load_server_id(root: &Path) -> Result<String, IdentityError> {
    load_relay_name(root, &SERVER_ID)
}

/// The team organizations' name at the relay ([`TEAM_SERVER_ID_FILE`]):
/// made the first time it is asked for, and from then on the same.
pub fn load_or_create_team_server_id(root: &Path) -> Result<String, IdentityError> {
    load_or_create_relay_name(root, &TEAM_SERVER_ID)
}

/// The team organizations' name at the relay, once it was made. A missing
/// file is an error, never a new name.
pub fn load_team_server_id(root: &Path) -> Result<String, IdentityError> {
    load_relay_name(root, &TEAM_SERVER_ID)
}

fn load_or_create_relay_name(root: &Path, name: &RelayName) -> Result<String, IdentityError> {
    let path = root.join(name.file);
    if path.is_file() {
        return load_relay_name(root, name);
    }

    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        IdentityError::Generate(format!("Could not read random bytes: {error}"))
    })?;
    let server_id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, &server_id)?;
    Ok(server_id)
}

fn load_relay_name(root: &Path, name: &RelayName) -> Result<String, IdentityError> {
    let stored = read_identity_file(&root.join(name.file), name.file)?;
    let stored = String::from_utf8(stored)
        .map_err(|_| IdentityError::Corrupt(name.not_text))?
        .trim()
        .to_string();
    // 빈 파일은 "아직 없음" 이 아니라 **망가진 상태**다. 조용히 새로
    // 만들면 릴레이에 등록된 이름이 바뀌고, 폰들은 이유 없이 못 붙는다.
    if stored.is_empty() {
        return Err(IdentityError::Corrupt(name.empty));
    }
    Ok(stored)
}

/// The certificate of an identity a host was given. Unlike
/// [`load_or_create_certificate`], a missing file is an error, never a new
/// certificate.
pub fn load_certificate(root: &Path) -> Result<HubCertificate, IdentityError> {
    let der = read_identity_file(&certificate_path(root), CERTIFICATE_FILE)?;
    let private_key_der = read_identity_file(&key_path(root), "hub-certificate-key.der")?;
    if der.is_empty() || private_key_der.is_empty() {
        return Err(IdentityError::Corrupt("The file is empty"));
    }
    Ok(HubCertificate {
        der,
        private_key_der,
    })
}

fn read_identity_file(path: &Path, name: &'static str) -> Result<Vec<u8>, IdentityError> {
    std::fs::read(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => IdentityError::Missing(name),
        _ => IdentityError::Io(error),
    })
}

/// 이 기계의 인증서. 없으면 만들고, 있으면 그대로 쓴다.
///
/// 만들 때 개인키를 0600 으로 쓴다. 앱 데이터 디렉터리는 보통 사용자만 읽을 수
/// 있지만, 그 가정에 기대지 않고 직접 좁힌다 — 이 키를 가진 쪽은 이 기계인
/// 척할 수 있고, 폰은 지문만 보고 믿는다.
pub fn load_or_create_certificate(root: &Path) -> Result<HubCertificate, IdentityError> {
    let certificate = certificate_path(root);
    let key = key_path(root);
    if certificate.is_file() && key.is_file() {
        return load_certificate(root);
    }

    std::fs::create_dir_all(root)?;
    // 이름은 아무 이름이나 되지 않는다. 폰이 지문을 고정하므로 이름 검증은 하지
    // 않지만, rustls 가 인증서를 만들려면 SAN 이 하나는 있어야 한다.
    let mut params = rcgen::CertificateParams::new(vec!["hebbian-hub.local".to_string()])
        .map_err(|error| IdentityError::Generate(error.to_string()))?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Hebbian hub");

    let key_pair =
        rcgen::KeyPair::generate().map_err(|error| IdentityError::Generate(error.to_string()))?;
    let generated = params
        .self_signed(&key_pair)
        .map_err(|error| IdentityError::Generate(error.to_string()))?;

    let der = generated.der().to_vec();
    let private_key_der = key_pair.serialize_der();

    write_private(&key, &private_key_der)?;
    std::fs::write(&certificate, &der)?;
    Ok(HubCertificate {
        der,
        private_key_der,
    })
}

/// Writes a file only its owner can read, for the hub's private key: who has it
/// can pose as this hub. What an ended start left there, perhaps readable by
/// others, is replaced and not written into.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), IdentityError> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    dure_private_files::create_private_file(path)?.write_all(bytes)?;
    Ok(())
}

/// Only a key from redemption can be associated with the code's choices.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ServerKeySource {
    Redemption,
    Later,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerKeyFacts {
    /// One that a later version wrote reads as absent, never as `Redemption`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::attention::readable"
    )]
    pub source: Option<ServerKeySource>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_server_key: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    /// An absent flag identifies an older app once it connects with its token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends_server_key: Option<bool>,
}

impl ServerKeyFacts {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 페어링된 기기 하나가 이 허브에 자신을 증명하는 값.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceToken {
    /// 기기 id. 취소할 때 이것으로 고른다.
    pub device_id: String,
    /// 사람이 읽는 이름.
    pub label: String,
    /// base64url. 폰이 붙을 때 이 값을 보낸다.
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushSubscription>,
    /// How this device got its token, when that was by redeeming a one-time
    /// code (`pairing_codes.rs`). A build from before them drops it when it
    /// rewrites the list: the device then has no date, and is never taken for
    /// one nobody uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeemed: Option<Redeemed>,
    /// A digest of the secret and name of that redemption, so the same phone
    /// may repeat it after the hub started again (`pairing_codes.rs`). It
    /// opens nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redemption: Option<String>,
    /// Whether the push service took `push` from this computer over v1. A
    /// subscription is the phone's wish and is kept without it. A build from
    /// before it drops it when it rewrites the list: the service is asked
    /// again. False for a phone that spoke V2 (`push_api`), unless the
    /// computer registered it over v1 instead (`V1Fallback`): whether alerts
    /// reach a phone is [`DeviceToken::alert_route`]'s to say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub registered: bool,
    /// Whether the push service refused `push` over v1, as it refuses a
    /// computer it does not list: only then does Settings ask for a newer
    /// Dure on the phone. A service that did not answer is no refusal.
    /// Cleared when the service takes it or the phone sends another.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    /// How the phone registers its alerts here, once it spoke V2 (#660 S3).
    /// A build from before it drops it when it rewrites the list; until the
    /// phone's next sync the device is then a v1 one again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_api: Option<PushApi>,
    /// Who this phone said it is at the computer that drew its code, for a
    /// full Host's own hub (`redemption::KnownAs`, #2247), so that computer
    /// can remove it here too. It groups devices and opens nothing. A build
    /// from before it drops it when it rewrites the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_as: Option<KnownAs>,
    /// The Hosts this phone is paired with by itself, as it last said
    /// (`held_hosts.rs` in the protocol, #2247). A build from before it drops
    /// it when it rewrites the list: until the phone says it again, each of
    /// their alerts comes twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_hosts: Vec<HeldHost>,
    /// An older writer drops both fields. The computer must ask again,
    /// and the next key can only be a later submission. A kind of key from a
    /// later version reads as absent: an error would lock out every phone.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::attention::readable"
    )]
    pub server_key: Option<ServerKey>,
    #[serde(default, skip_serializing_if = "ServerKeyFacts::is_empty")]
    pub servers: ServerKeyFacts,
    /// When the phone was registered. Absent from one paired before Dure kept
    /// it, unless it redeemed a code (`redeemed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_at_ms: Option<u64>,
    /// Whether the phone has connected, for one whose code carried its token:
    /// that code may never have been read. One that redeemed a code keeps it in
    /// `redeemed`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connected: bool,
    /// When the person allowed this phone, in the app's main window, to answer
    /// for them (`may_answer.rs`). A build from before it drops it when it
    /// rewrites the list, and the person is asked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers_allowed_at_ms: Option<u64>,
    /// The person chose Don't allow there: they aren't asked again by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answers_declined: bool,
}

impl DeviceToken {
    /// Whether a phone has connected as this device.
    #[must_use]
    pub fn has_connected(&self) -> bool {
        self.redeemed
            .map_or(self.connected, |redeemed| redeemed.connected)
    }

    /// How an alert reaches this phone now, and with which subscription: over
    /// the API it registered with, once the service took it. None: nothing
    /// is sent to it.
    #[must_use]
    pub fn alert_route(&self) -> Option<(&PushSubscription, AlertRoute<'_>)> {
        let push = self.push.as_ref()?;
        match &self.push_api {
            None | Some(PushApi::V1Fallback { .. }) => {
                self.registered.then_some((push, AlertRoute::V1))
            }
            Some(PushApi::V2 {
                grant: Some(grant),
                registered: true,
            }) => Some((push, AlertRoute::V2(grant))),
            Some(PushApi::V2 { .. } | PushApi::Unknown(_)) => None,
        }
    }

    /// Where this phone's alerts go: the subscription the service took.
    #[must_use]
    pub fn alerted(&self) -> Option<&PushSubscription> {
        self.alert_route().map(|(subscription, _)| subscription)
    }

    /// Whether a v1 request for this phone may go to the service at
    /// `origin`: always for a phone that never spoke V2; for one registered
    /// over v1 instead of v2, only to the custom service that took it.
    #[must_use]
    pub fn v1_reaches(&self, origin: &str) -> bool {
        match &self.push_api {
            None => true,
            Some(PushApi::V1Fallback { origin: took }) => took == origin,
            Some(PushApi::V2 { .. } | PushApi::Unknown(_)) => false,
        }
    }

    /// What Settings says of this phone's alerts at `now` (Unix seconds),
    /// with the push service at `origin` in use (None: no service to use).
    /// None for a record this build cannot read.
    #[must_use]
    pub fn alert_state(&self, now: u64, origin: Option<&str>) -> Option<AlertState> {
        if matches!(self.push_api, Some(PushApi::Unknown(_))) {
            return None;
        }
        let Some(push) = &self.push else {
            return Some(AlertState::Off);
        };
        let preference = push.preference;
        Some(match &self.push_api {
            None if self.registered => AlertState::On {
                preference,
                renews_by: None,
            },
            None if self.refused => AlertState::UpdatePhone,
            // Not answered yet, or a field an older build dropped: the
            // phone's next sync asks again.
            None => AlertState::Paused,
            // Only while the service that took it over v1 is the one in use.
            Some(PushApi::V1Fallback { origin: took })
                if self.registered && origin == Some(took.as_str()) =>
            {
                AlertState::On {
                    preference,
                    renews_by: None,
                }
            }
            Some(PushApi::V2 {
                grant: Some(grant),
                registered: true,
            }) => match crate::push::grant_expires_at(grant) {
                Some(end) if end <= now => AlertState::Paused,
                renews_by => AlertState::On {
                    preference,
                    renews_by,
                },
            },
            Some(PushApi::V1Fallback { .. } | PushApi::V2 { .. }) => AlertState::Paused,
            Some(PushApi::Unknown(_)) => return None,
        })
    }

    /// Whether this computer may ask the service about this phone on its
    /// own. Never once the phone spoke V2: only the phone's sync registers
    /// it then (`push/record.rs`).
    #[must_use]
    pub fn asked_by_computer(&self) -> bool {
        matches!(self.push_api, None | Some(PushApi::V1Fallback { .. }))
    }
}

/// The pairing token and the redemption's digest stay out of logs.
impl std::fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceToken")
            .field("device_id", &self.device_id)
            .field("label", &self.label)
            .field("token", &"<redacted>")
            .field("push", &self.push)
            .field("redeemed", &self.redeemed)
            .field(
                "redemption",
                &self.redemption.as_ref().map(|_| "<redacted>"),
            )
            .field("registered", &self.registered)
            .field("refused", &self.refused)
            .field("push_api", &self.push_api)
            .field("known_as", &self.known_as)
            .field("held_hosts", &self.held_hosts)
            .finish()
    }
}

/// A phone that redeemed a one-time code.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Redeemed {
    /// When, in Unix milliseconds.
    pub at_ms: u64,
    /// Whether the phone has connected with its token since. Until then the
    /// answer that held the token may have been lost, and the code used up
    /// for nobody.
    pub connected: bool,
}

/// 새 기기 토큰. 32바이트 OS 난수.
///
/// 시드된 생성기를 쓰지 않는다 — fork 나 스냅샷이 사용자 공간 상태를 복제할 수
/// 있고, 같은 토큰이 두 기기에 나가면 취소가 무엇을 취소하는지 알 수 없게 된다.
pub fn mint_token(device_id: String, label: String) -> Result<DeviceToken, IdentityError> {
    Ok(DeviceToken {
        device_id,
        label,
        token: random_token()?,
        push: None,
        redeemed: None,
        redemption: None,
        registered: false,
        refused: false,
        push_api: None,
        known_as: None,
        held_hosts: Vec::new(),
        server_key: None,
        servers: ServerKeyFacts::default(),
        paired_at_ms: Some(super::devices::now_ms()),
        connected: false,
        answers_allowed_at_ms: None,
        answers_declined: false,
    })
}

/// 32 bytes of the operating system's randomness, as text.
pub(super) fn random_token() -> Result<String, IdentityError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        IdentityError::Generate(format!("Could not read random bytes: {error}"))
    })?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// 제시된 토큰이 등록된 기기 중 하나인지.
///
/// **상수 시간 비교**를 쓰는 이유: 보통의 `==` 는 첫 다른 바이트에서 멈추므로,
/// 붙었다 끊기는 시간을 재는 것만으로 토큰을 한 바이트씩 알아낼 수 있다. 이
/// 허브는 릴레이를 거쳐 누구에게나 열려 있고 공격자가 원하는 만큼 시도할 수 있다.
///
/// 길이가 다르면 즉시 실패하는 것은 상수 시간이 아니지만 문제되지 않는다 —
/// 토큰 길이는 비밀이 아니고 페이로드 형식에서 이미 드러난다.
#[must_use]
pub fn authenticate<'a>(presented: &str, devices: &'a [DeviceToken]) -> Option<&'a DeviceToken> {
    let presented = presented.as_bytes();
    let mut found = None;
    for device in devices {
        let known = device.token.as_bytes();
        if known.len() != presented.len() {
            continue;
        }
        // 찾은 뒤에도 순회를 멈추지 않는다. 일찍 빠져나가면 몇 번째 기기가
        // 맞았는지가 시간으로 드러나고, 그건 등록 순서에 대한 정보다.
        if known.ct_eq(presented).into() {
            found = Some(device);
        }
    }
    found
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The team organizations have a name at the relay of their own: made
    /// once, never the phones' name, and like it never made again over a
    /// file that is missing in a home or empty.
    #[test]
    fn the_team_name_at_the_relay_is_its_own_and_made_once() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            load_team_server_id(root.path()),
            Err(IdentityError::Missing(TEAM_SERVER_ID_FILE))
        ));

        let phones = load_or_create_server_id(root.path()).unwrap();
        let team = load_or_create_team_server_id(root.path()).unwrap();
        assert_ne!(team, phones);
        assert_eq!(load_or_create_team_server_id(root.path()).unwrap(), team);
        assert_eq!(load_team_server_id(root.path()).unwrap(), team);
        assert_eq!(load_server_id(root.path()).unwrap(), phones);

        std::fs::write(root.path().join(TEAM_SERVER_ID_FILE), "").unwrap();
        let broken = load_or_create_team_server_id(root.path()).unwrap_err();
        assert!(matches!(broken, IdentityError::Corrupt(_)), "{broken}");
        assert!(broken.to_string().contains(TEAM_SERVER_ID_FILE), "{broken}");
        let kept = std::fs::read(root.path().join(TEAM_SERVER_ID_FILE)).unwrap();
        assert!(kept.is_empty(), "a broken name was replaced");
        assert_eq!(load_server_id(root.path()).unwrap(), phones);
    }

    #[test]
    fn an_identity_a_host_was_given_is_never_minted_again() {
        let root = tempfile::tempdir().unwrap();

        assert!(matches!(
            load_certificate(root.path()),
            Err(IdentityError::Missing("hub-certificate.der"))
        ));
        assert!(matches!(
            load_server_id(root.path()),
            Err(IdentityError::Missing("hub-server-id"))
        ));
        assert!(
            std::fs::read_dir(root.path()).unwrap().next().is_none(),
            "a load wrote something"
        );

        let created = load_or_create_certificate(root.path()).unwrap();
        let server_id = load_or_create_server_id(root.path()).unwrap();
        assert_eq!(load_certificate(root.path()).unwrap().der, created.der);
        assert_eq!(load_server_id(root.path()).unwrap(), server_id);

        std::fs::remove_file(root.path().join("hub-certificate-key.der")).unwrap();
        assert!(matches!(
            load_certificate(root.path()),
            Err(IdentityError::Missing("hub-certificate-key.der"))
        ));
    }

    #[test]
    fn a_certificate_is_created_once_and_reused() {
        let root = tempfile::tempdir().unwrap();

        let first = load_or_create_certificate(root.path()).expect("first run creates one");
        let second = load_or_create_certificate(root.path()).expect("second run reuses it");

        // 켤 때마다 새로 만들면 지문이 바뀌고, 폰이 고정해 둔 값과 어긋나
        // 페어링이 켤 때마다 깨진다.
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.der, second.der);
    }

    #[test]
    fn the_fingerprint_is_the_shape_the_phone_already_pins() {
        let root = tempfile::tempdir().unwrap();
        let certificate = load_or_create_certificate(root.path()).unwrap();

        let fingerprint = certificate.fingerprint();

        assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
        // base64(32바이트) = 43자, 패딩 없음.
        assert_eq!(fingerprint.len(), "SHA256:".len() + 43, "{fingerprint}");
        assert_eq!(fingerprint, fingerprint_of_der(&certificate.der));
    }

    /// 다른 기계는 다른 지문이어야 한다 — 아니면 고정이 아무것도 구별하지 못한다.
    #[test]
    fn two_machines_do_not_share_a_fingerprint() {
        let one = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();

        let first = load_or_create_certificate(one.path()).unwrap();
        let second = load_or_create_certificate(other.path()).unwrap();

        assert_ne!(first.fingerprint(), second.fingerprint());
    }

    /// Who has the key can pose as this hub, and a phone trusts its
    /// fingerprint alone.
    #[test]
    fn the_private_key_opens_for_this_account_only_also_where_a_wider_one_lay() {
        let root = tempfile::tempdir().unwrap();
        let key = key_path(root.path());
        load_or_create_certificate(root.path()).unwrap();
        assert!(opens_for_this_account_only(&key));

        // A start that ended between its two files.
        let_others_read(&key);
        assert!(!opens_for_this_account_only(&key));
        std::fs::remove_file(certificate_path(root.path())).unwrap();
        load_or_create_certificate(root.path()).unwrap();
        assert!(opens_for_this_account_only(&key));
    }

    pub(crate) fn opens_for_this_account_only(path: &Path) -> bool {
        dure_private_files::Entry::at(path).unwrap().owner_only()
    }

    pub(crate) fn let_others_read(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        {
            // Everyone, by the number that is the same in every language.
            let granted = std::process::Command::new("icacls")
                .arg(path)
                .args(["/grant", "*S-1-1-0:R"])
                .output()
                .unwrap();
            assert!(granted.status.success());
        }
    }

    /// Reject incomplete stored identity files as corrupt.
    #[test]
    fn an_empty_stored_certificate_is_named_rather_than_used() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path()).unwrap();
        std::fs::write(certificate_path(root.path()), b"").unwrap();
        std::fs::write(key_path(root.path()), b"").unwrap();

        let error = load_or_create_certificate(root.path()).unwrap_err();

        assert!(matches!(error, IdentityError::Corrupt(_)));
    }

    #[test]
    fn a_minted_token_is_unpredictable_and_unique() {
        let first = mint_token("a".into(), "폰".into()).unwrap();
        let second = mint_token("b".into(), "태블릿".into()).unwrap();

        assert_ne!(first.token, second.token);
        // base64url(32바이트) = 43자.
        assert_eq!(first.token.len(), 43, "{}", first.token);
    }

    #[test]
    fn the_right_token_names_the_device_that_holds_it() {
        let phone = mint_token("phone".into(), "폰".into()).unwrap();
        let tablet = mint_token("tablet".into(), "태블릿".into()).unwrap();
        let devices = vec![phone.clone(), tablet.clone()];

        assert_eq!(
            authenticate(&phone.token, &devices).map(|d| d.device_id.as_str()),
            Some("phone")
        );
        assert_eq!(
            authenticate(&tablet.token, &devices).map(|d| d.device_id.as_str()),
            Some("tablet")
        );
    }

    #[test]
    fn a_wrong_token_authenticates_nothing() {
        let phone = mint_token("phone".into(), "폰".into()).unwrap();
        let devices = vec![phone.clone()];

        for wrong in [
            "",
            "short",
            // 한 글자만 다른 값. 상수 시간 비교가 실제로 비교하는지 본다.
            &format!("{}x", &phone.token[..phone.token.len() - 1]),
            &"A".repeat(43),
        ] {
            assert!(authenticate(wrong, &devices).is_none(), "{wrong:?}");
        }
    }

    /// 기기를 지우면 그 토큰이 죽고, 나머지는 살아 있어야 한다. 하나를 공유하면
    /// 기기 하나를 취소할 때 나머지가 함께 죽는다.
    #[test]
    fn revoking_one_device_leaves_the_others_working() {
        let phone = mint_token("phone".into(), "폰".into()).unwrap();
        let tablet = mint_token("tablet".into(), "태블릿".into()).unwrap();

        let remaining = vec![tablet.clone()];

        assert!(authenticate(&phone.token, &remaining).is_none());
        assert!(authenticate(&tablet.token, &remaining).is_some());
    }

    #[test]
    fn no_device_means_nothing_authenticates() {
        let phone = mint_token("phone".into(), "폰".into()).unwrap();
        assert!(authenticate(&phone.token, &[]).is_none());
    }
}
