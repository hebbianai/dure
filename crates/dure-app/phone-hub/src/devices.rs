//! 페어링된 기기 목록. 파일 하나가 진실이다.
//!
//! # 왜 메모리에 캐시하지 않나
//!
//! 캐시하면 진실이 둘이 된다: 돌고 있는 허브가 켤 때 읽은 목록과, 설정 화면이
//! 방금 쓴 파일. 그 둘이 갈라지는 순간이 정확히 취소가 일어나는 순간이다 —
//! "기기를 지웠는데 계속 붙는다" 는 이 종류의 버그다.
//!
//! 그래서 연결마다 파일을 다시 읽는다. 몇백 바이트짜리 JSON 이고 연결은 사람이
//! 만드는 빈도로만 생기므로, 이 읽기가 비용이 되는 지점은 없다. 대신 등록과
//! 취소는 다음 연결부터 즉시 반영된다.
//!
//! # 왜 목록 전체를 다시 쓰나
//!
//! 추가만 하는 형식(append-only)이면 취소가 "지운다" 가 아니라 "지웠다고 적는다"
//! 가 되고, 그 기록을 못 읽으면 취소가 풀린다. 취소는 실패해도 안전한 쪽으로
//! 기울어야 하므로, 남길 것만 적고 통째로 바꿔 쓴다.

use super::identity::{
    self, DeviceToken, IdentityError, Redeemed, ServerKeyFacts, ServerKeySource,
};
use super::push::{AlertState, PushApi};
use super::trouble::{HubTrouble, ListStep, report};
use dure_hub_protocol::catalog::{DirectHost, MAX_DIRECT_HOSTS, MAX_DIRECT_HOSTS_BYTES};
use dure_hub_protocol::held_hosts::HeldHost;
use dure_hub_protocol::push::{PushGrant, PushSubscription};
use dure_hub_protocol::redemption::KnownAs;
use dure_hub_protocol::server_key::ServerKey;
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The backend and the app share this directory in the Dure home.
pub const HOME_DIRECTORY: &str = "phone-hub";

const DEVICES_FILE: &str = "hub-devices.json";

/// Held, exclusively, for each load-modify-save of the device list.
const WRITER_LOCK_FILE: &str = "hub-devices.lock";

/// 이 형식의 판. 모르는 판은 읽지 않는다 — 잘못 읽으면 등록된 기기를 조용히
/// 잃거나, 더 나쁘게는 취소한 기기를 되살린다.
const DEVICES_VERSION: u16 = 1;

/// How long a phone that redeemed a code may take to connect for the first
/// time ([`PairedDevice::is_abandoned`]). Long, because a phone can hold its
/// token and be away for days, and removing it then would undo a pairing.
const FIRST_CONNECTION_WITHIN_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// What a host answers a removal with that took effect and is not on the disk
/// yet ([`DeviceRegistry::is_saved`]). Whoever asked for it asks again.
pub const REMOVAL_UNSAVED: &str = "phone_hub_removal_unsaved";

/// How many removed devices the list remembers, the latest kept.
///
/// A phone removed longer ago than that hears "could not connect", as every
/// phone did before the hub remembered any.
const REMEMBERED_REMOVALS: usize = 64;

#[derive(Serialize, Deserialize)]
struct DevicesFile {
    hub_devices_version: u16,
    devices: Vec<DeviceToken>,
    /// [`DeviceList::removed`]. Absent from lists written before it. A build
    /// from before it drops it when it rewrites the list, which only means the
    /// phones removed until then are no longer told.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
}

/// The device list as one connection checks a greeting against it.
#[derive(Debug, Default)]
pub struct DeviceList {
    /// Every device registered now.
    pub devices: Vec<DeviceToken>,
    /// The SHA-256 of each token this hub removed ([`DeviceRegistry::revoke`]),
    /// oldest first, at most [`REMEMBERED_REMOVALS`].
    removed: Vec<String>,
}

impl DeviceList {
    /// Whether this hub removed the device that held `token`.
    ///
    /// Only then may the hub tell a phone that it was removed. A token it never
    /// knew says nothing about the phone: it may be on a copy of this hub's
    /// identity on another computer, or on a list that was lost (#1413).
    #[must_use]
    pub fn removed(&self, token: &str) -> bool {
        self.removed.contains(&token_digest(token))
    }

    /// Takes the devices `whom` names off the list, which remembers them.
    fn remove(&mut self, whom: impl Fn(&DeviceToken) -> bool) -> Vec<DeviceToken> {
        let devices = std::mem::take(&mut self.devices);
        let (removed, remaining): (Vec<_>, Vec<_>) = devices.into_iter().partition(whom);
        self.devices = remaining;
        for device in &removed {
            self.remember_removal(&device.token);
        }
        removed
    }

    fn remember_removal(&mut self, token: &str) {
        self.removed.push(token_digest(token));
        let forgotten = self.removed.len().saturating_sub(REMEMBERED_REMOVALS);
        self.removed.drain(..forgotten);
    }
}

/// Devices with no removal remembered.
impl From<Vec<DeviceToken>> for DeviceList {
    fn from(devices: Vec<DeviceToken>) -> Self {
        Self {
            devices,
            removed: Vec::new(),
        }
    }
}

/// The device `pairing_token` names among `devices`, while it is paired.
fn paired<'a>(
    pairing_token: &str,
    devices: &'a mut [DeviceToken],
) -> Result<&'a mut DeviceToken, IdentityError> {
    let id = identity::authenticate(pairing_token, devices).map(|device| device.device_id.clone());
    devices
        .iter_mut()
        .find(|device| Some(&device.device_id) == id.as_ref())
        .ok_or(IdentityError::Corrupt("Device pairing was revoked"))
}

/// Report that reading or writing the list failed, whoever asked for it.
fn failed_to(step: ListStep) -> impl Fn(&IdentityError) {
    move |error| {
        let errno = match error {
            IdentityError::Io(error) => error.raw_os_error(),
            _ => None,
        };
        report(HubTrouble::PairedPhones(step), errno, error);
    }
}

/// A removed token is kept only as this digest. It no longer opens anything,
/// but there is no reason to keep the secret itself.
pub(super) fn token_digest(token: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, token.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 화면이 보는 기기. 토큰은 여기 없다.
///
/// 토큰이 프런트엔드로 나가는 유일한 순간은 방금 만들어 QR 에 실을 때 하나뿐이다
/// (`register` 의 반환값). 목록 조회가 토큰을 함께 주면 그 값이 화면 상태와
/// 개발자 도구와 로그에 계속 살아 있게 된다.
///
/// The desktop app also reads it back from `phone_hub.devices`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PairedDevice {
    pub device_id: String,
    /// Whether a phone has ever connected. Older hubs do not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<bool>,
    pub label: String,
    /// When a phone used a one-time code, and whether it has connected since:
    /// the only sign that someone else used it first. Absent for a device
    /// registered when its code was drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeemed: Option<Redeemed>,
    /// Whether alerts reach the phone, and until when (#660). Absent from a
    /// computer that predates it. One this app cannot read is unknown, never
    /// a failed list.
    #[serde(
        default,
        deserialize_with = "AlertState::read_lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub alerts: Option<AlertState>,
    /// Who the phone said it is at the computer that drew its code, on a full
    /// Host's own hub (#2247): that computer removes it here with its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_as: Option<KnownAs>,
    /// The Hosts this phone is paired with by itself, so a computer asks
    /// each before it alerts the phone too (#2247).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_hosts: Vec<HeldHost>,
    /// Only the local app needs the key. The list also goes to the WebView.
    #[serde(skip)]
    pub server_key: Option<ServerKey>,
    #[serde(skip)]
    pub direct_hosts: Option<Vec<DirectHost>>,
    #[serde(default, skip_serializing_if = "ServerKeyFacts::is_empty")]
    pub servers: ServerKeyFacts,
    /// When it was paired. Absent for one paired before Dure kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_at_ms: Option<u64>,
    /// Whether the person allowed it to answer for them. Absent while no phone
    /// has connected as it, and from an earlier build's full Host's hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers_allowed: Option<bool>,
    /// The person chose Don't allow, so they are asked again only when they
    /// want to be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answers_declined: bool,
}

impl PairedDevice {
    /// Whether nobody holds this device's token, as far as this hub can tell:
    /// a code was redeemed for it long ago, and no phone ever connected with
    /// what that gave it.
    #[must_use]
    pub fn is_abandoned(&self, now_ms: u64) -> bool {
        self.redeemed.is_some_and(|redeemed| {
            !redeemed.connected
                && now_ms.saturating_sub(redeemed.at_ms) > FIRST_CONNECTION_WITHIN_MS
        })
    }
}

/// Now, by this computer's clock.
pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// 기기 목록 파일과 그 위의 쓰기 직렬화.
pub struct DeviceRegistry {
    path: PathBuf,
    /// The tokens, by digest, of devices removed here while the list could not be
    /// saved, as with a full disk. Nobody gets in by them while this process
    /// runs, and the next write that works leaves them out.
    unsaved: Mutex<Vec<String>>,
}

impl DeviceRegistry {
    pub(super) fn root(&self) -> &Path {
        self.path
            .parent()
            .expect("Device registry is constructed under a root")
    }

    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join(DEVICES_FILE),
            unsaved: Mutex::default(),
        }
    }

    fn unsaved(&self) -> MutexGuard<'_, Vec<String>> {
        self.unsaved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every device registered now. With no list file that is nobody, which is
    /// right for the Settings list and for adding or removing a device; whether
    /// a list exists at all is [`Self::recorded`]'s answer.
    pub fn load(&self) -> Result<Vec<DeviceToken>, IdentityError> {
        Ok(self.snapshot()?.devices)
    }

    /// The list to check one connection against. With no list file nobody is
    /// registered and nobody was removed.
    pub fn snapshot(&self) -> Result<DeviceList, IdentityError> {
        Ok(self.recorded()?.unwrap_or_default())
    }

    /// The list as written here, or `None` when there is no list file.
    ///
    /// Removing a device writes the list without it and never deletes the
    /// file, so a missing file means nothing was ever paired here, or the list
    /// moved away (the backend takes it, #1246) or was lost.
    pub fn recorded(&self) -> Result<Option<DeviceList>, IdentityError> {
        self.read().inspect_err(failed_to(ListStep::Read))
    }

    fn read(&self) -> Result<Option<DeviceList>, IdentityError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(IdentityError::Io(error)),
        };
        let file: DevicesFile = serde_json::from_slice(&bytes)
            .map_err(|_| IdentityError::Corrupt("The device list is not valid JSON"))?;
        if file.hub_devices_version != DEVICES_VERSION {
            return Err(IdentityError::Corrupt("Unsupported device list version"));
        }
        let mut list = DeviceList {
            devices: file.devices,
            removed: file.removed,
        };
        let unsaved = self.unsaved();
        if !unsaved.is_empty() {
            list.remove(|device| unsaved.contains(&token_digest(&device.token)));
        }
        Ok(Some(list))
    }

    /// 화면에 보여줄 목록.
    /// Every paired phone, with what Settings says of its alerts while the
    /// push service at `push_origin` is in use (None: no service to use).
    pub fn list(&self, push_origin: Option<&str>) -> Result<Vec<PairedDevice>, IdentityError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Ok(self
            .load()?
            .into_iter()
            .map(|device| PairedDevice {
                direct_hosts: self.direct_hosts(&device),
                connected: Some(device.has_connected()),
                answers_declined: device.answers_declined,
                answers_allowed: match device.answers_allowed_at_ms {
                    Some(_) => Some(true),
                    None => device.has_connected().then_some(false),
                },
                alerts: device.alert_state(now, push_origin),
                paired_at_ms: device
                    .redeemed
                    .map(|redeemed| redeemed.at_ms)
                    .or(device.paired_at_ms),
                device_id: device.device_id,
                label: device.label,
                redeemed: device.redeemed,
                known_as: device.known_as,
                held_hosts: device.held_hosts,
                server_key: device.server_key,
                servers: device.servers,
            })
            .collect())
    }

    /// 새 기기를 등록하고 그 토큰을 돌려준다.
    ///
    /// 돌려주는 값에 토큰이 들어 있는 유일한 자리다 — 호출부는 이것을 QR 에
    /// 실어 보내고 버려야 한다. 다시 물어볼 방법은 없다(파일에만 남는다).
    pub fn register(&self, label: String) -> Result<DeviceToken, IdentityError> {
        self.add(identity::mint_token(new_device_id()?, label)?)
    }

    /// Register the phone that redeemed a one-time code at `at_ms`, under the
    /// id the code reserved, with who it said it is elsewhere.
    pub(super) fn register_redeemed(
        &self,
        device_id: String,
        label: String,
        at_ms: u64,
        redemption: String,
        phone: &super::pairing_codes::Phone<'_>,
    ) -> Result<DeviceToken, IdentityError> {
        self.add(DeviceToken {
            redeemed: Some(Redeemed {
                at_ms,
                connected: false,
            }),
            redemption: Some(redemption),
            servers: ServerKeyFacts {
                source: phone.public_key.map(|_| ServerKeySource::Redemption),
                sends_server_key: phone.sends_server_key.then_some(true),
                ..ServerKeyFacts::default()
            },
            server_key: phone.public_key.cloned(),
            known_as: phone
                .known_as
                .filter(|known| known.is_well_formed())
                .cloned(),
            ..identity::mint_token(device_id, label)?
        })
    }

    fn add(&self, device: DeviceToken) -> Result<DeviceToken, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        list.devices.push(device.clone());
        // 파일에 남긴 뒤에 돌려준다. 순서가 반대면 저장에 실패했을 때 폰은
        // 재시작하면 죽는 토큰을 QR 로 받아 간다.
        self.save(&list)?;
        Ok(device)
    }

    /// Record the first connection. False means the device was removed
    /// before this connection acquired the same writer lock as withdrawal.
    pub fn record_connection(&self, device_id: &str) -> Result<bool, IdentityError> {
        self.record_greeting(device_id, None)
    }

    pub(super) fn record_greeting(
        &self,
        device_id: &str,
        sends_server_key: Option<bool>,
    ) -> Result<bool, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let Some(device) = list.devices.iter_mut().find(|d| d.device_id == device_id) else {
            return Ok(false);
        };
        let flag = sends_server_key.or(device.servers.sends_server_key);
        if device.has_connected() && device.servers.sends_server_key == flag {
            return Ok(true);
        }
        device.servers.sends_server_key = flag;
        match device.redeemed.as_mut() {
            Some(redeemed) => redeemed.connected = true,
            None => device.connected = true,
        }
        self.save(&list)?;
        Ok(true)
    }

    /// Only the computer asks, and only a one-time pairing may answer.
    pub fn ask_server_key(&self, device_id: &str, ask: bool) -> Result<bool, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let Some(device) = list.devices.iter_mut().find(|d| d.device_id == device_id) else {
            return Ok(false);
        };
        if ask && (device.redeemed.is_none() || device.server_key.is_some()) {
            return Ok(false);
        }
        if device.servers.needs_server_key != ask {
            device.servers.needs_server_key = ask;
            self.save(&list)?;
        }
        Ok(true)
    }

    pub(super) fn save_server_key(
        &self,
        token: &str,
        key: ServerKey,
    ) -> Result<bool, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let Ok(device) = paired(token, &mut list.devices) else {
            return Ok(false);
        };
        if device.redeemed.is_none() {
            return Ok(false);
        }
        let saved = match &device.server_key {
            Some(first) if first == &key => return Ok(true),
            Some(_) if device.servers.refused => return Ok(false),
            Some(_) => {
                device.servers.refused = true;
                false
            }
            None if !device.servers.needs_server_key => return Ok(false),
            None => {
                device.server_key = Some(key);
                device.servers.source = Some(ServerKeySource::Later);
                device.servers.needs_server_key = false;
                true
            }
        };
        self.save(&list)?;
        Ok(saved)
    }

    // Every connection reads the registry. Keep up to 256 KiB per phone
    // beside it, bound to the token even if a device id is reused.
    fn hosts_path(&self, device: &DeviceToken) -> PathBuf {
        self.root()
            .join(format!("direct-hosts-{}.json", token_digest(&device.token)))
    }

    /// A partial replacement could take a working server off the phone.
    pub fn save_direct_hosts(
        &self,
        device_id: &str,
        hosts: &[DirectHost],
    ) -> Result<bool, IdentityError> {
        if hosts.len() > MAX_DIRECT_HOSTS || !hosts.iter().all(DirectHost::is_well_formed) {
            return Ok(false);
        }
        let bytes =
            serde_json::to_vec(hosts).map_err(|_| IdentityError::Corrupt("Invalid server list"))?;
        if bytes.len() > MAX_DIRECT_HOSTS_BYTES {
            return Ok(false);
        }
        let _guard = self.writer()?;
        let list = self.snapshot()?;
        let Some(device) = list.devices.iter().find(|d| d.device_id == device_id) else {
            return Ok(false);
        };
        self.write_private(&self.hosts_path(device), &bytes)?;
        Ok(true)
    }

    pub(super) fn direct_hosts(&self, device: &DeviceToken) -> Option<Vec<DirectHost>> {
        let bytes = dure_private_files::read_owned_file(
            &self.hosts_path(device),
            MAX_DIRECT_HOSTS_BYTES as u64,
        )
        .ok()?;
        let rows: Vec<DirectHost> = serde_json::from_slice(&bytes).ok()?;
        (rows.len() <= MAX_DIRECT_HOSTS && rows.iter().all(DirectHost::is_well_formed))
            .then_some(rows)
    }

    fn forget_hosts(&self, removed: &[DeviceToken]) {
        for device in removed {
            // A missing file is normal. A failed unlink must never block revocation.
            let _ = std::fs::remove_file(self.hosts_path(device));
        }
    }

    /// The person allowed this phone to answer for them, or didn't. It stays
    /// paired either way. Only the app's main window decides it: it calls this
    /// for the phones of its own computer, and signs what it tells a full Host's
    /// hub, which calls this for that alone. No request of a phone does. False
    /// when no phone is known by it: it was removed, or its code was never read,
    /// and then whoever reads it is not whom the person allowed.
    pub fn decide_answers(&self, device_id: &str, allow: bool) -> Result<bool, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let Some(device) = list
            .devices
            .iter_mut()
            .find(|device| device.device_id == device_id && device.has_connected())
        else {
            return Ok(false);
        };
        let allowed_at = device.answers_allowed_at_ms.take();
        device.answers_allowed_at_ms = allow.then(|| allowed_at.unwrap_or_else(now_ms));
        device.answers_declined = !allow;
        self.save(&list)?;
        Ok(true)
    }

    /// 기기 하나를 지운다. 없던 기기면 `false` — 오류가 아니다. 취소 버튼을 두
    /// 번 누른 것은 실패가 아니다.
    ///
    /// The list remembers the removal ([`DeviceList::removed`]), so the hub can
    /// tell that phone it was removed.
    pub fn revoke(&self, device_id: &str) -> Result<Option<DeviceToken>, IdentityError> {
        let removed = self.remove(|device| device.device_id == device_id)?;
        Ok(removed.into_iter().next())
    }

    /// A legacy code registers a device before a phone sees it. Check and
    /// remove under the same writer lock as record_connection, so a stale
    /// screen cannot remove a phone that has since connected.
    pub(super) fn withdraw_unused(&self, device_id: &str) -> Result<bool, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let removed = list.remove(|device| {
            device.device_id == device_id && device.redeemed.is_none() && !device.has_connected()
        });
        if removed.is_empty() {
            return Ok(false);
        }
        self.save(&list)?;
        self.forget_hosts(&removed);
        Ok(true)
    }

    /// Remove every device, all in one write, and answer them.
    pub fn revoke_all(&self) -> Result<Vec<DeviceToken>, IdentityError> {
        self.remove(|_| true)
    }

    /// A list that can't be saved keeps nobody in: whoever is removed is refused
    /// from now on all the same ([`Self::unsaved`]).
    fn remove(
        &self,
        whom: impl Fn(&DeviceToken) -> bool,
    ) -> Result<Vec<DeviceToken>, IdentityError> {
        // Keep the writer until the removal is recorded on disk or in memory.
        let writer = self.writer();
        let mut list = self.snapshot()?;
        let removed = list.remove(whom);
        if removed.is_empty() && self.is_saved() {
            return Ok(removed);
        }
        if writer.is_err() || self.save(&list).is_err() {
            self.unsaved()
                .extend(removed.iter().map(|device| token_digest(&device.token)));
        }
        self.forget_hosts(&removed);
        Ok(removed)
    }

    /// Whether every removal made here is on the disk too. The next host would
    /// let in a device whose removal is not. Each further removal tries again,
    /// also of a device that is gone.
    #[must_use]
    pub fn is_saved(&self) -> bool {
        self.unsaved().is_empty()
    }

    /// Recheck pairing under the same writer lock as revocation. An older
    /// authenticated connection must never recreate a revoked subscription.
    ///
    /// A V1 request: a grant the phone handed over before is kept only while
    /// it still names the subscription (`push/record.rs`). Returns the device
    /// as stored.
    pub fn set_push(
        &self,
        pairing_token: &str,
        subscription: Option<PushSubscription>,
    ) -> Result<DeviceToken, IdentityError> {
        self.update_paired(pairing_token, |device| {
            device.push_api = device
                .push_api
                .as_ref()
                .map(|api| api.kept_for(subscription.as_ref()));
            subscription
        })
    }

    /// A V2 request: the subscription and the grant the phone handed over
    /// with it, or None when this computer refused it. The phone is a V2 one
    /// from now on, also with alerts off. Returns the device as stored.
    pub fn set_push_v2(
        &self,
        pairing_token: &str,
        subscription: Option<PushSubscription>,
        grant: Option<PushGrant>,
    ) -> Result<DeviceToken, IdentityError> {
        self.update_paired(pairing_token, |device| {
            let record = device.push_api.take().unwrap_or(PushApi::V2 {
                grant: None,
                registered: false,
            });
            let grant = grant.filter(|_| subscription.is_some());
            device.push_api = Some(record.handed(grant));
            // v1's: false for every V2 phone, so a host from before V2 sends
            // it nothing.
            device.registered = false;
            device.refused = false;
            subscription
        })
    }

    /// The phone `pairing_token` names is paired by itself with `hosts`, and
    /// with no other Host. One of another shape is left out
    /// ([`HeldHost::is_well_formed`]). Rechecked under the writer lock, as a
    /// subscription is ([`Self::set_push`]).
    pub fn hold_hosts(
        &self,
        pairing_token: &str,
        mut hosts: Vec<HeldHost>,
    ) -> Result<(), IdentityError> {
        hosts.retain(HeldHost::is_well_formed);
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let device = paired(pairing_token, &mut list.devices)?;
        if device.held_hosts == hosts {
            return Ok(());
        }
        device.held_hosts = hosts;
        self.save(&list)
    }

    /// The device `pairing_token` names, given the subscription `change`
    /// returns. The service has not answered about another subscription yet:
    /// what it took of the one before is not this one's. A phone sends the
    /// one it has again whenever it comes to the front, and that changes
    /// nothing.
    fn update_paired(
        &self,
        pairing_token: &str,
        change: impl FnOnce(&mut DeviceToken) -> Option<PushSubscription>,
    ) -> Result<DeviceToken, IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let device = paired(pairing_token, &mut list.devices)?;
        let subscription = change(device);
        if device.push != subscription {
            device.registered = false;
            device.refused = false;
            if let Some(PushApi::V2 { registered, .. }) = &mut device.push_api {
                *registered = false;
            }
        }
        device.push = subscription;
        let stored = device.clone();
        self.save(&list)?;
        Ok(stored)
    }

    /// Keep whether the push service took `subscription` over v1, if it is
    /// still the one this phone has: an answer about an older one says
    /// nothing. Nor does one about a phone that has since spoken V2 (other
    /// than one registered over v1 instead, `V1Fallback`): its v1
    /// `registered` stays false, so a host from before V2 sends it nothing.
    /// Taken, it is refused no more.
    pub fn note_registration(
        &self,
        device_id: &str,
        subscription: &PushSubscription,
        registered: bool,
    ) -> Result<(), IdentityError> {
        self.update_push(device_id, subscription, None, |device| {
            if !device.asked_by_computer() {
                return false;
            }
            let changed = device.registered != registered || (registered && device.refused);
            device.registered = registered;
            device.refused &= !registered;
            changed
        })
    }

    /// The push service refused `subscription` over v1, as it refuses a
    /// computer it does not list: Settings asks for a newer Dure on the
    /// phone (`DeviceToken::alert_state`).
    pub fn note_refusal(
        &self,
        device_id: &str,
        subscription: &PushSubscription,
    ) -> Result<(), IdentityError> {
        self.update_push(device_id, subscription, None, |device| {
            if !device.asked_by_computer() {
                return false;
            }
            let changed = device.registered || !device.refused;
            device.registered = false;
            device.refused = true;
            changed
        })
    }

    /// Keep whether the push service registered exactly `grant` for
    /// `subscription` over v2. A slow answer about an older grant, of a lower
    /// epoch, says nothing about the one the phone handed over since.
    pub fn note_v2_registration(
        &self,
        device_id: &str,
        subscription: &PushSubscription,
        grant: &PushGrant,
        registered: bool,
    ) -> Result<(), IdentityError> {
        self.update_push(device_id, subscription, Some(grant), |device| {
            let Some(PushApi::V2 {
                registered: held, ..
            }) = &mut device.push_api
            else {
                return false;
            };
            let changed = *held != registered;
            *held = registered;
            changed
        })
    }

    /// A V2 phone that the computer registered over v1 instead, with the
    /// custom service at `origin`, which serves no `/v2`: from now on its
    /// alerts go over v1 to that service, while it takes them.
    pub fn note_v1_fallback(
        &self,
        device_id: &str,
        subscription: &PushSubscription,
        grant: &PushGrant,
        origin: String,
    ) -> Result<(), IdentityError> {
        self.update_push(device_id, subscription, Some(grant), |device| {
            device.push_api = Some(PushApi::V1Fallback { origin });
            device.registered = true;
            true
        })
    }

    /// APNs may retire a token while the phone concurrently registers a new
    /// one. Remove only the exact registration the rejected send used. A V2
    /// phone stays one, with no grant.
    pub fn retire_push(
        &self,
        device_id: &str,
        rejected: &PushSubscription,
    ) -> Result<(), IdentityError> {
        self.update_push(device_id, rejected, None, |device| {
            device.push = None;
            device.registered = false;
            device.push_api = device.push_api.as_ref().map(|api| api.kept_for(None));
            true
        })
    }

    /// Changes the device only while it still holds exactly `subscription`,
    /// and, when `grant` is given, exactly that grant. `change` says whether
    /// it changed anything to save.
    fn update_push(
        &self,
        device_id: &str,
        subscription: &PushSubscription,
        grant: Option<&PushGrant>,
        change: impl FnOnce(&mut DeviceToken) -> bool,
    ) -> Result<(), IdentityError> {
        let _guard = self.writer()?;
        let mut list = self.snapshot()?;
        let Some(device) = list.devices.iter_mut().find(|device| {
            device.device_id == device_id
                && device.push.as_ref() == Some(subscription)
                && grant.is_none_or(|grant| {
                    matches!(&device.push_api, Some(PushApi::V2 { grant: Some(held), .. }) if held == grant)
                })
        }) else {
            return Ok(());
        };
        if change(device) {
            self.save(&list)?;
        }
        Ok(())
    }

    /// The writer lock, held until the returned file is dropped. A host that
    /// moves the whole list takes it too.
    ///
    /// Two writes overlapping must not leave one undone, least of all a
    /// revoke: a writer that loaded the list before the revoke and saved after
    /// it would bring the revoked device back. The lock is on a file, not in
    /// memory, so it holds between processes too: the desktop app and a hub
    /// hosted by the backend, or a host and the one it hands over to. Readers
    /// take no lock: each reads the one file whole, and a write replaces it
    /// atomically (`save`).
    pub fn writer(&self) -> Result<std::fs::File, IdentityError> {
        self.lock().inspect_err(failed_to(ListStep::Write))
    }

    fn lock(&self) -> Result<std::fs::File, IdentityError> {
        let lock = self.lock_file()?;
        lock.lock_exclusive()?;
        Ok(lock)
    }

    /// A paired request waits on its own thread only, with time left for
    /// removal and other writers between attempts.
    pub(crate) fn writer_until(
        &self,
        until: std::time::Instant,
    ) -> Result<Option<std::fs::File>, IdentityError> {
        let lock = self.lock_file()?;
        while let Some(left) = until.checked_duration_since(std::time::Instant::now()) {
            match lock.try_lock_exclusive() {
                Ok(()) => return Ok(Some(lock)),
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    std::thread::sleep(left.min(std::time::Duration::from_millis(20)))
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(None)
    }

    fn lock_file(&self) -> Result<std::fs::File, IdentityError> {
        std::fs::create_dir_all(self.root())?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        // On Windows it has the access list of the hub's folder. It holds
        // nothing.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        Ok(options.open(self.root().join(WRITER_LOCK_FILE))?)
    }

    /// Every writer saves the list it loaded under the writer lock, removals
    /// included, so no write forgets one.
    fn save(&self, list: &DeviceList) -> Result<(), IdentityError> {
        self.write(list).inspect_err(failed_to(ListStep::Write))
    }

    fn write(&self, list: &DeviceList) -> Result<(), IdentityError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(&DevicesFile {
            hub_devices_version: DEVICES_VERSION,
            devices: list.devices.clone(),
            removed: list.removed.clone(),
        })
        .map_err(|error| IdentityError::Generate(error.to_string()))?;
        self.write_private(&self.path, &body)?;
        // The list was read without these tokens.
        self.unsaved().retain(|token| !list.removed.contains(token));
        Ok(())
    }

    /// Atomically replace a private file in this registry's directory under the writer lock.
    pub(super) fn write_private(&self, path: &Path, body: &[u8]) -> Result<(), IdentityError> {
        let mut temporary = tempfile::Builder::new()
            .make_in(self.root(), dure_private_files::create_private_file)?;
        temporary.write_all(body)?;
        temporary.as_file().sync_all()?;
        // Not `persist`: on Windows it can't replace a file somebody reads.
        dure_private_files::replace_file(&temporary.into_temp_path(), path)?;
        Ok(())
    }
}

/// 새 기기 id. 난수인 이유: 이름이나 순번을 쓰면 같은 이름의 폰 두 대가 같은
/// id 를 갖고, 하나를 취소할 때 다른 하나가 함께 죽는다.
pub(super) fn new_device_id() -> Result<String, IdentityError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| {
        IdentityError::Generate(format!("Could not read random bytes: {error}"))
    })?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("device_{hex}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trouble::take_reported;

    const CHILD_ROOT: &str = "DURE_TEST_DEVICE_WRITER_ROOT";
    const CHILD_TOKEN: &str = "DURE_TEST_DEVICE_WRITER_TOKEN";
    const CHILD_DEVICE: &str = "DURE_TEST_DEVICE_WRITER_DEVICE";

    fn subscription() -> dure_hub_protocol::push::PushSubscription {
        dure_hub_protocol::push::PushSubscription {
            token: "ab".repeat(32).try_into().unwrap(),
            environment: dure_hub_protocol::push::ApnsEnvironment::Sandbox,
            preference: dure_hub_protocol::push::PushPreference::All,
            language: dure_hub_protocol::push::PushLanguage::Ko,
        }
    }

    /// The other process of the test below: a phone renewing its alerts and
    /// the push service retiring them, as fast as it can, until its pairing
    /// is revoked.
    #[test]
    #[ignore = "run by a_revoke_cannot_be_undone_by_a_push_write_in_another_process"]
    fn push_writer_in_another_process() {
        let (Some(root), Ok(token), Ok(device_id)) = (
            std::env::var_os(CHILD_ROOT),
            std::env::var(CHILD_TOKEN),
            std::env::var(CHILD_DEVICE),
        ) else {
            return;
        };
        let registry = DeviceRegistry::new(Path::new(&root));
        for _ in 0..10_000 {
            if registry.set_push(&token, Some(subscription())).is_err() {
                return;
            }
            registry.retire_push(&device_id, &subscription()).unwrap();
        }
        panic!("the device was never revoked");
    }

    /// A revoke interleaved with another process's `set_push` and
    /// `retire_push` never brings the device back: the writer lock holds
    /// between processes, as it must when the desktop app and the backend
    /// both reach one registry, or one host hands it to the next.
    #[test]
    fn a_revoke_cannot_be_undone_by_a_push_write_in_another_process() {
        for round in 0..20_u64 {
            let root = tempfile::tempdir().unwrap();
            let registry = DeviceRegistry::new(root.path());
            let device = registry.register("phone".into()).unwrap();
            let mut writer = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "devices::tests::push_writer_in_another_process",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(CHILD_ROOT, root.path())
                .env(CHILD_TOKEN, &device.token)
                .env(CHILD_DEVICE, &device.device_id)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5 + round % 7));

            assert!(registry.revoke(&device.device_id).unwrap().is_some());
            assert!(writer.wait().unwrap().success(), "round {round}");
            assert!(
                registry
                    .load()
                    .unwrap()
                    .iter()
                    .all(|paired| paired.device_id != device.device_id),
                "round {round}: the revoked device came back"
            );
        }
    }

    #[test]
    fn nothing_registered_is_an_empty_list_rather_than_an_error() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());

        assert_eq!(registry.load().unwrap(), Vec::new());
        assert_eq!(registry.list(None).unwrap(), Vec::new());
    }

    #[test]
    fn unreadable_server_lists_say_nothing() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        let path = registry.hosts_path(&phone);
        assert!(registry.save_direct_hosts(&phone.device_id, &[]).unwrap());
        assert_eq!(registry.direct_hosts(&phone), Some(Vec::new()));
        for bad in ["{", "[{}]", "null"] {
            std::fs::write(&path, bad).unwrap();
            assert!(registry.direct_hosts(&phone).is_none());
        }
        #[cfg(unix)]
        {
            let other = root.path().join("other");
            std::fs::rename(&path, &other).unwrap();
            std::fs::write(&other, "[]").unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(registry.direct_hosts(&phone).is_none());
        }
    }

    #[test]
    fn a_later_versions_server_key_costs_no_phone_its_pairing() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let redeemed = serde_json::json!({"at_ms":100,"connected":true});
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
        let file = serde_json::json!({"hub_devices_version":1, "devices":[
            {"device_id":"later", "token":"t", "label":"Phone", "redeemed":redeemed,
             "server_key":{"kind":"another"}, "servers":{"source":"another","refused":true}},
            {"device_id":"today", "token":"u", "label":"Phone", "redeemed":redeemed,
             "server_key":key, "servers":{"source":"redemption"}},
        ]});
        std::fs::write(&registry.path, serde_json::to_vec(&file).unwrap()).unwrap();
        let phones = registry.list(None).unwrap();
        assert_eq!(phones.len(), 2);
        assert!(phones[0].server_key.is_none() && phones[0].servers.refused);
        assert_eq!(phones[0].servers.source, None);
        assert!(phones[1].server_key.as_ref().unwrap().as_str() == key);
        assert_eq!(phones[1].servers.source, Some(ServerKeySource::Redemption));
        // What can't be read never counts as the key that came with the code.
        assert!(registry.ask_server_key("later", true).unwrap());
        assert!(registry.save_server_key("t", key.parse().unwrap()).unwrap());
        let phones = registry.list(None).unwrap();
        assert_eq!(phones[0].servers.source, Some(ServerKeySource::Later));
    }

    #[test]
    fn rewriting_an_untouched_pairing_adds_no_server_fields() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let original = serde_json::json!({
            "device_id":"device_1", "token":"t", "label":"Phone",
            "redeemed":{"at_ms":100,"connected":true}, "redemption":"digest",
            "paired_at_ms":100, "answers_allowed_at_ms":101
        });
        let file = serde_json::json!({"hub_devices_version":1, "devices":[original]});
        std::fs::write(&registry.path, serde_json::to_vec(&file).unwrap()).unwrap();
        registry.register("other".into()).unwrap();
        let rewritten: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&registry.path).unwrap()).unwrap();
        assert_eq!(rewritten["devices"][0], original);
    }

    #[test]
    fn a_registered_device_survives_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let minted = DeviceRegistry::new(root.path())
            .register("내 폰".into())
            .expect("등록된다");

        // 다른 인스턴스 — 앱을 껐다 켠 것과 같다.
        let reopened = DeviceRegistry::new(root.path());

        assert_eq!(reopened.load().unwrap(), vec![minted]);
    }

    /// 진실이 파일 하나여야 한다. 허브가 들고 있는 인스턴스와 설정 화면이 쓰는
    /// 인스턴스가 다른 목록을 보면, 그 순간이 정확히 취소가 일어나는 순간이다.
    #[test]
    fn one_instance_sees_what_another_just_wrote() {
        let root = tempfile::tempdir().unwrap();
        let listener_side = DeviceRegistry::new(root.path());
        let settings_side = DeviceRegistry::new(root.path());

        assert!(listener_side.load().unwrap().is_empty());
        let minted = settings_side.register("폰".into()).unwrap();

        assert_eq!(listener_side.load().unwrap(), vec![minted.clone()]);

        settings_side.revoke(&minted.device_id).unwrap();
        assert!(listener_side.load().unwrap().is_empty());
    }

    #[test]
    fn revoking_one_leaves_the_others() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("폰".into()).unwrap();
        let tablet = registry.register("태블릿".into()).unwrap();

        assert!(registry.revoke(&phone.device_id).unwrap().is_some());

        assert_eq!(registry.load().unwrap(), vec![tablet]);
    }

    /// The hub may tell a phone it was removed only when it removed it: not a
    /// device still on the list, not a token it never knew.
    #[test]
    fn the_list_remembers_the_devices_it_removed() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("폰".into()).unwrap();
        let tablet = registry.register("태블릿".into()).unwrap();

        assert!(registry.revoke(&phone.device_id).unwrap().is_some());

        let list = registry.snapshot().unwrap();
        assert!(list.removed(&phone.token));
        assert!(!list.removed(&tablet.token));
        assert!(!list.removed(&"A".repeat(43)));
    }

    /// A list written before the registration was kept reads as not
    /// registered, and a phone that is not is written as it was then.
    #[test]
    fn a_list_from_before_registrations_reads_as_not_registered() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("폰".into()).unwrap();
        registry
            .set_push(&phone.token, Some(subscription()))
            .unwrap();
        let path = root.path().join(DEVICES_FILE);
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(!before.contains("registered"), "{before}");
        assert!(!registry.load().unwrap()[0].registered);

        registry
            .note_registration(&phone.device_id, &subscription(), true)
            .unwrap();
        assert!(registry.load().unwrap()[0].registered);
        std::fs::write(&path, before).unwrap();
        assert!(registry.load().unwrap()[0].alerted().is_none());
    }

    /// A full disk, or a folder that can't be written to. The device is refused
    /// at once, and the first write that works saves that, whatever it was for.
    #[test]
    fn a_device_is_removed_also_while_the_list_cannot_be_saved() {
        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join(WRITER_LOCK_FILE);
        let written = || std::fs::read_to_string(root.path().join(DEVICES_FILE)).unwrap();
        let registry = DeviceRegistry::new(root.path());
        let gone = registry.register("gone".into()).unwrap();
        let kept = registry.register("kept".into()).unwrap();

        // No write begins while this is no file, whoever runs the test.
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        let _ = take_reported();
        assert_eq!(
            registry.revoke(&gone.device_id).unwrap(),
            Some(gone.clone())
        );
        let [(trouble, Some(_))] = take_reported()[..] else {
            panic!("one trouble, with the system's number");
        };
        assert_eq!(trouble, HubTrouble::PairedPhones(ListStep::Write));
        let list = registry.snapshot().unwrap();
        assert_eq!(list.devices, std::slice::from_ref(&kept));
        assert!(
            list.removed(&gone.token),
            "the phone hears that it was removed"
        );
        assert!(written().contains(&gone.token));
        assert_eq!(registry.revoke(&gone.device_id).unwrap(), None);
        assert!(!registry.is_saved());

        std::fs::remove_dir(&lock).unwrap();
        assert_eq!(registry.revoke(&gone.device_id).unwrap(), None);
        assert!(!written().contains(&gone.token));
        assert!(registry.is_saved());
        let reopened = DeviceRegistry::new(root.path()).snapshot().unwrap();
        assert_eq!(reopened.devices, [kept]);
        assert!(reopened.removed(&gone.token));
    }

    #[test]
    fn a_removal_that_cannot_be_saved_counts_at_once() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("phone".into()).unwrap();
        let original = root.path().join("original");

        // Make the destination unavailable after the list is read.
        let removed = registry.remove(|device| {
            std::fs::rename(&registry.path, &original).unwrap();
            std::fs::create_dir(&registry.path).unwrap();
            device.device_id == phone.device_id
        });
        assert!(removed.is_ok_and(|devices| devices == std::slice::from_ref(&phone)));
        assert!(!registry.is_saved());

        std::fs::rename(&registry.path, root.path().join("unavailable")).unwrap();
        std::fs::rename(original, &registry.path).unwrap();
        assert!(registry.snapshot().unwrap().removed(&phone.token));
        assert!(registry.load().unwrap().is_empty());

        assert!(registry.revoke(&phone.device_id).unwrap().is_none());
        assert!(registry.is_saved());
        assert!(DeviceRegistry::new(root.path()).load().unwrap().is_empty());
    }

    /// Every later write keeps what the list remembers, and the removed token
    /// itself is never written down.
    #[test]
    fn later_writes_keep_the_removals_and_only_their_digests() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("폰".into()).unwrap();
        let tablet = registry.register("태블릿".into()).unwrap();
        assert!(registry.revoke(&phone.device_id).unwrap().is_some());

        registry.register("노트북".into()).unwrap();
        registry
            .set_push(&tablet.token, Some(subscription()))
            .unwrap();
        registry
            .retire_push(&tablet.device_id, &subscription())
            .unwrap();
        assert!(registry.revoke(&phone.device_id).unwrap().is_none());

        assert!(registry.snapshot().unwrap().removed(&phone.token));
        let written = std::fs::read_to_string(root.path().join(DEVICES_FILE)).unwrap();
        assert!(!written.contains(&phone.token), "{written}");
    }

    /// The list stays small: the latest removals are the ones a phone may
    /// still come back with.
    #[test]
    fn only_the_latest_removals_are_remembered() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let mut removed = Vec::new();
        for _ in 0..=REMEMBERED_REMOVALS {
            let phone = registry.register("폰".into()).unwrap();
            assert!(registry.revoke(&phone.device_id).unwrap().is_some());
            removed.push(phone.token);
        }

        let list = registry.snapshot().unwrap();
        assert!(!list.removed(&removed[0]));
        assert!(removed[1..].iter().all(|token| list.removed(token)));
    }

    /// A list written before removals were remembered reads as one that
    /// remembers none.
    #[test]
    fn a_list_from_before_removals_were_remembered_still_reads() {
        let root = tempfile::tempdir().unwrap();
        let phone = identity::mint_token("device_1".into(), "폰".into()).unwrap();
        std::fs::write(
            root.path().join(DEVICES_FILE),
            serde_json::to_vec(&serde_json::json!({
                "hub_devices_version": DEVICES_VERSION,
                "devices": [&phone],
            }))
            .unwrap(),
        )
        .unwrap();

        let list = DeviceRegistry::new(root.path()).snapshot().unwrap();
        assert_eq!(list.devices, vec![phone.clone()]);
        assert!(!list.removed(&phone.token));
    }

    /// 취소 버튼을 두 번 누른 것은 실패가 아니다.
    #[test]
    fn revoking_an_unknown_device_says_nothing_changed_rather_than_failing() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        registry.register("폰".into()).unwrap();

        assert!(registry.revoke("device_없음").unwrap().is_none());
        assert_eq!(registry.load().unwrap().len(), 1);
    }

    #[test]
    fn two_devices_never_share_an_id_or_a_token() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());

        // 같은 이름을 준다 — 이름으로 id 를 만들면 여기서 겹친다.
        let first = registry.register("폰".into()).unwrap();
        let second = registry.register("폰".into()).unwrap();

        assert_ne!(first.device_id, second.device_id);
        assert_ne!(first.token, second.token);
        assert_eq!(registry.load().unwrap().len(), 2);
    }

    /// 목록 조회는 토큰을 주지 않는다. 주면 그 값이 화면 상태와 개발자 도구와
    /// 로그에 계속 살아 있게 된다.
    #[test]
    fn listing_devices_does_not_hand_out_their_tokens() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("내 폰".into()).unwrap();

        let mut listed = registry.list(None).unwrap();

        assert!(listed[0].paired_at_ms.take().is_some());
        assert_eq!(
            listed,
            vec![PairedDevice {
                connected: Some(false),
                device_id: phone.device_id,
                label: "내 폰".into(),
                redeemed: None,
                alerts: Some(AlertState::Off),
                known_as: None,
                held_hosts: Vec::new(),
                server_key: None,
                direct_hosts: None,
                servers: ServerKeyFacts::default(),
                paired_at_ms: None,
                answers_allowed: None,
                answers_declined: false,
            }]
        );
        let rendered = serde_json::to_string(&listed).unwrap();
        assert!(!rendered.contains(&phone.token), "{rendered}");
    }

    /// It holds for that phone alone, is kept, and goes with the pairing: the
    /// same phone paired anew is asked about anew.
    #[test]
    fn only_the_phone_the_person_allowed_may_answer() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        registry.register("Phone".into()).unwrap();
        let allowed = || -> Vec<Option<bool>> {
            let devices = DeviceRegistry::new(root.path()).list(None).unwrap();
            devices.into_iter().map(|one| one.answers_allowed).collect()
        };
        // Its code may never have been read, so nobody is asked about it.
        assert_eq!(allowed(), [None, None]);
        assert!(!registry.decide_answers(&phone.device_id, true).unwrap());
        for paired in registry.list(None).unwrap() {
            registry.record_connection(&paired.device_id).unwrap();
        }
        assert_eq!(allowed(), [Some(false), Some(false)]);
        assert!(registry.decide_answers(&phone.device_id, true).unwrap());
        assert_eq!(allowed(), [Some(true), Some(false)]);
        registry.revoke(&phone.device_id).unwrap();
        assert!(!registry.decide_answers(&phone.device_id, true).unwrap());
        assert_eq!(allowed(), [Some(false)]);
        let again = registry.register("Phone".into()).unwrap();
        registry.record_connection(&again.device_id).unwrap();
        assert_eq!(allowed(), [Some(false), Some(false)]);
    }

    /// The person is asked again, whichever way they had answered: a build that
    /// doesn't know the answer drops it, and never makes one.
    #[test]
    fn an_older_build_that_rewrites_the_list_drops_what_the_person_answered() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phones = ["Allowed", "Declined", "Not asked"].map(|label| {
            let phone = registry.register(label.into()).unwrap();
            registry.record_connection(&phone.device_id).unwrap();
            phone.device_id
        });
        registry.decide_answers(&phones[0], true).unwrap();
        registry.decide_answers(&phones[1], false).unwrap();
        let answers = || -> Vec<(Option<bool>, bool)> {
            let phones = registry.list(None).unwrap().into_iter();
            phones
                .map(|phone| (phone.answers_allowed, phone.answers_declined))
                .collect()
        };
        assert_eq!(
            answers(),
            [
                (Some(true), false),
                (Some(false), true),
                (Some(false), false)
            ]
        );

        // What the build before this one writes of the same list.
        let file = root.path().join(DEVICES_FILE);
        let mut list: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        for device in list["devices"].as_array_mut().unwrap() {
            let known = ["device_id", "label", "token"];
            let device = device.as_object_mut().unwrap();
            device.retain(|field, _| known.contains(&field.as_str()));
        }
        std::fs::write(&file, serde_json::to_vec(&list).unwrap()).unwrap();
        for phone in &phones {
            registry.record_connection(phone).unwrap();
        }
        assert_eq!(answers(), [(Some(false), false); 3]);
    }

    /// The whole list each time, kept with the phone and gone with it.
    #[test]
    fn a_phone_s_held_hosts_are_replaced_whole_and_only_while_it_is_paired() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        let other = registry.register("Other".into()).unwrap();
        let held = |box_id: &str| HeldHost {
            box_id: box_id.into(),
            device_id: "device_there".into(),
        };
        let listed = || -> Vec<Vec<HeldHost>> {
            let devices = registry.list(None).unwrap();
            devices
                .into_iter()
                .map(|device| device.held_hosts)
                .collect()
        };
        registry
            .hold_hosts(&phone.token, vec![held("ssh:a"), held(""), held("ssh:b")])
            .unwrap();
        assert_eq!(listed(), [vec![held("ssh:a"), held("ssh:b")], vec![]]);
        registry
            .hold_hosts(&phone.token, vec![held("ssh:c")])
            .unwrap();
        registry.hold_hosts(&other.token, vec![]).unwrap();
        assert_eq!(listed(), [vec![held("ssh:c")], vec![]]);
        registry.revoke(&phone.device_id).unwrap();
        assert!(
            registry
                .hold_hosts(&phone.token, vec![held("ssh:a")])
                .is_err()
        );
        assert_eq!(listed(), [vec![]]);
    }

    /// A phone can hold its token and stay away for days, and one that has
    /// connected, or was registered with its code, is never given up.
    #[test]
    fn only_a_phone_that_never_came_back_for_days_is_abandoned() {
        let now = 1_800_000_000_000;
        let device = |redeemed| PairedDevice {
            connected: None,
            device_id: "device_1".into(),
            label: "Phone".into(),
            redeemed,
            alerts: None,
            known_as: None,
            held_hosts: Vec::new(),
            server_key: None,
            direct_hosts: None,
            servers: ServerKeyFacts::default(),
            paired_at_ms: None,
            answers_allowed: None,
            answers_declined: false,
        };
        let redeemed = |ago_ms: u64, connected| {
            device(Some(Redeemed {
                at_ms: now - ago_ms,
                connected,
            }))
        };
        let week = FIRST_CONNECTION_WITHIN_MS;
        assert!(redeemed(week + 1, false).is_abandoned(now));
        assert!(!redeemed(week, false).is_abandoned(now));
        assert!(!redeemed(week * 9, true).is_abandoned(now));
        assert!(!device(None).is_abandoned(now));
        // A clock that was set back.
        assert!(!redeemed(0, false).is_abandoned(now - week * 2));
    }

    /// Lists written before one-time codes still read, and gain no code: only
    /// that the phone has connected, once it did.
    #[test]
    fn a_list_from_before_one_time_codes_reads_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let mut written = serde_json::json!({
            "hub_devices_version": 1,
            "devices": [{ "device_id": "device_1", "label": "Phone", "token": "t" }],
        });
        std::fs::write(
            root.path().join(DEVICES_FILE),
            serde_json::to_vec(&written).unwrap(),
        )
        .unwrap();

        assert!(registry.record_connection("device_1").unwrap());
        assert!(registry.record_connection("device_1").unwrap());
        assert!(!registry.record_connection("device_gone").unwrap());
        written["devices"][0]["connected"] = true.into();

        assert_eq!(registry.list(None).unwrap()[0].redeemed, None);
        let kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join(DEVICES_FILE)).unwrap())
                .unwrap();
        assert_eq!(kept, written);
    }

    /// 읽을 수 없는 파일을 빈 목록으로 취급하면 등록된 기기를 조용히 잃는다 —
    /// 그리고 다음 등록이 그 파일을 덮어써 되돌릴 수 없게 만든다.
    #[test]
    fn an_unreadable_list_is_named_rather_than_treated_as_empty() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(DEVICES_FILE), "{ 이건 JSON 이 아니다").unwrap();
        let registry = DeviceRegistry::new(root.path());

        let _ = take_reported();
        assert!(matches!(
            registry.load().unwrap_err(),
            IdentityError::Corrupt(_)
        ));
        let read = (HubTrouble::PairedPhones(ListStep::Read), None);
        assert_eq!(take_reported(), [read]);
        assert!(registry.register("폰".into()).is_err());
    }

    #[test]
    fn a_version_this_build_does_not_know_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(DEVICES_FILE),
            serde_json::to_vec(&serde_json::json!({
                "hub_devices_version": 999,
                "devices": [],
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(matches!(
            DeviceRegistry::new(root.path()).load().unwrap_err(),
            IdentityError::Corrupt(_)
        ));
    }

    /// It holds the tokens, which are worth as much as the private key.
    #[test]
    fn the_list_opens_for_this_account_only_also_where_a_wider_one_lay() {
        use crate::identity::tests::{let_others_read, opens_for_this_account_only};
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let list = root.path().join(DEVICES_FILE);
        registry.register("폰".into()).unwrap();
        assert!(opens_for_this_account_only(&list));

        let_others_read(&list);
        assert!(!opens_for_this_account_only(&list));
        registry.register("태블릿".into()).unwrap();
        assert!(opens_for_this_account_only(&list));
    }
}
