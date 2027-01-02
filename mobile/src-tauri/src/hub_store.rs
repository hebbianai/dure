//! 페어링한 허브를 폰이 기억하는 곳.
//!
//! QR 은 한 번만 스캔하는 것이 설계 목표다. 저장이 없으면 앱을 껐다 켤 때마다
//! 노트북 앞으로 돌아가야 하는데, 이 기능은 **노트북 앞에 없을 때** 쓰라고
//! 만든 것이다.
//!
//! # SSH 쪽 [`crate::server_store`] 와 왜 따로인가
//!
//! 담는 것이 다르다. 그쪽은 SSH 호스트와 키 confinement 를, 이쪽은 인증서
//! 지문과 기기 토큰과 릴레이 주소를 담는다. 한 문서에 섞으면 어느 전송의
//! 항목인지 필드로 구별해야 하고, 그러면 "SSH 인데 지문이 있는" 같은 표현
//! 불가능한 상태가 타입에 들어온다.
//!
//! # 지문이 바뀌면 지우지 않는다
//!
//! 노트북 앱을 재설치하면 인증서가 새로 만들어지고, 저장된 지문은 더 이상
//! 맞지 않는다. 그때 항목을 조용히 지우거나 새 지문으로 덮으면 **페어링이
//! 하는 일이 사라진다** — 폰이 아무 기계나 받아들이게 된다.
//!
//! 그대로 두고 붙을 때 실패시킨다. 화면은 "페어링한 그 컴퓨터가 아닙니다" 를
//! 말하고, 사용자가 지우고 다시 스캔하는 것이 유일한 회복이다.

use crate::credential_store::{self, CredentialKind, CredentialStore, Holder};
use dure_hub_protocol::catalog::HubBox;
use dure_hub_protocol::held_hosts::HeldHost;
use dure_hub_protocol::offer::HostMachine;
use dure_hub_protocol::redemption::KnownAs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

/// 이 문서의 판. 모르는 판은 거부한다.
pub const HUB_STORE_VERSION: u32 = 1;

/// The store's file in the device configuration directory, where the app
/// and the notification service extension both read it.
pub const HUB_STORE_FILE: &str = "hubs.json";

/// 저장할 수 있는 허브 수의 상한.
///
/// 상한이 있는 이유는 QR 하나가 항목 하나를 만들고, 스캔은 실수로 반복되기
/// 때문이다. 없으면 파일이 조용히 자란다.
const MAX_HUBS: usize = 32;

/// 페어링한 컴퓨터 하나.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubEntry {
    /// 이 항목의 id. 인증서 지문을 쓴다 — **기계의 신원이 곧 항목의 신원**이고,
    /// 주소는 인터페이스마다 다르고 릴레이를 타면 또 달라진다.
    pub id: String,
    /// 화면에 뜨는 컴퓨터 이름.
    pub box_label: String,
    /// 구 QR 호환과 TLS 서버 이름용 주소. 폰은 이 사설 주소로 다이얼하지 않는다.
    pub endpoint: String,
    /// 고정할 인증서 지문. `id` 와 같은 값이지만 이름을 따로 둔다 — 하나는
    /// 저장소의 키이고 하나는 프로토콜이 검사하는 값이다.
    pub fingerprint: String,
    /// 이 폰 전용 토큰. Kept in the platform's credential store where there
    /// is one ([`credential_store`]), and then not written in the file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// 폰이 허브에 닿는 인터넷 경로. QR 이 나르지 않았으면 재페어링이 필요하다.
    #[serde(default)]
    pub relay_endpoint: Option<String>,
    #[serde(default)]
    pub server_id: Option<String>,
    /// The push registration this computer's catalog last advertised
    /// (`HubCatalog::push_registration`, #660). The push sync sends V2 only
    /// to a computer that advertised it; None until a catalog that carries
    /// it is read, and again if a later catalog stops carrying it. An older
    /// build drops it on rewrite and the next catalog teaches it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_registration: Option<u16>,
    /// The account a full Host's own hub runs as, as the code that paired
    /// it named it (`dure-hub:5`, #2247): how this phone tells that
    /// account's rows from another machine's. None for a computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<HostMachine>,
    /// The device this hub knows this phone by, as its last acknowledgement
    /// said: what this phone names itself by when it redeems a code drawn by
    /// this hub's computer (`redemption::KnownAs`). None until a connection
    /// says it. An older build drops it on rewrite and the next connection
    /// teaches it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// The boxes this computer reaches and the account it reached each as
    /// (`HubCatalog::boxes`, #2247), with what it last said of one it could
    /// not read ([`learn`]). An older build drops it on rewrite and the next
    /// catalog teaches it again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<HubBox>,
    /// This computer takes the list of Hosts this phone holds itself
    /// (`HubCatalog::held_hosts`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_hosts: bool,
    /// The last such list this computer may have. While it names a Host, the
    /// computer still has to hear when the phone holds none
    /// ([`crate::held_hosts`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told_hosts: Vec<HeldHost>,
    /// Last list applied from this computer, empty once it took this phone's
    /// key with the code. None after an invitation, whose servers the first
    /// list leaves as they are. An older build drops it on rewrite: the next
    /// list then does the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_hosts: Option<Vec<dure_hub_protocol::catalog::DirectHost>>,
    /// When this phone first found nobody at the relay for this hub since its
    /// last answer (`hub_computer_offline`, #2537), in Unix milliseconds.
    /// Cleared by any answer; untouched by `hub_unreachable`. An older build
    /// drops it on rewrite and the next offline read sets it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_since_unix_ms: Option<u64>,
}

impl HubEntry {
    pub(crate) fn is_computer(&self, id: &str, token: &str) -> bool {
        self.account.is_none() && self.id == id && !token.is_empty() && self.token == token
    }
}

/// 토큰을 찍지 않는다. 그 값을 가진 쪽은 이 폰인 척할 수 있다.
impl std::fmt::Debug for HubEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HubEntry")
            .field("id", &self.id)
            .field("box_label", &self.box_label)
            .field("endpoint", &self.endpoint)
            .field("fingerprint", &self.fingerprint)
            .field("token", &"<가려짐>")
            .field("relay_endpoint", &self.relay_endpoint)
            .field("server_id", &self.server_id)
            .field("push_registration", &self.push_registration)
            .field("account", &self.account)
            .field("device_id", &self.device_id)
            .field("boxes", &self.boxes)
            .field("held_hosts", &self.held_hosts)
            .field("told_hosts", &self.told_hosts)
            .field("offline_since_unix_ms", &self.offline_since_unix_ms)
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubDocument {
    pub version: u32,
    pub hubs: Vec<HubEntry>,
}

impl Default for HubDocument {
    fn default() -> Self {
        Self {
            version: HUB_STORE_VERSION,
            hubs: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum HubStoreError {
    Unreadable(String),
    UnsupportedVersion { found: u32 },
    TooMany,
    Io(io::Error),
}

impl std::fmt::Display for HubStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(detail) => {
                write!(formatter, "저장된 컴퓨터 목록을 읽을 수 없습니다: {detail}")
            }
            Self::UnsupportedVersion { found } => write!(
                formatter,
                "이 앱이 읽지 못하는 저장 형식입니다: {found} (이 빌드는 {HUB_STORE_VERSION})"
            ),
            Self::TooMany => write!(formatter, "저장할 수 있는 컴퓨터 수를 넘었습니다"),
            Self::Io(error) => write!(formatter, "저장소를 쓰지 못했습니다: {error}"),
        }
    }
}

impl std::error::Error for HubStoreError {}

impl HubStoreError {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreadable(_) => "hub_store_unreadable",
            Self::UnsupportedVersion { .. } => "hub_store_unsupported_version",
            Self::TooMany => "hub_store_too_many",
            Self::Io(_) => "hub_store_io",
        }
    }
}

/// 없으면 빈 문서. "아직 아무것도 없음" 은 오류가 아니다. Each computer's
/// token comes from the credential store, unless the file still holds it.
pub fn load(path: &Path) -> Result<HubDocument, HubStoreError> {
    load_with(path, token_store())
}

/// The store computers' tokens are kept in, where this app has one.
fn token_store() -> Option<&'static dyn CredentialStore> {
    credential_store::platform(CredentialKind::ComputerToken)
}

fn load_with(
    path: &Path,
    store: Option<&dyn CredentialStore>,
) -> Result<HubDocument, HubStoreError> {
    let mut document = read_file(path)?;
    if let Some(store) = store {
        for entry in document
            .hubs
            .iter_mut()
            .filter(|entry| entry.token.is_empty())
        {
            // A token the store cannot give back (the phone not unlocked
            // since it started) leaves the entry without one: dialing that
            // computer then fails, and nothing is saved over the token.
            if let Ok(Some(bytes)) = store.read(CredentialKind::ComputerToken, &entry.id) {
                entry.token = String::from_utf8(bytes).unwrap_or_default();
            }
        }
    }
    Ok(document)
}

/// Read just the document, without asking the credential store for tokens.
pub(crate) fn read_file(path: &Path) -> Result<HubDocument, HubStoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HubDocument::default()),
        Err(error) => return Err(HubStoreError::Io(error)),
    };
    let document: HubDocument = serde_json::from_slice(&bytes)
        .map_err(|error| HubStoreError::Unreadable(error.to_string()))?;
    if document.version != HUB_STORE_VERSION {
        return Err(HubStoreError::UnsupportedVersion {
            found: document.version,
        });
    }
    Ok(document)
}

/// Save `document`. With a credential store, each token is kept there and
/// never in the file: one the store does not keep is its error, which says
/// to reset the device, and nothing is saved. Once the file is saved, the
/// store keeps no token of a computer it no longer lists. Without a store,
/// the file holds the tokens.
pub fn save(path: &Path, document: &HubDocument) -> Result<(), HubStoreError> {
    save_with(path, document, token_store())
}

fn save_with(
    path: &Path,
    document: &HubDocument,
    store: Option<&dyn CredentialStore>,
) -> Result<(), HubStoreError> {
    let mut written = document.clone();
    for entry in written
        .hubs
        .iter_mut()
        .filter(|entry| !entry.token.is_empty())
    {
        let token = entry.token.as_bytes();
        match credential_store::store_credential(
            store,
            CredentialKind::ComputerToken,
            &entry.id,
            token,
        ) {
            Ok(Holder::Store) => entry.token.clear(),
            Ok(Holder::Caller) => {}
            Err(error) => return Err(HubStoreError::Io(io::Error::other(error.to_string()))),
        }
    }
    write_file(path, &written)?;
    if let Some(store) = store {
        // One left behind goes at the next save, or the next start.
        let _ = sweep(store, document);
    }
    Ok(())
}

/// Remove the tokens of computers `document` no longer lists.
fn sweep(store: &dyn CredentialStore, document: &HubDocument) -> Result<(), HubStoreError> {
    let names = store
        .names(CredentialKind::ComputerToken)
        .map_err(|error| HubStoreError::Io(io::Error::other(error.to_string())))?;
    let mut outcome = Ok(());
    for name in names
        .iter()
        .filter(|name| !document.hubs.iter().any(|row| &row.id == *name))
    {
        outcome = outcome.and(
            store
                .remove(CredentialKind::ComputerToken, name)
                .map_err(|error| HubStoreError::Io(io::Error::other(error.to_string()))),
        );
    }
    outcome
}

/// At start, with a credential store: move the tokens an older build wrote
/// in the file into it, and remove the tokens of computers the file no
/// longer lists. A token stays in the file until the store gives it back the
/// same. No file sweeps nothing: it says nothing about which computers are
/// paired, and a reset and a fresh install clear the store themselves.
pub fn move_tokens(path: &Path) -> Result<(), HubStoreError> {
    move_tokens_with(path, token_store())
}

fn move_tokens_with(path: &Path, store: Option<&dyn CredentialStore>) -> Result<(), HubStoreError> {
    let Some(store) = store else {
        return Ok(());
    };
    if !path.exists() {
        return Ok(());
    }
    let listed = read_file(path)?;
    if listed.hubs.iter().all(|entry| entry.token.is_empty()) {
        return sweep(store, &listed);
    }
    save_with(path, &load_with(path, Some(store))?, Some(store))
}

fn write_file(path: &Path, document: &HubDocument) -> Result<(), HubStoreError> {
    if document.hubs.len() > MAX_HUBS {
        return Err(HubStoreError::TooMany);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(HubStoreError::Io)?;
    }
    let body = serde_json::to_vec_pretty(document)
        .map_err(|error| HubStoreError::Unreadable(error.to_string()))?;
    // 임시 파일에 쓰고 갈아끼운다. 그대로 덮어쓰다 죽으면 반쯤 쓰인 JSON 이
    // 남고, 그 폰은 다음 실행부터 목록을 통째로 못 읽는다.
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, &body).map_err(HubStoreError::Io)?;
    fs::rename(&temporary, path).map_err(HubStoreError::Io)
}

/// Whether computer `id` can be added to `document`, or replaces its own row.
pub fn can_keep(document: &HubDocument, id: &str) -> Result<(), HubStoreError> {
    if document.hubs.len() >= MAX_HUBS && !document.hubs.iter().any(|row| row.id == id) {
        return Err(HubStoreError::TooMany);
    }
    Ok(())
}

/// 같은 기계면 덮어쓰고, 아니면 더한다.
///
/// 같은지는 **지문**으로 본다. 노트북의 주소는 인터페이스나 네트워크가 바뀌면
/// 달라지므로, 주소로 보면 같은 컴퓨터가 목록에 여러 줄로 쌓인다.
pub fn upsert(document: &mut HubDocument, entry: HubEntry) -> Result<(), HubStoreError> {
    can_keep(document, &entry.id)?;
    match document.hubs.iter_mut().find(|row| row.id == entry.id) {
        Some(existing) => *existing = entry,
        None => document.hubs.push(entry),
    }
    Ok(())
}

/// What one answer of a computer teaches this phone about it.
pub struct Learned<'a> {
    /// The push registration its catalog advertised.
    pub push_registration: Option<u16>,
    /// The device it knows this phone by.
    pub device_id: &'a str,
    /// It takes the list of Hosts this phone holds.
    pub held_hosts: bool,
    /// The boxes it named.
    pub boxes: &'a [HubBox],
    /// The boxes its sessions are on, whether it named them or not.
    pub used_boxes: &'a [&'a str],
}

/// All desktop-owned SSH host display names learned from paired computers,
/// ordered deterministically by computer hub id so two computers never
/// overwrite each other across polls (#2690).
pub fn named_box_labels(document: &HubDocument) -> Vec<HubBox> {
    let mut computers: Vec<&HubEntry> = document
        .hubs
        .iter()
        .filter(|entry| entry.account.is_none())
        .collect();
    computers.sort_by(|left, right| left.id.cmp(&right.id));
    computers
        .into_iter()
        .flat_map(|entry| entry.boxes.iter())
        .filter(|boxed| {
            boxed
                .box_label
                .as_deref()
                .is_some_and(|label| !label.is_empty())
        })
        .cloned()
        .collect()
}

/// Applies desktop-owned SSH host display names from paired computers onto
/// directly-paired full Hosts' stored `box_label`s (#2690). `true` when any
/// Host's stored label changed; persisted across offline and screen-off states.
pub fn apply_box_labels(document: &mut HubDocument) -> bool {
    let named = named_box_labels(document);
    if named.is_empty() {
        return false;
    }
    let mut changed = false;
    for entry in &mut document.hubs {
        let Some(account) = entry.account.as_ref() else {
            continue;
        };
        let label = named.iter().find_map(|boxed| {
            boxed
                .account
                .is_account_of(account)
                .then_some(boxed.box_label.as_deref())
                .flatten()
        });
        if let Some(label) = label {
            if entry.box_label != label {
                entry.box_label = label.to_string();
                changed = true;
            }
        }
    }
    changed
}

/// Records what an answer of computer `id` taught. `true` when a stored
/// value changed, so the caller writes the file only then; an unknown id
/// changes nothing.
pub fn learn(document: &mut HubDocument, id: &str, learned: Learned<'_>) -> bool {
    let Some(row) = document.hubs.iter_mut().find(|row| row.id == id) else {
        return false;
    };
    let device_id = Some(learned.device_id.to_string()).filter(|device_id| !device_id.is_empty());
    // A computer names a box only when it could read it, and lists the box's
    // chat agents also when it could not: one failed read takes back nothing.
    let named = learned.boxes;
    let before = row.boxes.iter().filter(|known| {
        learned.used_boxes.contains(&known.box_id.as_str())
            && !named.iter().any(|now| now.box_id == known.box_id)
    });
    let boxes: Vec<HubBox> = named.iter().chain(before).cloned().collect();
    let changed = row.push_registration != learned.push_registration
        || row.device_id != device_id
        || row.held_hosts != learned.held_hosts
        || row.boxes != boxes
        || row.offline_since_unix_ms.is_some();
    row.push_registration = learned.push_registration;
    row.device_id = device_id;
    row.held_hosts = learned.held_hosts;
    row.boxes = boxes;
    row.offline_since_unix_ms = None;
    changed
}

/// Updates since when hub `id` has had nobody at the relay (#2537), after one
/// read of it. `failure` is the read's error code, None when it listed. Any
/// answer clears the time, and a list in a newer format than this phone reads
/// is one. `hub_computer_offline` sets it and keeps an earlier one. Any other
/// failure, such as `hub_unreachable`, can be this phone's own and leaves it.
/// `true` when the stored value changed.
pub fn note_read_outcome(
    document: &mut HubDocument,
    id: &str,
    failure: Option<&str>,
    at_unix_ms: u64,
) -> bool {
    let Some(row) = document.hubs.iter_mut().find(|row| row.id == id) else {
        return false;
    };
    let since = match failure {
        None | Some("hub_phone_outdated") => None,
        Some("hub_computer_offline") => row.offline_since_unix_ms.or(Some(at_unix_ms)),
        Some(_) => row.offline_since_unix_ms,
    };
    let changed = row.offline_since_unix_ms != since;
    row.offline_since_unix_ms = since;
    changed
}

/// Records the list of Hosts computer `id` may have from this phone. `true`
/// when it changed.
pub fn note_told(document: &mut HubDocument, id: &str, hosts: &[HeldHost]) -> bool {
    match document.hubs.iter_mut().find(|row| row.id == id) {
        Some(row) if row.told_hosts != hosts => {
            row.told_hosts = hosts.to_vec();
            true
        }
        _ => false,
    }
}

/// Changes the list at `path` under `guard`, and writes it only when `change`
/// says something changed. `false` when the change could not be kept: the
/// device was reset, or the file could not be read or written.
pub fn change<G, E>(
    path: &Path,
    guard: impl FnOnce() -> Result<G, E>,
    change: impl FnOnce(&mut HubDocument) -> bool,
) -> bool {
    let Ok(_guard) = guard() else {
        return false;
    };
    change_locked(path, change)
}

/// As [`change`] when the caller already holds the device mutation guard.
pub(crate) fn change_locked(path: &Path, change: impl FnOnce(&mut HubDocument) -> bool) -> bool {
    let Ok(mut document) = load(path) else {
        return false;
    };
    if !change(&mut document) {
        return true;
    }
    save(path, &document)
        .inspect_err(|error| eprintln!("Could not keep what a computer said: {error}"))
        .is_ok()
}

/// Who this phone is at the computer whose certificate is `computer`, when
/// it holds that computer and a connection told it its device there: what it
/// names itself by when it redeems a code that computer drew on a Host
/// (#2247).
pub fn known_at(document: &HubDocument, computer: &str) -> Option<KnownAs> {
    let row = document
        .hubs
        .iter()
        .find(|row| row.fingerprint == computer)?;
    Some(KnownAs {
        computer: computer.to_string(),
        device_id: row.device_id.clone()?,
    })
}

/// 지웠으면 `true`.
pub fn remove(document: &mut HubDocument, id: &str) -> bool {
    let before = document.hubs.len();
    document.hubs.retain(|row| row.id != id);
    document.hubs.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(fingerprint: &str, label: &str) -> HubEntry {
        HubEntry {
            id: fingerprint.to_string(),
            box_label: label.to_string(),
            endpoint: "192.168.0.12:47823".to_string(),
            fingerprint: fingerprint.to_string(),
            token: "token-1".to_string(),
            relay_endpoint: Some("relay.example:8787".to_string()),
            server_id: Some("server-1".to_string()),
            push_registration: None,
            account: None,
            device_id: None,
            boxes: Vec::new(),
            held_hosts: false,
            told_hosts: Vec::new(),
            offline_since_unix_ms: None,
            direct_hosts: None,
        }
    }

    /// An answer that names no device: only the push registration.
    fn pushed(push_registration: Option<u16>) -> Learned<'static> {
        Learned {
            push_registration,
            device_id: "",
            held_hosts: false,
            boxes: &[],
            used_boxes: &[],
        }
    }

    /// Each connection says which device the computer knows this phone by.
    /// It is kept, so a code that computer draws on a Host can name this
    /// phone there; another computer's, or one never told, names nothing.
    #[test]
    fn the_device_a_computer_knows_this_phone_by_is_learned_and_named() {
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "Laptop")).unwrap();
        upsert(&mut document, entry("SHA256:b", "Desktop")).unwrap();
        assert_eq!(known_at(&document, "SHA256:a"), None);
        let said = || Learned {
            device_id: "device_0123456789abcdef",
            ..pushed(None)
        };
        assert!(learn(&mut document, "SHA256:a", said()));
        assert!(!learn(&mut document, "SHA256:a", said()));
        assert_eq!(
            known_at(&document, "SHA256:a"),
            Some(KnownAs {
                computer: "SHA256:a".into(),
                device_id: "device_0123456789abcdef".into(),
            })
        );
        assert_eq!(known_at(&document, "SHA256:b"), None);
        assert_eq!(known_at(&document, "SHA256:c"), None);
    }

    /// What a computer said of a box it could not read this time stays while it
    /// lists agents there, and goes with them.
    #[test]
    fn the_boxes_a_computer_reaches_outlive_one_failed_read() {
        let reached = |box_id: &str, user: &str| HubBox {
            box_id: box_id.into(),
            box_label: None,
            account: HostMachine {
                user: user.into(),
                host_key_fingerprints: vec![format!("SHA256:{}", "A".repeat(43))],
            },
        };
        let (build, gate) = (reached("ssh:build", "dev"), reached("ssh:gate", "dev"));
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "Laptop")).unwrap();
        let mut said = |boxes: &[HubBox], used_boxes: &[&str]| {
            let learned = Learned {
                boxes,
                used_boxes,
                ..pushed(None)
            };
            let changed = learn(&mut document, "SHA256:a", learned);
            (changed, document.hubs[0].boxes.clone())
        };
        let both = [build.clone(), gate.clone()];
        assert_eq!(said(&both, &[]), (true, both.to_vec()));
        let now = [reached("ssh:gate", "root")];
        let used = ["ssh:build", "ssh:gate"];
        assert_eq!(said(&now, &used), (true, vec![now[0].clone(), build]));
        assert_eq!(said(&now, &["ssh:gate"]), (true, now.to_vec()));
        assert_eq!(said(&[], &["ssh:gate"]), (false, now.to_vec()));
        assert_eq!(said(&[], &[]), (true, Vec::new()));
    }

    #[test]
    fn desktop_box_labels_persist_and_rename_directly_paired_hosts() {
        let account = HostMachine {
            user: "dev".into(),
            host_key_fingerprints: vec![format!("SHA256:{}", "A".repeat(43))],
        };
        let box_named = |label: &str| {
            HubBox {
                box_id: "ssh:build".into(),
                box_label: None,
                account: account.clone(),
            }
            .with_label(label)
        };
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "Laptop")).unwrap();

        let labeled = box_named("Build Box");
        assert!(learn(
            &mut document,
            "SHA256:a",
            Learned {
                boxes: std::slice::from_ref(&labeled),
                used_boxes: &["ssh:build"],
                ..pushed(None)
            },
        ));
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hubs.json");
        save(&path, &document).unwrap();
        assert_eq!(load(&path).unwrap().hubs[0].boxes, vec![labeled]);

        let renamed = box_named("Prod Box");
        assert!(learn(
            &mut document,
            "SHA256:a",
            Learned {
                boxes: std::slice::from_ref(&renamed),
                used_boxes: &["ssh:build"],
                ..pushed(None)
            },
        ));
        assert_eq!(document.hubs[0].boxes, vec![renamed]);

        // A directly-paired full Host adopts the computer's display name and
        // keeps it even after the computer's box list empties (screen-off/idle).
        let mut host = entry("SHA256:host", "Old Pairing Label");
        host.account = Some(account);
        upsert(&mut document, host).unwrap();
        assert!(apply_box_labels(&mut document));
        assert_eq!(document.hubs[1].box_label, "Prod Box");
        assert!(!apply_box_labels(&mut document));

        assert!(learn(
            &mut document,
            "SHA256:a",
            Learned {
                boxes: &[],
                used_boxes: &[],
                ..pushed(None)
            },
        ));
        assert!(!apply_box_labels(&mut document));
        assert_eq!(document.hubs[1].box_label, "Prod Box");
    }

    /// Learned from each catalog, written only when it changed, and readable
    /// both ways: an older build reads a file that carries it, and a file
    /// from before it reads as "not advertised".
    #[test]
    fn a_computers_push_registration_is_learned_and_read_both_ways() {
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();

        assert!(learn(&mut document, "SHA256:a", pushed(Some(2))));
        assert!(!learn(&mut document, "SHA256:a", pushed(Some(2))));
        assert!(!learn(&mut document, "SHA256:b", pushed(Some(2))));
        assert_eq!(document.hubs[0].push_registration, Some(2));

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hubs.json");
        save(&path, &document).unwrap();
        assert_eq!(load(&path).unwrap(), document);

        #[derive(Deserialize)]
        struct OlderEntry {
            id: String,
            token: String,
        }
        #[derive(Deserialize)]
        struct OlderDocument {
            hubs: Vec<OlderEntry>,
        }
        let older: OlderDocument = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            (older.hubs[0].id.as_str(), older.hubs[0].token.as_str()),
            ("SHA256:a", "token-1")
        );

        // A computer that stops advertising it gets V1 again.
        assert!(learn(&mut document, "SHA256:a", pushed(None)));
        let written = serde_json::to_value(&document).unwrap();
        assert!(written["hubs"][0].get("push_registration").is_none());
        assert_eq!(
            serde_json::from_value::<HubDocument>(written).unwrap().hubs[0].push_registration,
            None
        );
    }

    #[test]
    fn a_missing_file_is_an_empty_list_not_an_error() {
        let root = tempfile::tempdir().unwrap();
        let document = load(&root.path().join("hubs.json")).expect("없는 것은 오류가 아니다");
        assert!(document.hubs.is_empty());
        assert_eq!(document.version, HUB_STORE_VERSION);
    }

    #[test]
    fn what_is_saved_is_what_is_read_back() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hubs.json");
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();

        save(&path, &document).unwrap();

        assert_eq!(load(&path).unwrap(), document);
    }

    /// 같은 컴퓨터를 다시 스캔하는 것은 흔하다(토큰이 새로 발급된다). 주소로
    /// 보면 네트워크가 바뀐 같은 컴퓨터가 두 줄이 된다.
    #[test]
    fn rescanning_the_same_machine_replaces_rather_than_duplicates() {
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();

        let mut moved = entry("SHA256:a", "노트북");
        moved.endpoint = "10.0.0.5:51000".to_string();
        moved.token = "token-2".to_string();
        upsert(&mut document, moved).unwrap();

        assert_eq!(document.hubs.len(), 1);
        assert_eq!(document.hubs[0].endpoint, "10.0.0.5:51000");
        assert_eq!(document.hubs[0].token, "token-2");
    }

    #[test]
    fn two_machines_are_two_rows() {
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
        upsert(&mut document, entry("SHA256:b", "데스크탑")).unwrap();
        assert_eq!(document.hubs.len(), 2);
    }

    #[test]
    fn removing_names_whether_it_removed_anything() {
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();

        assert!(remove(&mut document, "SHA256:a"));
        assert!(
            !remove(&mut document, "SHA256:a"),
            "두 번째는 지울 것이 없다"
        );
        assert!(document.hubs.is_empty());
    }

    #[test]
    fn an_unknown_version_is_named_rather_than_silently_reset() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hubs.json");
        fs::write(&path, br#"{"version":999,"hubs":[]}"#).unwrap();

        assert!(matches!(
            load(&path),
            Err(HubStoreError::UnsupportedVersion { found: 999 })
        ));
    }

    /// 반쯤 쓰인 파일을 남기지 않는다는 것. 그대로 덮어쓰면 저장 중 죽은 폰이
    /// 다음 실행부터 목록을 통째로 못 읽는다.
    #[test]
    fn saving_leaves_no_temporary_file_behind() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hubs.json");
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();

        save(&path, &document).unwrap();

        assert!(path.is_file());
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn the_store_is_bounded() {
        let mut document = HubDocument::default();
        for index in 0..MAX_HUBS {
            upsert(&mut document, entry(&format!("SHA256:{index}"), "노트북")).unwrap();
        }
        assert!(matches!(
            upsert(&mut document, entry("SHA256:one-too-many", "노트북")),
            Err(HubStoreError::TooMany)
        ));
    }

    #[test]
    fn debug_withholds_the_token() {
        let rendered = format!("{:?}", entry("SHA256:a", "노트북"));
        assert!(!rendered.contains("token-1"), "{rendered}");
    }

    mod with_a_credential_store {
        use super::*;
        use crate::credential_store::memory::MemoryStore;
        use crate::credential_store::RESET_ADVICE;

        fn file_tokens(path: &Path) -> Vec<String> {
            read_file(path)
                .unwrap()
                .hubs
                .into_iter()
                .map(|row| row.token)
                .collect()
        }

        fn kept(store: &MemoryStore, id: &str) -> Option<Vec<u8>> {
            store.read(CredentialKind::ComputerToken, id).unwrap()
        }

        #[test]
        fn keeps_each_token_in_the_store_and_none_in_the_file() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = MemoryStore::default();
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            assert_eq!(file_tokens(&path), [""]);
            assert!(!fs::read_to_string(&path).unwrap().contains("token"));
            assert_eq!(kept(&store, "SHA256:a"), Some(b"token-1".to_vec()));
            assert_eq!(load_with(&path, Some(&store)).unwrap(), document);
        }

        /// A phone's store is the only place a computer's token goes: one it
        /// does not keep is its error, which says to reset the device, and
        /// nothing is saved, in the file or the store.
        #[test]
        fn saves_nothing_when_the_store_does_not_keep_a_token() {
            for fault in ["refused", "corrupted", "unreadable", "unavailable"] {
                let folder = tempfile::tempdir().unwrap();
                let path = folder.path().join(HUB_STORE_FILE);
                let store = MemoryStore::default();
                match fault {
                    "refused" => *store.refuse_writes.lock().unwrap() = true,
                    "corrupted" => *store.corrupt_writes.lock().unwrap() = true,
                    "unreadable" => *store.refuse_reads.lock().unwrap() = true,
                    _ => *store.unavailable.lock().unwrap() = true,
                }
                let mut document = HubDocument::default();
                upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
                let error = save_with(&path, &document, Some(&store)).unwrap_err();
                assert!(
                    error.to_string().ends_with(RESET_ADVICE),
                    "{fault}: {error}"
                );
                assert!(!path.exists(), "{fault}");
                assert!(store.items.lock().unwrap().is_empty(), "{fault}");
            }
        }

        /// Before anything is sealed, a keystore that cannot be reached
        /// leaves no token to the file either.
        #[test]
        fn saves_no_token_in_the_file_when_the_keystore_cannot_be_reached() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let sealed = folder.path().join(SEALED_FOLDER);
            let store = SealedFiles::new(sealed.clone(), GcmSealer::default());
            *store.sealer().unreachable.lock().unwrap() = true;
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            let error = save_with(&path, &document, Some(&store)).unwrap_err();
            assert!(error.to_string().ends_with(RESET_ADVICE), "{error}");
            assert!(!path.exists());
            assert!(!sealed.exists());
        }

        #[test]
        fn moves_an_older_builds_tokens_out_of_the_file_once_kept() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, None).unwrap();
            assert_eq!(file_tokens(&path), ["token-1"]);

            // A store that refuses: the token stays in the file.
            let refusing = MemoryStore::default();
            *refusing.refuse_writes.lock().unwrap() = true;
            assert!(move_tokens_with(&path, Some(&refusing)).is_err());
            assert_eq!(file_tokens(&path), ["token-1"]);

            let store = MemoryStore::default();
            move_tokens_with(&path, Some(&store)).unwrap();
            assert_eq!(file_tokens(&path), [""]);
            assert_eq!(kept(&store, "SHA256:a"), Some(b"token-1".to_vec()));
            assert_eq!(load_with(&path, Some(&store)).unwrap(), document);
            // Nothing left to move: the file is not written again.
            let written = fs::metadata(&path).unwrap().modified().unwrap();
            move_tokens_with(&path, Some(&store)).unwrap();
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        }

        #[test]
        fn moves_an_older_builds_tokens_into_sealed_files() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, None).unwrap();

            let store = SealedFiles::new(folder.path().join(SEALED_FOLDER), GcmSealer::default());
            move_tokens_with(&path, Some(&store)).unwrap();
            assert_eq!(file_tokens(&path), [""]);
            assert_eq!(load_with(&path, Some(&store)).unwrap(), document);
            // No file in the folder holds the token as it is.
            let mut unread = vec![folder.path().to_path_buf()];
            let mut files = 0;
            while let Some(next) = unread.pop() {
                for item in fs::read_dir(next).unwrap() {
                    let item = item.unwrap().path();
                    if item.is_dir() {
                        unread.push(item);
                        continue;
                    }
                    files += 1;
                    let bytes = fs::read(&item).unwrap();
                    assert!(
                        !bytes.windows(7).any(|window| window == b"token-1"),
                        "{}",
                        item.display()
                    );
                }
            }
            assert_eq!(files, 2);
        }

        #[test]
        fn saves_no_token_in_the_file_beside_sealed_ones() {
            use crate::credential_store::sealed_files::{gcm::GcmSealer, SealedFiles};
            use crate::credential_store::SEALED_FOLDER;
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = SealedFiles::new(folder.path().join(SEALED_FOLDER), GcmSealer::default());
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            let saved = fs::read(&path).unwrap();

            // The key the token was sealed under is gone: pairing another
            // computer saves nothing, and says to reset the device.
            store.sealer().lose_key();
            let mut paired = load_with(&path, Some(&store)).unwrap();
            upsert(&mut paired, entry("SHA256:b", "데스크톱")).unwrap();
            let error = save_with(&path, &paired, Some(&store)).unwrap_err();
            assert!(error.to_string().contains("Reset device"), "{error}");
            assert_eq!(fs::read(&path).unwrap(), saved);

            // A token an older build left in the file stays where it was.
            save_with(&path, &paired, None).unwrap();
            let unmoved = fs::read(&path).unwrap();
            assert!(move_tokens_with(&path, Some(&store)).is_err());
            assert_eq!(fs::read(&path).unwrap(), unmoved);
        }

        #[test]
        fn writes_a_token_the_store_holds_already_no_more() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = MemoryStore::default();
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            let loaded = load_with(&path, Some(&store)).unwrap();
            save_with(&path, &loaded, Some(&store)).unwrap();
            assert_eq!(*store.writes.lock().unwrap(), 1);
        }

        #[test]
        fn saves_nothing_over_a_token_the_locked_store_cannot_give() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = MemoryStore::default();
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            *store.locked.lock().unwrap() = true;
            let mut loaded = load_with(&path, Some(&store)).unwrap();
            assert_eq!(loaded.hubs[0].token, "");
            learn(&mut loaded, "SHA256:a", pushed(Some(2)));
            save_with(&path, &loaded, Some(&store)).unwrap();
            *store.locked.lock().unwrap() = false;
            assert_eq!(
                load_with(&path, Some(&store)).unwrap().hubs[0].token,
                "token-1"
            );
        }

        #[test]
        fn keeps_no_token_of_a_computer_no_longer_listed() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = MemoryStore::default();
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            upsert(&mut document, entry("SHA256:b", "데스크톱")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            assert!(remove(&mut document, "SHA256:a"));
            save_with(&path, &document, Some(&store)).unwrap();
            assert_eq!(kept(&store, "SHA256:a"), None);
            assert_eq!(kept(&store, "SHA256:b"), Some(b"token-1".to_vec()));
        }

        #[test]
        fn sweeps_the_tokens_of_unlisted_computers_at_every_start() {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(HUB_STORE_FILE);
            let store = MemoryStore::default();
            let mut document = HubDocument::default();
            upsert(&mut document, entry("SHA256:a", "노트북")).unwrap();
            save_with(&path, &document, Some(&store)).unwrap();
            assert_eq!(file_tokens(&path), [""]);
            // A token a save could not remove: the file holds none to move.
            store
                .write(CredentialKind::ComputerToken, "SHA256:gone", b"old")
                .unwrap();
            move_tokens_with(&path, Some(&store)).unwrap();
            assert_eq!(kept(&store, "SHA256:gone"), None);
            assert_eq!(kept(&store, "SHA256:a"), Some(b"token-1".to_vec()));

            // No file says nothing about which computers are paired.
            let missing = folder.path().join("elsewhere").join(HUB_STORE_FILE);
            move_tokens_with(&missing, Some(&store)).unwrap();
            assert_eq!(kept(&store, "SHA256:a"), Some(b"token-1".to_vec()));
        }
    }

    #[test]
    fn offline_since_is_set_by_computer_offline_only_kept_across_restarts_and_cleared_by_an_answer()
    {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(HUB_STORE_FILE);
        let mut document = HubDocument::default();
        upsert(&mut document, entry("SHA256:a", "Laptop")).unwrap();

        // Unreachable can be the phone's own network and must not set the timestamp.
        assert!(!note_read_outcome(
            &mut document,
            "SHA256:a",
            Some("hub_unreachable"),
            1_000,
        ));
        assert_eq!(document.hubs[0].offline_since_unix_ms, None);

        // First hub_computer_offline sets the timestamp; repeated offline reads keep the first.
        assert!(note_read_outcome(
            &mut document,
            "SHA256:a",
            Some("hub_computer_offline"),
            2_000,
        ));
        assert_eq!(document.hubs[0].offline_since_unix_ms, Some(2_000));
        assert!(!note_read_outcome(
            &mut document,
            "SHA256:a",
            Some("hub_computer_offline"),
            9_000,
        ));
        assert_eq!(document.hubs[0].offline_since_unix_ms, Some(2_000));

        // Unreachable after offline leaves the stored timestamp untouched.
        assert!(!note_read_outcome(
            &mut document,
            "SHA256:a",
            Some("hub_unreachable"),
            10_000,
        ));
        assert_eq!(document.hubs[0].offline_since_unix_ms, Some(2_000));

        // Survives a restart (save and reload).
        save_with(&path, &document, None).unwrap();
        let mut reloaded = load_with(&path, None).unwrap();
        assert_eq!(reloaded.hubs[0].offline_since_unix_ms, Some(2_000));

        // Any answer clears it (`learn` on catalog read and `note_read_outcome(None)`).
        assert!(learn(&mut reloaded, "SHA256:a", pushed(None)));
        assert_eq!(reloaded.hubs[0].offline_since_unix_ms, None);
        assert!(!learn(&mut reloaded, "SHA256:a", pushed(None)));

        // A list this phone is too old to read is an answer too.
        for answer in [None, Some("hub_phone_outdated")] {
            let offline = Some("hub_computer_offline");
            note_read_outcome(&mut reloaded, "SHA256:a", offline, 20_000);
            assert!(note_read_outcome(&mut reloaded, "SHA256:a", answer, 21_000));
            assert_eq!(reloaded.hubs[0].offline_since_unix_ms, None);
        }
    }

    #[test]
    fn an_older_builds_hubs_file_without_offline_since_loads_as_none() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(HUB_STORE_FILE);
        let older = serde_json::json!({
            "version": HUB_STORE_VERSION,
            "hubs": [{
                "id": "SHA256:legacy",
                "box_label": "Studio",
                "endpoint": "192.168.0.12:47823",
                "fingerprint": "SHA256:legacy",
                "token": "token-1",
                "relay_endpoint": "relay.example:8787",
                "server_id": "server-1"
            }]
        });
        fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        let loaded = load_with(&path, None).unwrap();
        assert_eq!(loaded.hubs.len(), 1);
        assert_eq!(loaded.hubs[0].offline_since_unix_ms, None);
        assert!(loaded.hubs[0].direct_hosts.is_none());
        save_with(&path, &loaded, None).unwrap();
        let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, older);
    }
}
