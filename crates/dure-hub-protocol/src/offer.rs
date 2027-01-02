//! 책상에서 폰에게 건네는 것 — QR 이 나르는 문서.
//!
//! # 왜 `hmux-pair:` 가 아닌가
//!
//! 이름이 비슷하다고 같은 것이 아니다. `hmux-pair:1` 은 SSH 서버의 주소와
//! 호스트 키를, `hmux-pair:2` 는 그것을 코드로 봉한 것을 담는다 — 둘 다 sshd 가
//! 저쪽에 있다는 것을 전제한다. 여기에는 sshd 가 없다. 폰은 앱이 띄운 TLS
//! 리스너에 붙고, 신뢰의 출발점은 호스트 키가 아니라 인증서 지문이다.
//!
//! 게다가 `hmux-client::offline_pairing` 의 주석은 `hmux-pair:3` 을 **그 방식의
//! 다음 매개변수 집합**을 위해 이미 예약해 두었다. 거기에 다른 전송을 끼워
//! 넣으면 판 번호가 두 가지를 뜻하게 된다.
//!
//! 그래서 다른 이름공간이다: `dure-hub:1`. 폰은 접두만 보고 어느 길로 갈지
//! 정할 수 있다.
//!
//! # 왜 base64(JSON) 한 덩이인가
//!
//! 지문은 `SHA256:<표준 base64>` 라 `+` 와 `/` 를 담는다. 질의 문자열에 그대로
//! 넣으면 `+` 를 공백으로 읽는 파서가 있고, 그때 폰은 **형식은 맞고 값이 틀린**
//! 지문을 고정한다 — 붙지 않는 것으로 끝나면 다행이고, 파서가 관대하면 아무
//! 기계나 받아들이는 쪽으로 틀어진다. 한 덩이로 감싸면 그 부류가 통째로 사라진다.
//!
//! 나중에 항목이 늘어나는 것도 값싸진다. 릴레이 전송이 더할
//! `relay_endpoint`/`server_id` 가 그 경우인데, 그것은 **판을 올린다**
//! (`dure-hub:2`) — 옛 폰은 모르는 필드를 무시할 수 있지만 릴레이로 갈 줄은
//! 모르고, 무시한 채 붙어서 실패하면 "QR 이 잘못됐다" 로 읽힌다. 직접 서버
//! 초대를 더한 `dure-hub:3`도 같은 이유로 판을 올린다. 설계는
//! `crates/dure-relay/src/lib.rs`.
//!
//! # What the code lets the phone do
//!
//! Up to `dure-hub:3` the code holds the phone's device token itself, so
//! whoever reads the code holds a credential that never expires. A
//! `dure-hub:4` code holds a secret instead: good for one phone, for a few
//! minutes, and only to ask for a token (`redemption.rs`). [`OfferGrant`] is
//! that difference, and each scheme carries exactly one kind.
//!
//! # A full Host's own hub
//!
//! A `dure-hub:5` code is drawn by a full Host's own hub, the one its Dure
//! backend runs (#2247), and shown by the computer that reached that Host
//! over SSH. Beside a one-time secret it names the account the hub runs as,
//! as that computer checked it ([`HostPairing`]): the phone tells that
//! account's rows from another machine's by it, and never by what a hub says
//! of itself. Later fields go under a higher [`HostPairing::field_version`],
//! never a `dure-hub:6`: a reader keeps what it knows and ignores the rest.

use crate::frame::FrameError;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

// 지문의 모양과 계산은 [`crate::fingerprint`] 하나가 소유한다. 여기서 다시
// 정의하면 QR 을 검사하는 규칙과 붙을 때 비교하는 규칙이 갈릴 수 있고, 그 둘이
// 갈리면 스캔은 되는데 접속만 안 되는 상태가 된다.
pub use crate::fingerprint::is_fingerprint;

/// A full Host's own hub's code (#2247): a one-use secret and the account the
/// hub runs as ([`HostPairing`]). The scheme rose so that a phone that cannot
/// tell that account's rows from another machine's says the app needs an
/// update, rather than pairing and listing them twice.
pub const PAIRING_SCHEME_V5: &str = "dure-hub:5";

/// The fields of a `dure-hub:5` code this build writes and reads
/// ([`HostPairing::field_version`]).
pub const HOST_PAIRING_FIELDS: u16 = 1;

/// The most host keys a code names for one machine.
const MOST_HOST_KEYS: usize = 16;

/// The longest account name a code carries, in bytes.
pub(crate) const LONGEST_USER: usize = 256;

/// A code with a one-use secret ([`OfferGrant::Secret`]). The scheme rose so
/// that a phone that cannot redeem says the app needs an update. Under an
/// older scheme it would miss its token and call the code unreadable.
pub const PAIRING_SCHEME_V4: &str = "dure-hub:4";

/// The last scheme whose code holds a device token ([`OfferGrant::Token`]).
///
/// 직접 서버 페어링 초대를 나르기 시작하면서 올렸다. 옛 폰이 필드를 무시하면
/// 노트북이 꺼진 뒤 원격 서버까지 함께 끊기므로, 판을 올려 업데이트를 요구한다.
pub const PAIRING_SCHEME_V3: &str = "dure-hub:3";

/// 직접 SSH/Tailscale 페어링 초대를 싣기 전 판. **읽기만 한다.**
pub const PAIRING_SCHEME_V2: &str = "dure-hub:2";

/// 릴레이 이전의 판. **읽기만 한다.**
///
/// 새 폰이 옛 노트북의 QR 을 스캔하는 것은 정상적인 상황이다 — 업데이트 순서를
/// 사용자가 고르지 않는다. 그 QR 에는 릴레이 주소가 없으므로 직결만 가능하고,
/// 화면이 그렇게 말하면 된다.
pub const PAIRING_SCHEME_V1: &str = "dure-hub:1";

/// 판을 뺀 이름. **흐름을 고르는 것은 이쪽이다.**
///
/// 판까지 붙여서 고르면, 릴레이 전송이 더할 `dure-hub:2` QR 을 옛 앱이 "이 앱의
/// 페어링 코드가 아닙니다" 로 읽는다 — 사용자는 QR 이 잘못된 줄 알고 다시
/// 만들러 간다. 정작 필요한 문장은 "앱이 낡았습니다" 다. `hmux-pair:` 를
/// 따로 알아보는 이유와 같은 이유이고, 같은 종류의 오진이다.
pub const PAIRING_NAMESPACE: &str = "dure-hub:";

/// SSH 쪽 페어링 코드의 접두. 사람이 잘못된 QR 을 스캔하는 것은 흔하고, 그때
/// "형식이 틀렸다" 보다 "그건 다른 페어링입니다" 가 쓸모 있다.
const SSH_PAIRING_PREFIX: &str = "hmux-pair:";

/// What a code gives the phone that reads it. One field of the code, `token`
/// or `secret`, named after the variant.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OfferGrant {
    /// This phone's device token, minted when the code was drawn. Codes up to
    /// [`PAIRING_SCHEME_V3`].
    Token(String),
    /// A secret good for one redemption until it expires, and for nothing
    /// else ([`PAIRING_SCHEME_V4`]). The hub judges both: the phone's clock
    /// may differ, and only the hub knows whether the code was used.
    Secret(String),
}

impl OfferGrant {
    /// The scheme a code with this grant is written in.
    fn scheme(&self) -> &'static str {
        match self {
            Self::Token(_) => PAIRING_SCHEME_V3,
            Self::Secret(_) => PAIRING_SCHEME_V4,
        }
    }

    fn value(&self) -> &str {
        match self {
            Self::Token(value) | Self::Secret(value) => value,
        }
    }
}

/// Names the kind and withholds the credential, for the reason
/// [`crate::hello::HubHello`] gives.
impl std::fmt::Debug for OfferGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Token(_) => "Token(<withheld>)",
            Self::Secret(_) => "Secret(<withheld>)",
        })
    }
}

/// 폰이 받아 가는 것 전부.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubOffer {
    /// 붙을 곳. `호스트:포트`.
    pub endpoint: String,
    /// 고정할 인증서 지문. 이 값이 이 페이로드의 요점이다 — 나머지는 없어도
    /// 다시 물어볼 수 있지만, 이것이 틀리면 폰은 엉뚱한 기계를 믿는다.
    pub fingerprint: String,
    /// What lets this phone in.
    #[serde(flatten)]
    pub grant: OfferGrant,
    /// 이 컴퓨터의 이름. 폰의 서버 목록에 이 이름으로 뜬다. 기기 이름이 아니다 —
    /// 기기 이름은 노트북 쪽 목록에 남는다.
    pub box_label: String,
    /// 릴레이의 주소. 같은 와이파이 밖에서 이 컴퓨터에 닿는 유일한 길이다.
    ///
    /// 없을 수 있다: 릴레이를 끈 노트북, 그리고 `dure-hub:1` QR. 없으면 폰은
    /// 직결만 시도하고, 화면이 "같은 네트워크에서만 연결됩니다" 를 말한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_endpoint: Option<String>,
    /// 릴레이에서 이 컴퓨터를 찾는 이름. [`Self::relay_endpoint`] 와 함께 온다.
    ///
    /// 인증서 지문이 아니다 — 지문을 주소로 쓰면 인증서를 회전하는 순간 이
    /// QR 로 페어링한 폰 전부가 길을 잃는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// 이 폰이 노트북과 무관하게 SSH/Tailscale 서버에 붙게 하는 기존 온라인 초대.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_pairing_payload: Option<String>,
    /// The computer takes this phone's public key at redemption.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_key_v1: bool,
    /// What only a full Host's own hub's code carries. Empty in a computer's.
    #[serde(flatten)]
    pub host: HostPairing,
}

impl HubOffer {
    /// The scheme this code is written in: a full Host's own hub's, by the
    /// account it names, or else its grant's.
    fn scheme(&self) -> &'static str {
        if self.host.machine.is_some() {
            PAIRING_SCHEME_V5
        } else {
            self.grant.scheme()
        }
    }
}

/// What a `dure-hub:5` code carries beyond a computer's code (#2247). A
/// computer's code never names an account; the other fields a later one may
/// carry too.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostPairing {
    /// The fields the code was written with ([`HOST_PAIRING_FIELDS`]). A later
    /// build adds fields under a higher number: a reader that knows fewer
    /// reads the fields it knows, and may tell the person that a newer app
    /// shows more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_version: Option<u16>,
    /// The account the hub runs as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<HostMachine>,
    /// The hub of the computer that drew the code, by its certificate
    /// fingerprint, when it has one: the phone names its own device there
    /// when it redeems the code (`redemption::KnownAs`), so that computer can
    /// remove it here too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn_by: Option<String>,
}

/// The account a full Host's hub runs as, as the computer that drew its code
/// reached it over SSH: the user it logged in as, and the host keys it
/// checked that machine against. Two rows are one account's when the user is
/// the same and a host key is shared. The hub never says this of itself.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostMachine {
    pub user: String,
    /// `SHA256:<base64>`, as OpenSSH prints them.
    pub host_key_fingerprints: Vec<String>,
}

impl HostMachine {
    /// Whether logging in as `user` at a machine whose pinned host key is
    /// `host_key_fingerprint` reaches this account: the same user, and one of
    /// its host keys. The phone's screen keeps the same rule
    /// (`mobile/src/hostAccounts.ts`); both read `testdata/host-accounts-v1.json`.
    #[must_use]
    pub fn is_reached_as(&self, user: &str, host_key_fingerprint: &str) -> bool {
        self.user == user
            && !host_key_fingerprint.is_empty()
            && self
                .host_key_fingerprints
                .iter()
                .any(|fingerprint| fingerprint == host_key_fingerprint)
    }

    /// Whether `other` names this account: the same user, and a host key they
    /// share.
    #[must_use]
    pub fn is_account_of(&self, other: &Self) -> bool {
        other
            .host_key_fingerprints
            .iter()
            .any(|key| self.is_reached_as(&other.user, key))
    }

    /// Why this account can't be told from another's, if it can't: it names
    /// no usable user, or no host key, or a key in another form than
    /// `SHA256:<base64>`. A code that names such an account is refused, and
    /// a catalog's box that does is left out (`catalog::HubBox`).
    #[must_use]
    pub fn flaw(&self) -> Option<&'static str> {
        if self.user.is_empty()
            || self.user.len() > LONGEST_USER
            || self.user.chars().any(char::is_control)
        {
            return Some("The account has no usable name");
        }
        if self.host_key_fingerprints.is_empty()
            || self.host_key_fingerprints.len() > MOST_HOST_KEYS
            || !self
                .host_key_fingerprints
                .iter()
                .all(|fingerprint| is_fingerprint(fingerprint))
        {
            return Some("The account's host keys are missing or not fingerprints");
        }
        None
    }
}

/// Leaves out the direct pairing invitation, which carries its own token.
impl std::fmt::Debug for HubOffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HubOffer")
            .field("endpoint", &self.endpoint)
            .field("fingerprint", &self.fingerprint)
            .field("grant", &self.grant)
            .field("box_label", &self.box_label)
            .field("host", &self.host)
            .finish()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum OfferError {
    /// The text is outside the hub pairing namespace.
    NotAnOffer,
    /// An SSH server pairing code belongs to a different flow.
    SshPairing,
    /// The code uses a newer scheme than this build can read.
    NewerVersion,
    Malformed(&'static str),
}

impl OfferError {
    /// Stable command error code for the phone's localized guidance.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotAnOffer => "hub_offer_not_an_offer",
            Self::SshPairing => "hub_offer_ssh_pairing",
            Self::NewerVersion => "hub_offer_newer_version",
            Self::Malformed(_) => "hub_offer_malformed",
        }
    }
}

impl std::fmt::Display for OfferError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnOffer => write!(
                formatter,
                "Expected a pairing code starting with {PAIRING_NAMESPACE}"
            ),
            Self::SshPairing => formatter.write_str("This pairing code is for an SSH server"),
            Self::NewerVersion => {
                formatter.write_str("This pairing code requires a newer version of Dure")
            }
            Self::Malformed(detail) => write!(formatter, "Unreadable pairing code: {detail}"),
        }
    }
}

impl std::error::Error for OfferError {}

impl From<FrameError> for OfferError {
    fn from(_: FrameError) -> Self {
        Self::Malformed("The payload is not valid JSON for this version")
    }
}

/// 폰에게 보여줄 문자열.
#[must_use]
pub fn encode(offer: &HubOffer) -> String {
    let body = serde_json::to_vec(offer).expect("HubOffer 는 언제나 직렬화된다");
    format!(
        "{}?o={}",
        offer.scheme(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
    )
}

/// 폰이 스캔한 것을 읽는다.
///
/// 읽은 뒤 값을 검사한다. 형식만 맞고 지문이 비어 있는 페이로드를 통과시키면
/// 폰은 아무것도 고정하지 않은 채 붙고, 그 상태에서는 아무 기계나 이 컴퓨터인
/// 척할 수 있다 — 페어링이 하는 일이 정확히 그것을 막는 것이다.
pub fn decode(text: &str) -> Result<HubOffer, OfferError> {
    let text = text.trim();
    if text.starts_with(SSH_PAIRING_PREFIX) {
        return Err(OfferError::SshPairing);
    }
    // Check the version separately so a cut-off code never suggests an update.
    let (scheme, rest) = text.split_at(text.find(['?', '/']).unwrap_or(text.len()));
    let version = scheme
        .strip_prefix(PAIRING_NAMESPACE)
        .ok_or(OfferError::NotAnOffer)?;
    if ![
        PAIRING_SCHEME_V5,
        PAIRING_SCHEME_V4,
        PAIRING_SCHEME_V3,
        PAIRING_SCHEME_V2,
        PAIRING_SCHEME_V1,
    ]
    .contains(&scheme)
    {
        return Err(if version.parse::<u64>().is_ok_and(|v| v > 5) {
            OfferError::NewerVersion
        } else {
            OfferError::Malformed("The code has an invalid version")
        });
    }
    let encoded = rest
        .strip_prefix("?o=")
        .ok_or(OfferError::Malformed("The code is missing its payload"))?;

    let body = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| OfferError::Malformed("The payload is not valid base64"))?;
    let offer: HubOffer = serde_json::from_slice(&body)
        .map_err(|_| OfferError::Malformed("The payload is not valid JSON for this version"))?;

    validate(&offer)?;
    let one_time = scheme == PAIRING_SCHEME_V4 || scheme == PAIRING_SCHEME_V5;
    // A one-time code that held a token would be a permanent credential in a
    // code the person was told expires.
    if one_time != matches!(offer.grant, OfferGrant::Secret(_)) {
        return Err(OfferError::Malformed(
            "The code's credential does not belong to its version",
        ));
    }
    // Phones reach a computer only through the relay, so a one-time code
    // without one could never be redeemed.
    if one_time && offer.relay_endpoint.is_none() {
        return Err(OfferError::Malformed("The code names no relay"));
    }
    if scheme == PAIRING_SCHEME_V5 {
        validate_host(&offer)?;
    } else if offer.host.machine.is_some() {
        // The phone would read a computer's rows as one account's.
        return Err(OfferError::Malformed(
            "Only a server's code names the account it runs as",
        ));
    }
    if scheme == PAIRING_SCHEME_V3 && offer.direct_pairing_payload.is_none() {
        return Err(OfferError::Malformed(
            "The direct server pairing invitation is missing",
        ));
    }
    Ok(offer)
}

/// 스캔한 것이 이 흐름의 QR 인지. 화면이 어느 길로 보낼지 정하는 데 쓴다.
///
/// 여기서 여는 것이 아니라 **어느 흐름인지만** 판별한다 — `hmux-pair:` 를
/// 스캔한 사람에게 이 흐름의 오류를 보여주면 QR 이 잘못된 것으로 읽힌다.
#[must_use]
pub fn is_hub_offer(text: &str) -> bool {
    text.trim().starts_with(PAIRING_NAMESPACE)
}

fn validate(offer: &HubOffer) -> Result<(), OfferError> {
    if split_endpoint(&offer.endpoint).is_none() {
        return Err(OfferError::Malformed(
            "The endpoint must be in host:port form",
        ));
    }
    if !is_fingerprint(&offer.fingerprint) {
        return Err(OfferError::Malformed(
            "The certificate fingerprint is missing or invalid",
        ));
    }
    if offer.grant.value().is_empty() {
        return Err(OfferError::Malformed("The code's credential is empty"));
    }
    // 릴레이 주소와 `server_id` 는 **둘 다 있거나 둘 다 없어야** 한다. 하나만
    // 있으면 폰은 릴레이로 갈 수 있다고 믿고 갈 곳이나 부를 이름 중 하나를
    // 모르는 상태가 된다 — 그 실패는 밖에 나가서야 드러난다.
    match (&offer.relay_endpoint, &offer.server_id) {
        (Some(endpoint), Some(server_id)) => {
            if split_endpoint(endpoint).is_none() {
                return Err(OfferError::Malformed(
                    "The relay endpoint must be in host:port form",
                ));
            }
            if server_id.is_empty() {
                return Err(OfferError::Malformed("The relay server ID is empty"));
            }
        }
        (None, None) => {}
        _ => {
            return Err(OfferError::Malformed(
                "The relay endpoint and server ID must be provided together",
            ));
        }
    }
    if let Some(payload) = &offer.direct_pairing_payload {
        if !payload.starts_with("hmux-pair:1?") {
            return Err(OfferError::Malformed(
                "The direct server invitation is not an online pairing code",
            ));
        }
    }
    Ok(())
}

/// What a full Host's own hub's code must carry beside the rest: the fields
/// it was written with, and the account it runs as. It carries no direct
/// server invitation: the phone reaches that Host through its hub.
fn validate_host(offer: &HubOffer) -> Result<(), OfferError> {
    let host = &offer.host;
    if host.field_version.is_none_or(|version| version == 0) {
        return Err(OfferError::Malformed("The code names no field version"));
    }
    let Some(machine) = &host.machine else {
        return Err(OfferError::Malformed("The code names no account"));
    };
    if let Some(flaw) = machine.flaw() {
        return Err(OfferError::Malformed(flaw));
    }
    if host
        .drawn_by
        .as_deref()
        .is_some_and(|computer| !is_fingerprint(computer))
    {
        return Err(OfferError::Malformed(
            "The code names its computer by no fingerprint",
        ));
    }
    if offer.direct_pairing_payload.is_some() {
        return Err(OfferError::Malformed(
            "A server's code carries no direct server invitation",
        ));
    }
    Ok(())
}

/// `호스트:포트` 를 가른다.
///
/// **폰의 다이얼러도 이 함수를 쓴다.** 두 벌로 두면 QR 이 받아들인 주소를
/// 다이얼러가 거부하거나(붙지 않는다) 그 반대가 되고, 어느 쪽이든 "스캔은
/// 됐는데 연결만 안 되는" 상태다. 이 크레이트가 존재하는 이유가 그것이다.
///
/// `rsplit_once`: 뒤에서 자른다. 앞에서 자르면 `[fe80::1]:47823` 이 첫 콜론에서
/// 갈리고, IPv6 주소가 통째로 거부된다.
#[must_use]
pub fn split_endpoint(endpoint: &str) -> Option<(&str, u16)> {
    let (host, port) = endpoint.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    Some((host, port.parse::<u16>().ok()?))
}

/// 대괄호를 벗긴 호스트.
///
/// 대괄호는 주소 표기이지 이름의 일부가 아니다. 짝이 맞을 때만 벗긴다 —
/// `trim` 으로 벗기면 `[fe80::1` 같은 잘린 값도 조용히 통과한다.
#[must_use]
pub fn bare_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> HubOffer {
        HubOffer {
            server_key_v1: false,
            endpoint: "192.168.0.12:47823".to_string(),
            // 손으로 만든 43자가 아니라 실제 계산 결과. 픽스처가 진짜 모양을
            // 쓰지 않으면 검사 규칙이 실제 값과 어긋나도 시험이 통과한다.
            fingerprint: crate::fingerprint::of_der(b"the laptop's certificate"),
            grant: OfferGrant::Token("token-1".to_string()),
            box_label: "노트북".to_string(),
            relay_endpoint: Some("relay.example:8787".to_string()),
            server_id: Some("server-1".to_string()),
            direct_pairing_payload: Some(
                "hmux-pair:1?a=192.168.0.12&p=47821&t=token&k=ssh-ed25519&f=fingerprint&e=1"
                    .to_string(),
            ),
            host: HostPairing::default(),
        }
    }

    /// A full Host's own hub's code, as the computer that reached it draws it.
    fn hosts() -> HubOffer {
        HubOffer {
            endpoint: "build.example:0".to_string(),
            fingerprint: crate::fingerprint::of_der(b"the host's certificate"),
            grant: OfferGrant::Secret("secret-1".to_string()),
            box_label: "Build box".to_string(),
            direct_pairing_payload: None,
            host: HostPairing {
                field_version: Some(HOST_PAIRING_FIELDS),
                machine: Some(HostMachine {
                    user: "dev".to_string(),
                    host_key_fingerprints: vec![crate::fingerprint::of_der(b"an ssh host key")],
                }),
                drawn_by: Some(offer().fingerprint),
            },
            ..offer()
        }
    }

    /// The same computer, drawing a one-time code.
    fn one_time() -> HubOffer {
        HubOffer {
            grant: OfferGrant::Secret("secret-1".to_string()),
            ..offer()
        }
    }

    /// A code in `scheme`, whatever its body says.
    fn code(scheme: &str, body: &serde_json::Value) -> String {
        let body = serde_json::to_vec(body).expect("a body");
        format!(
            "{scheme}?o={}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body)
        )
    }

    /// 릴레이를 끈 노트북. 직결 주소만 나른다.
    fn direct_only() -> HubOffer {
        HubOffer {
            relay_endpoint: None,
            server_id: None,
            ..offer()
        }
    }

    #[test]
    fn server_key_support_is_optional_on_the_same_code_version() {
        let mut wire = serde_json::to_value(one_time()).unwrap();
        assert!(wire.get("server_key_v1").is_none());
        wire["server_key_v1"] = true.into();
        wire["future"] = true.into();
        let heard = decode(&code(PAIRING_SCHEME_V4, &wire)).unwrap();
        assert_eq!(serde_json::to_value(&heard).unwrap()["server_key_v1"], true);
        assert_eq!(decode(&encode(&heard)).unwrap(), heard);
    }

    #[test]
    fn a_relayless_offer_round_trips_without_inventing_fields() {
        let encoded = encode(&direct_only());
        assert_eq!(decode(&encoded).expect("decodes"), direct_only());
        // 없는 것은 `null` 로도 나가지 않는다 — QR 은 작을수록 스캔이 쉽다.
        assert!(!encoded.contains("relay"), "{encoded}");
    }

    /// 새 폰이 옛 노트북의 QR 을 읽는 것은 정상 상황이다. 업데이트 순서를
    /// 사용자가 고르지 않는다.
    #[test]
    fn a_v1_payload_still_reads_with_no_relay() {
        let legacy = HubOffer {
            direct_pairing_payload: None,
            ..direct_only()
        };
        let v1 = code(
            PAIRING_SCHEME_V1,
            &serde_json::to_value(&legacy).expect("직렬화"),
        );

        let read = decode(&v1).expect("옛 판도 읽는다");

        assert_eq!(read.relay_endpoint, None);
        assert_eq!(read.endpoint, direct_only().endpoint);
    }

    #[test]
    fn a_v2_payload_still_reads_without_direct_pairing() {
        let legacy = HubOffer {
            direct_pairing_payload: None,
            ..offer()
        };
        let v2 = code(
            PAIRING_SCHEME_V2,
            &serde_json::to_value(&legacy).expect("직렬화"),
        );

        assert_eq!(decode(&v2).expect("v2도 읽는다"), legacy);
    }

    /// The grant decides the scheme, so a phone that cannot redeem never reads
    /// a one-time code as one it knows: it says the app needs an update.
    #[test]
    fn a_code_is_written_in_the_scheme_of_its_grant() {
        assert!(encode(&offer()).starts_with("dure-hub:3?o="));
        assert!(encode(&one_time()).starts_with("dure-hub:4?o="));
        assert_eq!(decode(&encode(&one_time())).expect("decodes"), one_time());
    }

    /// A full Host's own hub's code has a scheme of its own, so a phone that
    /// cannot tell its account's rows apart says the app needs an update. The
    /// bytes are what phones read for months: the account as a user and the
    /// fingerprints of its host keys, never the keys.
    #[test]
    fn a_hosts_code_is_written_in_its_own_scheme_with_its_account() {
        let encoded = encode(&hosts());
        assert!(encoded.starts_with("dure-hub:5?o="), "{encoded}");
        assert_eq!(decode(&encoded), Ok(hosts()));
        assert_eq!(
            serde_json::to_value(hosts()).expect("a value"),
            serde_json::json!({
                "endpoint": "build.example:0",
                "fingerprint": hosts().fingerprint,
                "secret": "secret-1",
                "box_label": "Build box",
                "relay_endpoint": "relay.example:8787",
                "server_id": "server-1",
                "field_version": 1,
                "machine": {
                    "user": "dev",
                    "host_key_fingerprints": [crate::fingerprint::of_der(b"an ssh host key")],
                },
                "drawn_by": offer().fingerprint,
            })
        );
        let undrawn = HubOffer {
            host: HostPairing {
                drawn_by: None,
                ..hosts().host
            },
            ..hosts()
        };
        assert_eq!(decode(&encode(&undrawn)), Ok(undrawn));
    }

    /// A later build adds fields under a higher field version, never a new
    /// scheme. This build reads such a code with what it knows, so the phone
    /// still pairs.
    #[test]
    fn a_hosts_code_from_a_later_build_still_reads() {
        let mut body = serde_json::to_value(hosts()).expect("a value");
        body["field_version"] = 7.into();
        body["a_later_field"] = serde_json::json!({ "kind": "a_later_kind" });
        body["machine"]["a_later_field"] = true.into();
        let later = HubOffer {
            host: HostPairing {
                field_version: Some(7),
                ..hosts().host
            },
            ..hosts()
        };
        assert_eq!(decode(&code(PAIRING_SCHEME_V5, &body)), Ok(later));
    }

    /// Without what tells its account apart, a server's code is no code: the
    /// phone could not tell its rows from another machine's. Nor does it
    /// hold what a computer's code may: a device token, or an invitation
    /// to the servers.
    #[test]
    fn a_hosts_code_without_its_account_is_refused() {
        let machine = || hosts().host.machine.expect("an account");
        let with_machine = |machine: HostMachine| HubOffer {
            host: HostPairing {
                machine: Some(machine),
                ..hosts().host
            },
            ..hosts()
        };
        let broken = [
            HubOffer {
                host: HostPairing {
                    field_version: None,
                    ..hosts().host
                },
                ..hosts()
            },
            HubOffer {
                host: HostPairing {
                    field_version: Some(0),
                    ..hosts().host
                },
                ..hosts()
            },
            HubOffer {
                host: HostPairing {
                    machine: None,
                    ..hosts().host
                },
                ..hosts()
            },
            with_machine(HostMachine {
                user: String::new(),
                ..machine()
            }),
            with_machine(HostMachine {
                user: "dev\nroot".to_string(),
                ..machine()
            }),
            with_machine(HostMachine {
                user: "d".repeat(LONGEST_USER + 1),
                ..machine()
            }),
            with_machine(HostMachine {
                host_key_fingerprints: Vec::new(),
                ..machine()
            }),
            with_machine(HostMachine {
                host_key_fingerprints: vec!["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5".to_string()],
                ..machine()
            }),
            with_machine(HostMachine {
                host_key_fingerprints: vec![crate::fingerprint::of_der(b"key"); MOST_HOST_KEYS + 1],
                ..machine()
            }),
            HubOffer {
                host: HostPairing {
                    drawn_by: Some("my laptop".to_string()),
                    ..hosts().host
                },
                ..hosts()
            },
            HubOffer {
                grant: OfferGrant::Token("token-1".to_string()),
                ..hosts()
            },
            HubOffer {
                relay_endpoint: None,
                server_id: None,
                ..hosts()
            },
            HubOffer {
                direct_pairing_payload: offer().direct_pairing_payload,
                ..hosts()
            },
        ];
        for broken in broken {
            let body = serde_json::to_value(&broken).expect("a value");
            assert!(
                matches!(
                    decode(&code(PAIRING_SCHEME_V5, &body)),
                    Err(OfferError::Malformed(_))
                ),
                "{broken:?}"
            );
        }
    }

    /// A computer's code that named an account would have the phone read the
    /// computer's rows as that account's. Its other fields a later computer's
    /// code may carry too, and this build reads such a code as before.
    #[test]
    fn a_computers_code_names_no_account() {
        for (scheme, computer) in [
            (PAIRING_SCHEME_V3, offer()),
            (PAIRING_SCHEME_V4, one_time()),
        ] {
            let mut body = serde_json::to_value(&computer).expect("a value");
            let mut named = body.clone();
            named["machine"] = serde_json::to_value(hosts().host.machine).expect("a value");
            assert!(
                matches!(decode(&code(scheme, &named)), Err(OfferError::Malformed(_))),
                "{scheme}"
            );
            body["field_version"] = 2.into();
            body["drawn_by"] = offer().fingerprint.into();
            body["a_later_field"] = 1.into();
            let later = HubOffer {
                host: HostPairing {
                    field_version: Some(2),
                    machine: None,
                    drawn_by: Some(offer().fingerprint),
                },
                ..computer
            };
            assert_eq!(decode(&code(scheme, &body)), Ok(later));
        }
    }

    #[test]
    fn two_accounts_are_one_by_the_same_user_and_a_shared_key() {
        let account = |user: &str, keys: &[&str]| HostMachine {
            user: user.into(),
            host_key_fingerprints: keys.iter().map(ToString::to_string).collect(),
        };
        let dev = account("dev", &["SHA256:a", "SHA256:b"]);
        assert!(dev.is_account_of(&account("dev", &["SHA256:c", "SHA256:b"])));
        assert!(!dev.is_account_of(&account("root", &["SHA256:a"])));
        assert!(!dev.is_account_of(&account("dev", &["SHA256:c"])));
        assert!(!dev.is_account_of(&account("dev", &[""])));
    }

    /// The one rule for which logins reach a Host's account, as the phone's
    /// screen reads it too.
    #[test]
    fn an_account_is_reached_as_its_user_at_one_of_its_keys() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Case {
            about: String,
            user: String,
            host_key_fingerprint: String,
            same: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Table {
            schema_version: u16,
            account: HostMachine,
            cases: Vec<Case>,
        }
        let table: Table =
            serde_json::from_str(include_str!("../testdata/host-accounts-v1.json")).unwrap();
        assert_eq!(table.schema_version, 1);
        for case in table.cases {
            assert_eq!(
                table
                    .account
                    .is_reached_as(&case.user, &case.host_key_fingerprint),
                case.same,
                "{}",
                case.about
            );
        }
    }

    /// The bytes phones in the field read. A code with a token keeps the
    /// `token` field of every phone already installed, and a one-time code
    /// names its secret apart from it.
    #[test]
    fn the_grant_is_one_named_field_of_the_code() {
        let mut body = serde_json::json!({
            "endpoint": "192.168.0.12:47823",
            "fingerprint": offer().fingerprint,
            "token": "token-1",
            "box_label": "노트북",
            "relay_endpoint": "relay.example:8787",
            "server_id": "server-1",
            "direct_pairing_payload": offer().direct_pairing_payload,
        });
        assert_eq!(serde_json::to_value(offer()).expect("a value"), body);
        assert_eq!(decode(&code("dure-hub:3", &body)), Ok(offer()));

        let fields = body.as_object_mut().expect("an object");
        fields.remove("token");
        fields.insert("secret".to_string(), "secret-1".into());
        assert_eq!(serde_json::to_value(one_time()).expect("a value"), body);
        assert_eq!(decode(&code("dure-hub:4", &body)), Ok(one_time()));
    }

    /// A one-time code with a device token in it would be a permanent
    /// credential on a screen that says it expires, and a secret in an older
    /// scheme would be sent as a token the hub does not know.
    #[test]
    fn a_credential_of_another_scheme_is_refused() {
        let token = serde_json::to_value(offer()).expect("a value");
        let secret = serde_json::to_value(one_time()).expect("a value");

        assert!(matches!(
            decode(&code("dure-hub:4", &token)),
            Err(OfferError::Malformed(_))
        ));
        for scheme in ["dure-hub:1", "dure-hub:2", "dure-hub:3"] {
            assert!(
                matches!(
                    decode(&code(scheme, &secret)),
                    Err(OfferError::Malformed(_))
                ),
                "{scheme}"
            );
        }
    }

    #[test]
    fn a_one_time_code_names_the_relay_it_is_redeemed_through() {
        let unreachable = HubOffer {
            grant: one_time().grant,
            ..direct_only()
        };
        assert_eq!(
            decode(&encode(&unreachable)),
            Err(OfferError::Malformed("The code names no relay"))
        );
    }

    /// A host without an app has no SSH invitation to hand out, and the phone
    /// pairs with it all the same.
    #[test]
    fn a_one_time_code_may_leave_out_the_direct_server_invitation() {
        let alone = HubOffer {
            direct_pairing_payload: None,
            ..one_time()
        };
        assert_eq!(decode(&encode(&alone)).expect("decodes"), alone);

        let token_alone = HubOffer {
            direct_pairing_payload: None,
            ..offer()
        };
        assert!(matches!(
            decode(&encode(&token_alone)),
            Err(OfferError::Malformed(_))
        ));
    }

    #[test]
    fn one_qr_carries_the_existing_direct_server_pairing_invitation() {
        let mut combined = offer();
        combined.direct_pairing_payload = Some(
            "hmux-pair:1?a=192.168.0.12&p=47821&t=token&k=ssh-ed25519&f=fingerprint&e=1"
                .to_string(),
        );

        let read = decode(&encode(&combined)).expect("combined offer decodes");

        assert_eq!(read.direct_pairing_payload, combined.direct_pairing_payload);
        assert!(encode(&combined).starts_with("dure-hub:3"));
    }

    #[test]
    fn current_offer_refuses_a_non_online_direct_pairing_code() {
        let mut broken = offer();
        broken.direct_pairing_payload = Some("hmux-pair:2?s=sealed".to_string());

        assert!(matches!(
            decode(&encode(&broken)),
            Err(OfferError::Malformed(_))
        ));
    }

    /// 릴레이 주소와 서버 id 중 하나만 있으면, 폰은 밖에 나가서야 갈 곳이나
    /// 부를 이름 하나가 없다는 것을 알게 된다.
    #[test]
    fn half_a_relay_is_refused_rather_than_carried() {
        for broken in [
            HubOffer {
                server_id: None,
                ..offer()
            },
            HubOffer {
                relay_endpoint: None,
                ..offer()
            },
        ] {
            assert!(
                matches!(decode(&encode(&broken)), Err(OfferError::Malformed(_))),
                "{broken:?}"
            );
        }
    }

    #[test]
    fn a_relay_address_that_cannot_be_dialled_is_refused() {
        let broken = HubOffer {
            relay_endpoint: Some("relay.example".to_string()),
            ..offer()
        };
        assert!(matches!(
            decode(&encode(&broken)),
            Err(OfferError::Malformed(_))
        ));
    }

    #[test]
    fn round_trips_between_the_two_halves() {
        assert_eq!(decode(&encode(&offer())).expect("decodes"), offer());
    }

    #[test]
    fn tolerates_surrounding_whitespace() {
        let scanned = format!("  {}\n", encode(&offer()));
        assert_eq!(decode(&scanned).expect("decodes"), offer());
    }

    /// 스캐너가 SSH 쪽 QR 을 물어왔을 때 다른 문장이 나온다는 것.
    #[test]
    fn names_the_ssh_pairing_code_as_a_different_flow() {
        assert_eq!(
            decode("hmux-pair:1?a=host&p=22").expect_err("ssh"),
            OfferError::SshPairing
        );
    }

    #[test]
    fn only_a_newer_version_calls_for_an_update() {
        for text in [
            "dure-hub:5",
            "dure-hub:5?o",
            "dure-hub:4?x=1",
            "dure-hub:1/",
        ] {
            assert_eq!(
                decode(text),
                Err(OfferError::Malformed("The code is missing its payload")),
                "{text}"
            );
        }
        for text in ["dure-hub:", "dure-hub:0?o=abc", "dure-hub:abc"] {
            assert_eq!(
                decode(text),
                Err(OfferError::Malformed("The code has an invalid version")),
                "{text}"
            );
        }
        for text in ["dure-hub:5?o=", "dure-hub:5?o=eyJ"] {
            assert!(
                matches!(decode(text), Err(OfferError::Malformed(_))),
                "{text}"
            );
        }
        for text in ["dure-hub:6?o=abc", "dure-hub:10?o=abc", "dure-hub:6/"] {
            assert_eq!(decode(text), Err(OfferError::NewerVersion), "{text}");
        }
    }

    #[test]
    fn offer_errors_have_distinct_wire_codes() {
        assert_eq!(OfferError::NotAnOffer.code(), "hub_offer_not_an_offer");
        assert_eq!(OfferError::SshPairing.code(), "hub_offer_ssh_pairing");
        assert_eq!(OfferError::NewerVersion.code(), "hub_offer_newer_version");
        assert_eq!(
            OfferError::Malformed("detail").code(),
            "hub_offer_malformed"
        );
    }

    #[test]
    fn offer_errors_log_english_details() {
        let check = |error: OfferError| {
            let message = error.to_string();
            assert!(!message.is_empty());
            assert!(
                !message.contains(|c| matches!(c, '\u{AC00}'..='\u{D7A3}')),
                "{message}"
            );
        };
        check(OfferError::NotAnOffer);
        check(OfferError::SshPairing);
        assert!(OfferError::SshPairing.to_string().contains("SSH"));
        check(OfferError::NewerVersion);
        check(FrameError::Closed.into());
        for text in ["dure-hub:5?o=!", "dure-hub:5?o=eyI"] {
            check(decode(text).unwrap_err());
        }
        for (field, value) in [
            ("endpoint", "missing-port".into()),
            ("fingerprint", "".into()),
            ("relay_endpoint", "missing-port".into()),
            ("server_id", "".into()),
            ("server_id", serde_json::Value::Null),
            ("direct_pairing_payload", "hmux-pair:2?s=sealed".into()),
            ("direct_pairing_payload", serde_json::Value::Null),
        ] {
            let mut body = serde_json::to_value(offer()).unwrap();
            body[field] = value;
            let error = decode(&code(PAIRING_SCHEME_V3, &body)).unwrap_err();
            assert!(matches!(error, OfferError::Malformed(_)), "{field}");
            check(error);
        }
    }

    #[test]
    fn rejects_something_that_is_not_a_pairing_code() {
        assert_eq!(
            decode("https://example.com").expect_err("not an offer"),
            OfferError::NotAnOffer
        );
    }

    #[test]
    fn rejects_an_offer_with_no_fingerprint() {
        let mut broken = offer();
        broken.fingerprint = String::new();
        assert!(matches!(
            decode(&encode(&broken)),
            Err(OfferError::Malformed(_))
        ));
    }

    /// 잘린 지문을 고정하지 않는다는 것. 이것이 통과하면 폰은 비교할 것이 없는
    /// 값을 들고 붙는다.
    #[test]
    fn rejects_a_truncated_fingerprint() {
        let mut broken = offer();
        broken.fingerprint = "SHA256:abc".to_string();
        assert!(matches!(
            decode(&encode(&broken)),
            Err(OfferError::Malformed(_))
        ));
    }

    #[test]
    fn rejects_an_offer_with_an_empty_grant() {
        for grant in [
            OfferGrant::Token(String::new()),
            OfferGrant::Secret(String::new()),
        ] {
            let mut broken = offer();
            broken.grant = grant;
            assert!(matches!(
                decode(&encode(&broken)),
                Err(OfferError::Malformed(_))
            ));
        }
    }

    #[test]
    fn rejects_an_endpoint_without_a_port() {
        let mut broken = offer();
        broken.endpoint = "192.168.0.12".to_string();
        assert!(matches!(
            decode(&encode(&broken)),
            Err(OfferError::Malformed(_))
        ));
    }

    /// IPv6 주소가 첫 콜론에서 갈려 거부되지 않는다는 것.
    #[test]
    fn accepts_a_bracketed_ipv6_endpoint() {
        let mut ipv6 = offer();
        ipv6.endpoint = "[fe80::1]:47823".to_string();
        assert_eq!(decode(&encode(&ipv6)).expect("decodes"), ipv6);
    }

    #[test]
    fn recognises_its_own_scheme_without_decoding() {
        assert!(is_hub_offer(&encode(&offer())));
        assert!(!is_hub_offer("hmux-pair:1?a=host"));
    }

    /// 토큰이 `Debug` 로 새지 않는다는 것.
    #[test]
    fn debug_withholds_the_grant() {
        for mut offer in [offer(), one_time()] {
            offer.direct_pairing_payload = Some("hmux-pair:1?t=nested-secret".to_string());
            let rendered = format!("{offer:?}");
            assert!(!rendered.contains("token-1"), "{rendered}");
            assert!(!rendered.contains("secret-1"), "{rendered}");
            assert!(!rendered.contains("nested-secret"), "{rendered}");
        }
    }
}
