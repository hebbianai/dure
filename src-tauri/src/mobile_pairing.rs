//! 설정 → 모바일: QR 페어링을 이 앱 안에서.
//!
//! # 왜 `hmux pair`를 그대로 부르는가
//!
//! 페어링 규칙 — `authorized_keys` 한 줄의 정확한 모양, 토큰 증명, 설치 전에
//! 취소 기록을 먼저 쓰는 순서 — 은 전부 `hmux-cli` 안에 있고 진짜 sshd로
//! 검증돼 있다. 그걸 여기 다시 구현하면 같은 규칙이 두 벌이 된다.
//!
//! 2026-07-29에 이 저장소가 그 대가를 이미 치렀다: 강제 명령 문자열이 CLI와
//! 클라이언트에 각각 리터럴로 있었고, 강제 명령이 걸리는 서버에서는 클라이언트
//! 값이 버려지기 때문에 차이가 보이지 않았다. Tailscale SSH 호스트에서만
//! 터졌고, 원인을 찾는 데 한 세션이 걸렸다. 그래서 이 모듈은 프로세스를 띄우고
//! 그 출력을 옮기기만 한다.
//!
//! # 왜 스트리밍인가
//!
//! `hmux pair start`는 리스너를 열고 폰이 올 때까지 블록한다. 화면은 그 전에
//! QR을 그려야 하므로, 프로세스가 끝나기를 기다려 출력을 한 번에 받는 방식으로는
//! 만들 수 없다. `--print-payload`가 stdout에 찍는 한 줄을 읽어 이벤트로
//! 올리고, 프로세스는 그대로 살려 둔다.
//!
//! # 페이로드를 stdout으로 받는 것에 대해
//!
//! 이 페이로드에는 일회용 페어링 토큰이 들어 있다. `--print-payload`의 문서가
//! "스크롤백에 남는다"는 이유로 기본값을 끔으로 둔 것도 그래서다. 여기서 켜는
//! 것이 정당한 이유는 셋이다: 파이프가 이 프로세스와 앱 사이에서만 존재하고,
//! 어디에도 기록하지 않으며, 토큰 자체가 한 번만 쓰이고 TTL이 지나면 죽는다.
//! 그래도 로그에 남기지 않는다는 것은 코드로 지킨다 — 아래 어디에도 페이로드를
//! `eprintln!`이나 `log`로 흘리는 곳이 없다.

use crate::hub::removed_keys::{self, Records, Route, Row, Taken, Whose};
#[cfg(unix)]
use nix::ifaddrs::{getifaddrs, InterfaceAddress};
#[cfg(unix)]
use nix::net::if_::InterfaceFlags;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::net::Ipv4Addr;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use tauri::{Emitter as _, Manager as _};

/// 화면이 QR을 그리는 데 필요한 것.
#[derive(Clone, Debug, Serialize)]
pub struct PairingStarted {
    /// `hmux-pair:1?…` — QR에 그대로 넣는다.
    pub payload: String,
    /// 광고한 주소와 포트. 화면이 "폰이 여기로 옵니다"를 말할 수 있게.
    pub address: String,
    pub port: u16,
    pub ttl_seconds: u64,
}

/// 페어링이 끝났을 때. 성공이든 실패든 화면은 결과를 받아야 한다.
#[derive(Clone, Debug, Serialize)]
pub struct PairingFinished {
    pub ok: bool,
    /// CLI가 마지막으로 남긴 사람이 읽을 문장. 우리가 다시 쓰지 않는다 —
    /// 어느 서버가 왜 실패했는지는 CLI만 알고 있다.
    pub detail: String,
}

/// A server whose key removal or open connections could not be confirmed.
///
/// The UI owns the surrounding recovery copy, while hmux owns the concrete
/// server and transport failure that make the recovery actionable.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PairingRevokeFailure {
    pub name: String,
    pub failure: String,
    #[serde(default)]
    pub connection_only: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingRevokeReport {
    #[serde(default)]
    registry_busy: bool,
    hosts: Vec<PairingRevokeHost>,
}

#[derive(Debug, Deserialize)]
struct PairingRevokeHost {
    name: String,
    failure: Option<String>,
    #[serde(rename = "connectionWarning")]
    connection_warning: Option<String>,
    connections: Option<String>,
    removed: Option<bool>,
    #[serde(default)]
    skipped: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingStartRequest {
    pub(crate) address: String,
    pub(crate) port: u16,
    pub(crate) ttl_seconds: u64,
    pub(crate) ssh_host_ids: Vec<String>,
    pub(crate) remote_only: bool,
    /// 이 페어링을 기록할 신원. 허브가 방금 발급한 기기 id 를 그대로 넘긴다.
    ///
    /// 한 번의 짝짓기가 두 권한을 준다 — 허브 토큰과 서버들의
    /// `authorized_keys` 줄. 신원이 둘이면 화면의 삭제 버튼은 앞의 하나만
    /// 지우고, 뒤의 하나는 그것을 부를 이름이 이 컴퓨터에 없어 영영 남는다.
    #[serde(default)]
    pub(crate) device_id: Option<String>,
}

/// 돌고 있는 페어링 하나.
///
/// 한 번에 하나만 허용한다. 두 개가 동시에 돌면 각자 다른 토큰으로 다른 포트를
/// 듣게 되고, 사용자는 화면에 보이는 QR이 어느 쪽인지 알 수 없다. 새로 시작하면
/// 이전 것을 먼저 죽인다.
#[derive(Default)]
pub struct PairingProcess {
    running: Arc<Mutex<Option<Running>>>,
}

struct Running {
    child: Child,
    /// The device whose keys it records ([`PairingStartRequest::device_id`]).
    device_id: Option<String>,
}

impl PairingProcess {
    /// 돌고 있는 페어링을 멈춘다. 없으면 아무 일도 하지 않는다.
    ///
    /// `kill` 실패를 무시하는 이유: 이미 끝난 프로세스에 대한 실패이고, 그건
    /// 우리가 원하던 상태다. 살아 있는데 죽지 않는 경우는 다음 `wait`에서
    /// 드러난다.
    pub fn stop(&self) {
        self.stop_if(|_| true);
    }

    /// Stop the pairing started for `device_id`, and no other. Whether it was
    /// the one running.
    pub(crate) fn stop_for(&self, device_id: &str) -> bool {
        self.stop_if(|running| running.device_id.as_deref() == Some(device_id))
    }

    /// Whether the pairing started for `device_id` still runs: it may be giving
    /// its phone a key.
    pub(crate) fn runs_for(&self, device_id: &str) -> bool {
        self.inviting().as_deref() == Some(device_id)
    }

    /// The device whose pairing runs now.
    fn inviting(&self) -> Option<String> {
        let guard = self
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.as_ref().and_then(|running| running.device_id.clone())
    }

    fn stop_if(&self, which: impl FnOnce(&Running) -> bool) -> bool {
        let mut guard = self
            .running
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !guard.as_ref().is_some_and(which) {
            return false;
        }
        if let Some(mut running) = guard.take() {
            let _ = running.child.kill();
            let _ = running.child.wait();
        }
        true
    }
}

fn wait_for_child(running: &Arc<Mutex<Option<Running>>>) -> Option<std::process::ExitStatus> {
    loop {
        let mut guard = running.lock().unwrap_or_else(|error| error.into_inner());
        let child = &mut guard.as_mut()?.child;
        match child.try_wait() {
            Ok(Some(status)) => {
                guard.take();
                return Some(status);
            }
            Ok(None) => {}
            Err(_) => {
                guard.take();
                return None;
            }
        }
        drop(guard);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Listing and removal require a CLI that understands the current inventory.
pub(crate) fn resolve_hmux(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    resolve_cli(app, crate::hmux::resolve_independent_hmux_cli, Ok)
}

pub(crate) fn pairing_cli(
    app: &tauri::AppHandle,
) -> Result<(std::path::PathBuf, crate::hmux::PairingCapabilities), String> {
    resolve_cli(app, crate::hmux::resolve_independent_pairing_cli, |path| {
        crate::hmux::pairing_capabilities(&path).map(|supported| (path, supported))
    })
}

/// A read-only hint. Starting a code always checks the executable it will run.
#[tauri::command]
pub async fn mobile_pairing_supports_host_ids(app: tauri::AppHandle) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        pairing_cli(&app).map(|(_, supported)| supported.host_ids)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneAccess {
    pub(crate) device_id: String,
    pub(crate) hosts: Vec<ServerAccess>,
    /// The phone sent a key that this computer hasn't confirmed as recorded.
    #[serde(skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) key_pending: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ServerAccess {
    pub(crate) id: String,
    installed: bool,
    unconfirmed: bool,
    unmanaged: bool,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub(crate) grant: Option<crate::hub::phone_servers::GrantStatus>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessOutcome {
    Added,
    Removed,
    ConnectionsPending,
    Unmanaged,
    UpdateRequired,
    Unreachable,
    IdentityChanged,
    DestinationChanged,
    NotSent,
    Removing,
    KeyPending,
    KeyConflict,
}

pub(crate) const ACCESS_FAILED: &str = "hmux_pairing_access_failed";

fn access_command(app: &tauri::AppHandle, verb: &str) -> Result<(Command, bool), String> {
    let (binary, supported) = pairing_cli(app).map_err(|error| {
        if error.contains("hmux_independent_install_pairing_capability_unavailable")
            || error == "hmux_pairing_update_required"
        {
            "hmux_pairing_update_required"
        } else {
            ACCESS_FAILED
        }
    })?;
    if !supported.access {
        return Err("hmux_pairing_update_required".into());
    }
    let mut command = Command::new(binary);
    command
        .args(["pair", verb, "--json", "--inventory"])
        .arg(channel_inventory().map_err(|_| ACCESS_FAILED)?);
    Ok((command, supported.record))
}

pub(crate) fn access_report<T: serde::de::DeserializeOwned>(
    command: &mut Command,
) -> Result<T, String> {
    let output = command.output().map_err(|_| ACCESS_FAILED)?;
    if !output.status.success() {
        return Err(ACCESS_FAILED.into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| ACCESS_FAILED.into())
}

#[derive(Deserialize)]
struct AccessReport {
    devices: Vec<PhoneAccess>,
    #[serde(flatten)]
    inventory: crate::hub::phone_servers::InventoryReport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessList {
    devices: Vec<PhoneAccess>,
    server_keys: Option<bool>,
    /// The phone whose invitation still runs: it may be getting its key.
    #[serde(skip_serializing_if = "Option::is_none")]
    inviting: Option<String>,
}

/// Reads the projection only. No SSH probes or public keys go to the WebView.
#[tauri::command]
pub async fn mobile_pairing_access(app: tauri::AppHandle) -> Result<AccessList, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Before the records: one that ends in between is read again.
        let inviting = app.state::<PairingProcess>().inviting();
        let (mut command, record) = access_command(&app, "access")?;
        let AccessReport {
            mut devices,
            inventory,
        } = access_report(&mut command)?;
        let server_keys = if record {
            inventory.for_settings(&app, &mut devices)
        } else {
            Some(false)
        };
        Ok(AccessList {
            devices,
            server_keys,
            inviting,
        })
    })
    .await
    .map_err(|_| ACCESS_FAILED)?
}

pub(crate) const ACCESS_CHANGED: &str = "mobile-pairing-access-changed";

#[tauri::command]
pub async fn mobile_pairing_set_access(
    app: tauri::AppHandle,
    device_id: String,
    host_id: String,
    enabled: bool,
) -> Result<AccessOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = one_removal_at_a_time();
        let result = crate::hub::phone_servers::switch(&app, &device_id, &host_id, enabled, |on| {
            let (command, _) = access_command(&app, "set-access")?;
            set_access(command, &device_id, &host_id, on)
        });
        if !matches!(
            result,
            Ok(AccessOutcome::Removing | AccessOutcome::KeyPending | AccessOutcome::KeyConflict)
        ) {
            crate::hub::phone_servers::switched(&app, &device_id, &host_id);
        }
        // Another window might show another pairing of this key.
        let _ = app.emit(ACCESS_CHANGED, ());
        result
    })
    .await
    .map_err(|_| ACCESS_FAILED)?
}

pub(crate) fn set_access(
    mut command: Command,
    device_id: &str,
    host_id: &str,
    enabled: bool,
) -> Result<AccessOutcome, String> {
    #[derive(Deserialize)]
    struct Report {
        outcome: AccessOutcome,
    }
    command
        .arg(format!("--device-id={device_id}"))
        .arg(format!("--host-id={host_id}"))
        .args(["--set", if enabled { "on" } else { "off" }]);
    access_report::<Report>(&mut command).map(|report| report.outcome)
}

/// Prefer the verified installation. Never substitute the bundle for a broken
/// install. An override or bundle needs its own check against the selected file.
fn resolve_cli<T>(
    app: &tauri::AppHandle,
    installed: impl FnOnce() -> Result<Option<T>, String>,
    inspect: impl FnOnce(std::path::PathBuf) -> Result<T, String>,
) -> Result<T, String> {
    let explicit = std::env::var("HMUX_CLI")
        .ok()
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from);
    let triple = format!("hmux-{}", std::env::consts::ARCH);
    let resources = crate::app_resources::resource_dir(app).ok();
    let candidates = [
        resources.as_ref().map(|dir| dir.join("hmux")),
        resources.as_ref().map(|dir| dir.join(&triple)),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("hmux"))),
    ];
    select_hmux_binary(
        explicit,
        installed,
        candidates.into_iter().flatten(),
        inspect,
    )
}

fn select_hmux_binary<T>(
    explicit: Option<std::path::PathBuf>,
    installed: impl FnOnce() -> Result<Option<T>, String>,
    bundled_candidates: impl IntoIterator<Item = std::path::PathBuf>,
    inspect: impl FnOnce(std::path::PathBuf) -> Result<T, String>,
) -> Result<T, String> {
    if let Some(explicit) = explicit {
        return inspect(explicit);
    }
    if let Some(installed) = installed()? {
        return Ok(installed);
    }
    for candidate in bundled_candidates {
        if candidate.is_file() {
            return inspect(candidate);
        }
    }
    Err(
        "No compatible standalone Hmux installation or bundled Hmux executable was found. Install Hmux and try again."
            .to_string(),
    )
}

/// stdout 한 줄에서 페이로드를 뽑는다.
///
/// 접두사 매칭이 아니라 `strip_prefix`인 이유: CLI가 `payload: <값>`으로 찍고,
/// `contains`로 찾으면 값 안에 같은 문자열이 있을 때 잘못 자른다. 페이로드는
/// base64url과 점만으로 이루어지지만, 그 사실에 기대는 파서는 형식이 바뀌는 날
/// 조용히 틀린 값을 넘긴다.
pub fn payload_from_line(line: &str) -> Option<&str> {
    let value = line.trim().strip_prefix("payload: ")?;
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

/// 광고할 주소 후보. 화면의 네트워크 드롭다운이 이걸 그린다.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NetworkChoice {
    pub address: String,
    /// `en0`, `utun1` 같은 인터페이스 이름. 사용자가 무엇을 고르는지 알게.
    pub interface: String,
    /// 테일넷 주소로 보이는지. 화면이 "다른 망에서도 닿습니다"를 말할 수 있게.
    pub tailnet: bool,
}

/// 100.64.0.0/10 — CGNAT 대역이고 Tailscale이 쓰는 곳이다.
///
/// 이름으로 판별하지 않는 이유: 인터페이스 이름은 플랫폼마다 다르고(`utun1`,
/// `tailscale0`) 사용자가 바꿀 수도 있다. 대역은 Tailscale이 문서에 못박은
/// 값이라 더 안정적이다. 다만 이건 힌트일 뿐이라 틀려도 주소는 그대로 쓸 수
/// 있다 — 화면의 문구 하나가 달라질 뿐이다.
#[cfg(unix)]
fn looks_tailnet(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    first == 100 && (64..=127).contains(&second)
}

/// The IPv4 addresses this computer can offer a phone, tailnet addresses first.
///
/// Fails when the OS cannot list them, which is not the same as having none.
#[cfg(unix)]
pub fn network_choices() -> Result<Vec<NetworkChoice>, String> {
    getifaddrs()
        .map(choices_from)
        .map_err(|error| format!("Could not read this computer's network addresses: {error}"))
}

const NOT_ON_WINDOWS: &str = "On Windows, a phone reaches Dure through the relay only";

/// Windows offers a phone none of its addresses: it comes through the relay.
#[cfg(windows)]
pub fn network_choices() -> Result<Vec<NetworkChoice>, String> {
    Err(NOT_ON_WINDOWS.to_string())
}

/// The interface addresses a phone could reach. Apart from the tailnet ones they
/// keep the OS's order, because callers take the first that suits them.
///
/// Loopback is left out: a phone cannot come in there, and listing it would
/// suggest it can. The interface decides that, not the address, because WSL also
/// gives `lo` an address outside 127.0.0.0/8. IPv6 is left out for now: the QR
/// payload carries a dotted address unescaped (see `qr.rs`), so an address with
/// colons needs a new format.
#[cfg(unix)]
fn choices_from(addresses: impl Iterator<Item = InterfaceAddress>) -> Vec<NetworkChoice> {
    let mut choices: Vec<NetworkChoice> = addresses
        .filter(|entry| {
            entry.flags.contains(InterfaceFlags::IFF_UP)
                && !entry.flags.contains(InterfaceFlags::IFF_LOOPBACK)
        })
        .filter_map(|entry| {
            let address = entry.address?.as_sockaddr_in()?.ip();
            Some(NetworkChoice {
                address: address.to_string(),
                interface: entry.interface_name,
                tailnet: looks_tailnet(address),
            })
        })
        .collect();
    // 테일넷 주소를 위로. 이 목록을 여는 사람은 보통 "다른 망에서도 닿는 주소"를
    // 찾고 있고, 그게 이 화면이 존재하는 이유다.
    choices.sort_by_key(|choice| !choice.tailnet);
    choices
}

/// `hmux pair start` 에 넘길 인자.
///
/// # `--writable` 이 여기 있는 이유
///
/// 이 화면이 이 저장소의 유일한 페어링 경로이고, 여기서 `--writable` 을 빼면
/// 그 폰은 그 상자의 **모든 세션에서 영구히 관찰자**가 된다. sshd 가
/// `authorized_keys` 의 forced command 로 argv 를 갈아치우고, `mobile-gateway`
/// 의 `--role` 기본값이 `Observer` 이기 때문이다 — 폰이 무엇을 요청하든
/// 게이트웨이의 천장이 이긴다. 그 상태에서 앱의 "입력 켜기" 버튼은 눌러도
/// 아무 일이 일어나지 않고, 왜 안 되는지는 다시 짝짓기 전까지 고칠 수 없다.
///
/// 그래서 이 앱이 짝지어 주는 폰은 입력할 수 있다. 그 대가는 실재한다:
/// 컨트롤러 권한은 리스이고 Host 는 하나만 내주며 되찾을 방법이 없어서,
/// 폰이 쥐고 있는 동안 책상 앞의 사람은 그 터미널에 타이핑할 수 없다.
/// `mobile-gateway` 가 조용해진 상대의 리스를 놓아 주는 것이 그 시간을
/// "폰이 놓아 줄 때까지" 에서 "몇 분" 으로 바꾼다(`pairing/mod.rs` 의 플래그
/// 주석). 소유자가 2026-09-01 에 그 거래를 보고 선택한 결정이다.
///
/// 이미 짝지은 상자는 바뀌지 않는다 — forced command 는 그때 쓰인 줄이라,
/// 다시 짝지어야 반영된다.
fn pairing_arguments(request: &PairingStartRequest) -> Vec<String> {
    let mut arguments = vec![
        "--address".to_string(),
        request.address.clone(),
        "--port".to_string(),
        request.port.to_string(),
        "--ttl-seconds".to_string(),
        request.ttl_seconds.to_string(),
        "--print-payload".to_string(),
        "--writable".to_string(),
    ];
    if request.remote_only {
        arguments.push("--remote-only".to_string());
    }
    if let Some(id) = request.device_id.as_deref().filter(|id| !id.is_empty()) {
        arguments.push("--device-id".to_string());
        arguments.push(id.to_string());
    }
    arguments
}

pub(crate) fn channel_inventory() -> Result<std::path::PathBuf, String> {
    crate::app_channel::current()
        .map(|channel| channel.control_dir.join("agents.json"))
        .map_err(|error| format!("Could not locate the current server list: {error}"))
}

/// Keep the temporary file alive until Hmux has read the inventory and
/// printed the payload. Dropping it also covers a failed spawn or start.
fn prepare_pairing(
    command: &mut Command,
    request: &PairingStartRequest,
    supports_host_ids: bool,
    inventory: &std::path::Path,
) -> Result<Option<tempfile::NamedTempFile>, String> {
    if !supports_host_ids && !request.ssh_host_ids.is_empty() {
        return Err("hmux_pairing_update_required".to_string());
    }
    command.args(pairing_arguments(request));
    if !supports_host_ids {
        use std::io::Write as _;
        let empty = tempfile::NamedTempFile::new()
            .and_then(|mut file| {
                file.write_all(br#"{"sshHosts":[]}"#)?;
                Ok(file)
            })
            .map_err(|error| format!("Could not prepare an empty server list: {error}"))?;
        command.arg("--inventory").arg(empty.path());
        return Ok(Some(empty));
    }
    if inventory.as_os_str().is_empty() {
        return Err("No server list was specified".into());
    }
    command.arg("--inventory").arg(inventory);
    // A bare option selects none. Keep IDs opaque even if they start with '-'.
    if request.ssh_host_ids.is_empty() {
        command.arg("--host-ids");
    } else {
        command.args(
            request
                .ssh_host_ids
                .iter()
                .map(|id| format!("--host-ids={id}")),
        );
    }
    Ok(None)
}

/// 페어링을 시작하고, 페이로드를 받으면 그것을 돌려준다.
///
/// 프로세스는 계속 살아 있다 — 폰이 오기를 기다리는 중이다. 결과는
/// `mobile-pairing-finished` 이벤트로 나중에 온다.
///
/// Not a command: its payload lets a phone into the person's servers, and no
/// window asks for one alone: `hub_pairing_offer` starts it, for full windows
/// (`full_window.rs`).
pub async fn mobile_pairing_start(
    app: tauri::AppHandle,
    request: PairingStartRequest,
) -> Result<PairingStarted, String> {
    // It waits for the phone on an open port, which Windows never gets (#1954).
    if cfg!(windows) {
        return Err(NOT_ON_WINDOWS.to_string());
    }
    let state = app.state::<PairingProcess>();
    // 새로 시작하기 전에 이전 것을 반드시 죽인다. 두 리스너가 동시에 돌면
    // 화면의 QR이 어느 쪽 토큰인지 알 수 없다.
    state.stop();

    let (binary, supported) = pairing_cli(&app)?;
    let mut command = Command::new(&binary);
    command.arg("pair").arg("start");
    let _empty = prepare_pairing(
        &mut command,
        &request,
        supported.host_ids,
        &channel_inventory()?,
    )?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start hmux pair: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Could not read the output of hmux pair".to_string())?;

    let handle = app.clone();
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut sent = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !sent {
                if let Some(payload) = payload_from_line(&line) {
                    // 이 줄만 채널로 보내고 나머지는 흘린다. QR을 그리는 데
                    // 필요한 것은 이 한 줄뿐이고, 나머지 출력은 사람이 읽으라고
                    // 만든 문장이라 화면이 다시 쓸 이유가 없다.
                    let _ = sender.send(payload.to_string());
                    sent = true;
                    continue;
                }
            }
            // 페이로드 줄은 여기 도달하지 않는다 — 위에서 `continue`한다.
            // 나머지 줄은 버린다: 로그로 흘리면 다음 사람이 `--print-payload`를
            // 켠 채 이 경로를 재사용했을 때 토큰이 로그에 남는다.
            let _ = line;
        }
    });

    // 페이로드 줄은 QR을 그리기 직전에 찍히므로 바로 온다. 시간 제한을 두는
    // 이유는 바이너리가 다른 이유로 죽었을 때 화면이 영원히 도는 것을 막기
    // 위해서다.
    let payload = receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .map_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                use std::io::Read as _;
                let _ = pipe.read_to_string(&mut stderr);
            }
            let detail = stderr.trim();
            if detail.is_empty() {
                "hmux pair did not produce a QR code".to_string()
            } else {
                format!("hmux pair did not produce a QR code: {detail}")
            }
        })?;

    let stderr = child.stderr.take();
    *app.state::<PairingProcess>()
        .running
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(Running {
        child,
        device_id: request.device_id,
    });

    // 끝날 때를 지켜보다 화면에 알린다. 이 스레드가 없으면 페어링이 성공해도
    // 화면은 QR을 계속 띄운 채 남는다.
    //
    // 자식을 상태에서 꺼내 와서 기다린다: 락을 쥔 채 `wait`하면 그동안
    // `stop()`이 막히고, 화면을 닫아도 프로세스가 안 죽는다.
    let watcher = handle;
    std::thread::spawn(move || {
        let Some(status) = wait_for_child(&watcher.state::<PairingProcess>().running) else {
            return;
        };
        let mut detail = String::new();
        if let Some(mut pipe) = stderr {
            use std::io::Read as _;
            let _ = pipe.read_to_string(&mut detail);
        }
        crate::hub::phone_servers::changed(&watcher);
        let _ = watcher.emit(ACCESS_CHANGED, ());
        let _ = watcher.emit(
            "mobile-pairing-finished",
            PairingFinished {
                ok: status.success(),
                detail: detail.trim().to_string(),
            },
        );
    });

    Ok(PairingStarted {
        payload,
        address: request.address,
        port: request.port,
        ttl_seconds: request.ttl_seconds,
    })
}

/// QR 한 장을 그릴 수 있는 최소 정보.
///
/// SVG나 PNG가 아니라 매트릭스를 넘기는 이유: 그리는 쪽이 웹뷰라 테마·크기·여백을
/// 화면이 정하는 게 맞고, 서버가 이미 색을 칠한 이미지를 보내면 다크/라이트 전환에
/// 이미지가 따라오지 못한다. 인코딩(어려운 부분)은 여기서, 그리기(쉬운 부분)는
/// 저기서.
#[derive(Clone, Debug, Serialize)]
pub struct QrMatrix {
    /// 한 변의 모듈 수. 행 길이이자 열 길이다.
    pub size: usize,
    /// 왼쪽 위부터 행 우선. `true`가 어두운 모듈이다.
    pub modules: Vec<bool>,
}

/// 페이로드를 QR 매트릭스로.
///
/// 여백(quiet zone)은 넣지 않는다 — 사양이 요구하는 4모듈이지만, 그건 그리는
/// 쪽이 패딩으로 주는 게 낫다. 매트릭스에 흰 테두리를 넣어 보내면 화면이 그
/// 두께를 조절할 수 없고, 여백 없는 QR은 스캐너가 못 읽는다는 사실을 화면 쪽이
/// 모르게 된다.
#[tauri::command]
pub fn mobile_pairing_qr(payload: String) -> Result<QrMatrix, String> {
    // `EcLevel::M`: hmux-cli의 터미널 렌더와 같은 값이다. 두 곳이 다른 정정
    // 수준을 쓰면 같은 페이로드가 다른 크기의 심볼이 되고, "노트북 화면에서는
    // 읽히는데 설정 화면에서는 안 읽힌다"는 재현 안 되는 신고가 된다.
    let code = qrcode::QrCode::with_error_correction_level(&payload, qrcode::EcLevel::M)
        .map_err(|error| format!("Could not encode the payload as a QR code: {error}"))?;
    let size = code.width();
    let modules = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    Ok(QrMatrix { size, modules })
}

/// 광고할 수 있는 주소 목록.
#[tauri::command]
pub fn mobile_pairing_networks() -> Result<Vec<NetworkChoice>, String> {
    network_choices()
}

/// The pairings whose server keys go with the device `device_id`, which was
/// removed at `removed_at_ms`: every one the same phone had then. None for a
/// device only the hub knew.
pub(crate) fn ssh_pairings_of_phone(
    app: &tauri::AppHandle,
    device_id: &str,
    removed_at_ms: u64,
) -> Result<Vec<String>, String> {
    let _guard = one_removal_at_a_time();
    let listing = listed_pairings(&resolve_hmux(app)?)?;
    phone_pairings_from(&listing, device_id, removed_at_ms)
}

pub(crate) fn phone_pairings_from(
    listing: &str,
    device_id: &str,
    removed_at_ms: u64,
) -> Result<Vec<String>, String> {
    ssh_pairings_of_device(
        listing,
        device_id,
        KeysOf::ThePhone {
            until_ms: removed_at_ms,
        },
    )
}

/// Remove the keys of the other pairings the phone `device_id` had from the
/// servers they were on when it was removed. One that Hmux lists no more is done.
///
/// They are named one by one, and not by their phone: it may be paired again by
/// the time a server can be reached, and keeps the keys of that.
pub(crate) fn revoke_ssh_pairings(
    app: &tauri::AppHandle,
    device_id: &str,
    forget_unreachable: bool,
) -> Result<Taken, String> {
    let hmux = HmuxRecords::of(app)?;
    let _one_at_a_time = one_removal_at_a_time();
    let result = removed_keys::take_in(app, &hmux, device_id, Whose::Others, forget_unreachable);
    let _ = app.emit(ACCESS_CHANGED, ());
    result.map_err(KeyRemovalError::message)
}

/// Take back the invite drawn for `device_id`: stop it if it still waits, and
/// remove the keys it gave. The same phone's other pairings stay.
pub(crate) fn take_back_ssh_invite(
    app: &tauri::AppHandle,
    device_id: &str,
    forget_unreachable: bool,
) -> Result<Taken, String> {
    let hmux = HmuxRecords::of(app)?;
    let again = std::cell::Cell::new(false);
    let _one_at_a_time = one_removal_at_a_time();
    let result = remove_keys_and_invite(
        || {
            let taken =
                removed_keys::take_in(app, &hmux, device_id, Whose::Own, forget_unreachable)?;
            again.set(taken.again);
            Ok(taken.left)
        },
        || app.state::<PairingProcess>().stop_for(device_id),
    );
    let _ = app.emit(ACCESS_CHANGED, ());
    result.map(|left| Taken {
        left,
        again: again.get(),
    })
}

/// The records of the installed Hmux.
struct HmuxRecords<S> {
    binary: std::path::PathBuf,
    /// The app's list of servers.
    inventory: std::path::PathBuf,
    /// The Hmux that can switch one server, which is asked for only then.
    switches: S,
}

impl HmuxRecords<()> {
    fn of(
        app: &tauri::AppHandle,
    ) -> Result<HmuxRecords<impl Fn() -> Result<std::path::PathBuf, String> + '_>, String> {
        Ok(HmuxRecords {
            binary: resolve_hmux(app)?,
            inventory: channel_inventory()?,
            switches: || {
                let (binary, supported) = pairing_cli(app)?;
                let can = supported.access.then_some(binary);
                can.ok_or_else(|| "hmux_pairing_update_required".into())
            },
        })
    }
}

impl<S: Fn() -> Result<std::path::PathBuf, String>> Records for HmuxRecords<S> {
    fn list(&self) -> Result<String, String> {
        listed_pairings(&self.binary)
    }

    fn revoke(
        &self,
        id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, KeyRemovalError> {
        remove_each(&[id.to_string()], forget_unreachable, |id| {
            let mut command = Command::new(&self.binary);
            command.arg("pair").arg("revoke").arg(id).arg("--json");
            if self.inventory.is_file() {
                command.arg("--inventory").arg(&self.inventory);
            }
            if forget_unreachable {
                command.arg("--forget-unreachable");
            }
            command.output()
        })
    }

    /// The server as Hmux recorded it, in a list of its own: it may be gone from
    /// the app's list, or have another address there by now. Only how to sign in
    /// is taken from that, while it still names the same server.
    fn off(&self, id: &str, row: &Row) -> Result<AccessOutcome, String> {
        use std::io::Write as _;
        let now = saved_servers(&self.inventory)
            .unwrap_or_default()
            .into_iter()
            .find(|server| server.id == row.id && server.route() == row.route());
        let server = SavedServer {
            id: row.id.clone(),
            name: row.name.clone(),
            route: row.route(),
            auth: now
                .as_ref()
                .map_or_else(|| Some(row.auth.clone()), |now| now.auth.clone()),
            key_path: now.map_or_else(|| row.key_path.clone(), |now| now.key_path),
        };
        let mut list = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
        serde_json::to_writer(&mut list, &serde_json::json!({ "sshHosts": [server] }))
            .map_err(|error| error.to_string())?;
        list.flush().map_err(|error| error.to_string())?;
        let mut command = Command::new((self.switches)()?);
        command
            .args(["pair", "set-access", "--json", "--inventory"])
            .arg(list.path());
        set_access(command, id, &row.id, false)
    }
}

/// A server in the app's list, as far as it says where the server is.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedServer {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(flatten)]
    route: Route,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_path: Option<String>,
}

impl SavedServer {
    /// As Hmux reads it: a blank alias is none.
    fn route(&self) -> Route {
        let alias = self.route.ssh_config_alias.as_deref().map(str::trim);
        Route {
            ssh_config_alias: alias.filter(|name| !name.is_empty()).map(str::to_string),
            ..self.route.clone()
        }
    }
}

fn saved_servers(inventory: &std::path::Path) -> Option<Vec<SavedServer>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Saved {
        ssh_hosts: Vec<SavedServer>,
    }
    let saved = std::fs::read(inventory).ok()?;
    let saved: Saved = serde_json::from_slice(&saved).ok()?;
    Some(saved.ssh_hosts)
}

/// Where the app's list has the server `host_id` now.
pub(crate) fn server_route(inventory: &std::path::Path, host_id: &str) -> Option<Route> {
    let servers = saved_servers(inventory)?;
    let server = servers.iter().find(|server| server.id == host_id)?;
    Some(server.route())
}

/// A removal lists the records first. Of two that list the same one, the
/// second would fail to find it once the first is done.
pub(crate) fn one_removal_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static REMOVALS: Mutex<()> = Mutex::new(());
    REMOVALS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Which keys go with a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeysOf {
    /// Those of every pairing the same phone had at `until_ms`, in Unix
    /// milliseconds: the person removed it then, and may have paired it again
    /// since.
    ThePhone { until_ms: u64 },
    /// Those this one pairing gave. The same phone may be paired under another
    /// device.
    ThisPairing,
}

#[derive(Debug)]
pub(crate) enum KeyRemovalError {
    RegistryBusy,
    Other(String),
}

impl From<String> for KeyRemovalError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl KeyRemovalError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::RegistryBusy => "Hmux is still updating the paired device list".into(),
            Self::Other(message) => message,
        }
    }
}

/// The keys first: `hmux pair revoke` waits for an installation that is under
/// way. Stopped halfway, its key could still land after the removal. One that
/// began between the two left its record first, so the second look finds it.
fn remove_keys_and_invite(
    remove: impl Fn() -> Result<Vec<PairingRevokeFailure>, KeyRemovalError>,
    stop: impl FnOnce() -> bool,
) -> Result<Vec<PairingRevokeFailure>, String> {
    let removed = remove();
    // Only a held registry lease can mean we are waiting for an installation.
    // Otherwise retire the invite even if the lookup failed.
    if matches!(removed, Err(KeyRemovalError::RegistryBusy)) || !stop() {
        return removed.map_err(KeyRemovalError::message);
    }
    let removed = removed.map_err(KeyRemovalError::message)?;
    // The first pass may have removed the key and forgotten the pairing.
    // Its connection warnings still belong to this removal.
    let mut left = remove().map_err(KeyRemovalError::message)?;
    left.extend(removed.into_iter().filter(|row| row.connection_only));
    Ok(left)
}

/// Those of `pairings` that `listing` still has.
pub(crate) fn pairings_listed(listing: &str, pairings: &[String]) -> Result<Vec<String>, String> {
    let mut listed = Vec::new();
    for id in pairings {
        listed.extend(ssh_pairings_of_device(listing, id, KeysOf::ThisPairing)?);
    }
    Ok(listed)
}

/// Ask `revoke` for each of `pairings`, also after one that a server kept, and
/// answer every server that keeps a key, once.
fn remove_each(
    pairings: &[String],
    forget_unreachable: bool,
    revoke: impl Fn(&str) -> std::io::Result<std::process::Output>,
) -> Result<Vec<PairingRevokeFailure>, KeyRemovalError> {
    let mut all_failures: Vec<PairingRevokeFailure> = Vec::new();
    for id in pairings {
        let revoked =
            revoke(id).map_err(|error| format!("Could not delete the server key: {error}"))?;
        let failures = pairing_revoke_failures(&String::from_utf8_lossy(&revoked.stdout))?;
        // Hmux says so too when a server keeps a key, and keeps its record.
        let explained = !forget_unreachable && failures.iter().any(|row| !row.connection_only);
        for failure in failures {
            if !all_failures.iter().any(|known| {
                known.name == failure.name && known.connection_only == failure.connection_only
            }) {
                all_failures.push(failure);
            }
        }
        if !revoked.status.success() && !explained {
            return Err(format!(
                "Hmux exited without a per-server key deletion result ({})",
                revoked.status
            )
            .into());
        }
    }
    Ok(all_failures)
}

/// What [`list_pairings`] prints.
pub(crate) fn listed_pairings(binary: &std::path::Path) -> Result<String, String> {
    let listing = list_pairings(binary)
        .map_err(|error| format!("Could not read the paired device list: {error}"))?;
    if !listing.status.success() {
        return Err(format!(
            "Could not read the paired device list: {}",
            String::from_utf8_lossy(&listing.stderr).trim()
        ));
    }
    String::from_utf8(listing.stdout)
        .map_err(|error| format!("Could not read the paired device list: {error}"))
}

/// `hmux pair list --json`. Only the ids are read here, so the servers' keys
/// are not checked, which would ask OpenSSH about each one. An installed hmux
/// from before `--no-key-check` refuses it and is asked again without it.
fn list_pairings(binary: &std::path::Path) -> std::io::Result<std::process::Output> {
    let list = |skip_key_check: bool| {
        let mut command = Command::new(binary);
        command.arg("pair").arg("list");
        if skip_key_check {
            command.arg("--no-key-check");
        }
        command.arg("--json").output()
    };
    let listing = list(true)?;
    if !listing.status.success()
        && String::from_utf8_lossy(&listing.stderr).contains("--no-key-check")
    {
        return list(false);
    }
    Ok(listing)
}

fn pairing_revoke_failures(report: &str) -> Result<Vec<PairingRevokeFailure>, KeyRemovalError> {
    let report: PairingRevokeReport = serde_json::from_str(report).map_err(|error| {
        format!("Could not read the Hmux per-server key deletion result: {error}")
    })?;
    if report.registry_busy {
        return Err(KeyRemovalError::RegistryBusy);
    }
    Ok(report
        .hosts
        .into_iter()
        .filter_map(|host| {
            let connection_only = host.failure.is_none();
            let failure = host.failure.or(host.connection_warning).or_else(|| {
                // A local Hmux from before connection receipts.
                (host.removed.is_some() && !host.skipped && host.connections.is_none())
                    .then(|| "Hmux could not check this connection".into())
            })?;
            Some(PairingRevokeFailure {
                name: host.name,
                failure,
                connection_only,
            })
        })
        .collect())
}

/// 이 기기를 지울 때 함께 거둬야 할 짝짓기 기록 전부.
///
/// **한 줄이 아니라 한 폰이 단위다.** 짝짓기는 서버마다 `authorized_keys` 한
/// 줄을 심고, 같은 폰이 다시 짝지으면 줄이 하나 더 늘어난다. 그래서 id 하나만
/// 지우면 폰은 앞선 짝짓기의 키로 그대로 들어간다 — 사용자가 본 "삭제"는
/// 절반만 일어난 셈이고, 실제로 그렇게 쌓여 있었다(Gate1 7줄, artrooms-dev
/// 5줄, 2026-09-05).
///
/// 같은 폰인지는 공개키 지문으로 안다. 폰이 짝짓기마다 새 키를 만들던 동안의
/// 기록은 지문이 서로 달라 여기서 묶이지 않는다 — 그 시절 것은 사람이
/// `hmux pair revoke` 로 거둬야 한다.
///
/// 목록에 없는 id 는 빈 결과다: 허브에만 등록된 기기와, 이 화면이 생기기 전에
/// 짝지은 기기가 그렇다. 지울 것이 없다는 뜻이지 실패가 아니다.
fn ssh_pairings_of_device(
    listing: &str,
    device_id: &str,
    reach: KeysOf,
) -> Result<Vec<String>, String> {
    let listing = serde_json::from_str::<serde_json::Value>(listing)
        .map_err(|error| format!("Could not parse the paired device list: {error}"))?;
    let devices = listing
        .get("devices")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "The paired device list is missing its devices array".to_string())?;
    let field = |device: &serde_json::Value, name: &str| {
        device
            .get(name)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let Some(target) = devices
        .iter()
        .find(|device| field(device, "device_id").as_deref() == Some(device_id))
    else {
        return Ok(Vec::new());
    };
    // 지문이 비어 있는 기록은 자기 자신하고만 묶는다. 빈 값끼리 같다고 보면
    // 서로 무관한 폰들을 한꺼번에 지우게 된다.
    let phone = match reach {
        KeysOf::ThisPairing => None,
        KeysOf::ThePhone { until_ms } => field(target, "fingerprint")
            .filter(|value| !value.is_empty())
            .map(|fingerprint| (fingerprint, until_ms)),
    };
    let paired_at = |device: &serde_json::Value| {
        let at = device.get("paired_at_unix_ms");
        at.and_then(serde_json::Value::as_u64)
    };
    Ok(devices
        .iter()
        .filter(|device| {
            let same = phone.as_ref().is_some_and(|(fingerprint, until_ms)| {
                field(device, "fingerprint").as_ref() == Some(fingerprint)
                    && paired_at(device).is_some_and(|at| at <= *until_ms)
            });
            same || field(device, "device_id").as_deref() == Some(device_id)
        })
        .filter_map(|device| field(device, "device_id"))
        .collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn access_errors_keep_command_output_out_of_the_webview() {
        for script in [
            "echo private-detail >&2; exit 1",
            "echo '\"private-detail\"'",
        ] {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let error = access_report::<bool>(&mut command).unwrap_err();
            assert!(!error.contains("private-detail"));
        }
    }

    #[test]
    fn access_for_settings_drops_inventory_and_untrusted_key_fields() {
        use serde_json::json;
        let report: AccessReport = serde_json::from_value(json!({
            "inventory": [{"id":"one","name":"demo","host":"demo.example.com","port":22,"user":"demo",
                "destinationSha256":"redacted"}],
            "devices":[{"deviceId":"phone","publicKey":"private-detail","hosts":[
                {"id":"one","installed":false,"unmanaged":false,"unconfirmed":false,
                 "grant":"private-detail","authorized_keys_entry":"private-detail"}
            ]}]
        })).unwrap();
        let list = AccessList {
            devices: report.devices,
            server_keys: Some(true),
            inviting: None,
        };
        assert_eq!(
            serde_json::to_value(list).unwrap(),
            json!({
                "serverKeys":true, "devices":[{"deviceId":"phone","hosts":[
                    {"id":"one","installed":false,"unmanaged":false,"unconfirmed":false}
                ]}]
            })
        );
    }

    #[test]
    fn switch_outcomes_reach_the_webview_with_their_wire_spelling() {
        for name in [
            "added",
            "removed",
            "connectionsPending",
            "unmanaged",
            "updateRequired",
            "unreachable",
            "identityChanged",
            "destinationChanged",
            "notSent",
            "removing",
            "keyPending",
            "keyConflict",
        ] {
            let outcome: AccessOutcome = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(serde_json::to_value(outcome).unwrap(), name);
        }
    }

    /// The hub's pairing offer must stay small enough to scan comfortably as
    /// one QR code. Measured with this encoder's real module width, not the
    /// string's length: the same length is denser or sparser by error
    /// correction level and encoding.
    #[test]
    fn the_hub_pairing_offer_stays_small_enough_to_scan_comfortably() {
        use dure_phone_hub::pairing::{encode, HubOffer, OfferGrant};
        let offer = HubOffer {
            endpoint: "192.168.0.7:47823".into(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            grant: OfferGrant::Token("B".repeat(43)),
            box_label: "내 노트북".into(),
            relay_endpoint: Some("relay.example:8787".into()),
            server_id: Some("server-1".into()),
            server_key_v1: false,
            direct_pairing_payload: Some(
                "hmux-pair:1?a=192.168.0.7&p=47821&t=dGVzdC10b2tlbi12YWx1ZS1oZXJlLTMyLWJ5dGVz&k=ssh-ed25519&f=abcdEFGH-_1234abcdEFGH-_1234abcdEFGH-_123&e=1800000000000"
                    .into(),
            ),
            host: Default::default(),
        };
        let matrix = mobile_pairing_qr(encode(&offer)).expect("a QR code");

        assert!(matrix.size <= 89, "{} modules", matrix.size);
    }

    /// 이 플래그가 빠지면 그 폰은 그 상자의 모든 세션에서 영구히 관찰자가 되고,
    /// 화면의 "입력 켜기" 버튼은 눌러도 아무 일이 없다 — 다시 짝짓기 전까지.
    /// 조용히 사라지는 종류의 값이라, 사라졌다는 것을 여기서만 알 수 있다.
    fn request(remote_only: bool) -> PairingStartRequest {
        PairingStartRequest {
            address: "100.64.0.1".to_string(),
            port: 4830,
            ttl_seconds: 120,
            ssh_host_ids: Vec::new(),
            remote_only,
            device_id: None,
        }
    }

    #[test]
    fn older_hmux_can_only_receive_a_private_empty_inventory() {
        let mut command = Command::new("hmux");
        let mut asked = request(true);
        let real = std::path::Path::new("active-channel/agents.json");
        asked.ssh_host_ids.push("build".into());
        assert_eq!(
            prepare_pairing(&mut command, &asked, false, real).unwrap_err(),
            "hmux_pairing_update_required"
        );
        assert_eq!(command.get_args().count(), 0);
        asked.ssh_host_ids.clear();
        let temporary = prepare_pairing(&mut command, &asked, false, real)
            .unwrap()
            .unwrap();
        let file = temporary.path().to_owned();
        let args: Vec<_> = command.get_args().collect();
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "--inventory" && pair[1] == file));
        assert!(!args
            .iter()
            .any(|arg| arg.to_string_lossy().starts_with("--host-ids")));
        assert_ne!(file, real);
        assert_eq!(std::fs::read(&file).unwrap(), br#"{"sshHosts":[]}"#);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
        drop(temporary);
        assert!(!file.exists());
    }

    #[test]
    fn pairing_names_the_channel_inventory_even_when_it_does_not_exist_yet() {
        let mut command = Command::new("hmux");
        let mut asked = request(true);
        asked.ssh_host_ids.push("lab".into());
        let inventory = std::path::Path::new("active-channel/agents.json");
        assert!(prepare_pairing(&mut command, &asked, true, inventory)
            .unwrap()
            .is_none());
        let args: Vec<_> = command.get_args().collect();
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "--inventory" && pair[1] == inventory));
        assert!(command.get_args().any(|arg| arg == "--host-ids=lab"));
    }

    #[test]
    fn a_selection_is_explicit_even_when_empty_and_ids_are_opaque() {
        let mut asked = request(true);
        let inventory = std::path::Path::new("agents.json");
        let mut command = Command::new("hmux");
        prepare_pairing(&mut command, &asked, true, inventory).unwrap();
        assert!(command.get_args().any(|arg| arg == "--host-ids"));
        asked.ssh_host_ids = vec!["a,b".into(), "--port".into()];
        let mut command = Command::new("hmux");
        prepare_pairing(&mut command, &asked, true, inventory).unwrap();
        assert!(command.get_args().any(|arg| arg == "--host-ids=a,b"));
        assert!(command.get_args().any(|arg| arg == "--host-ids=--port"));
    }

    #[test]
    fn a_paired_phone_is_given_input_authority() {
        let arguments = pairing_arguments(&request(false));

        assert!(
            arguments.iter().any(|argument| argument == "--writable"),
            "짝지은 폰이 입력할 수 없게 된다: {arguments:?}"
        );
    }

    /// 인자를 덧붙이는 자리가 늘어도 순서와 짝이 흔들리지 않아야 한다.
    #[test]
    fn optional_arguments_travel_as_pairs() {
        let mut command = Command::new("hmux");
        let inventory = std::path::Path::new("/tmp/inventory");
        prepare_pairing(&mut command, &request(true), true, inventory).unwrap();
        let arguments: Vec<_> = command.get_args().collect();
        assert!(arguments
            .windows(2)
            .any(|pair| pair[0] == "--inventory" && pair[1] == inventory));
        assert!(command.get_args().any(|arg| arg == "--remote-only"));

        let mut empty = Command::new("hmux");
        assert!(
            prepare_pairing(&mut empty, &request(false), true, std::path::Path::new("")).is_err()
        );
        assert!(!empty.get_args().any(|arg| arg == "--inventory"));
    }

    /// 화면의 삭제가 서버의 키까지 지우려면, 그 키가 화면이 아는 이름으로
    /// 기록돼야 한다. 이 인자가 빠지면 hmux 는 자기 uuid 를 만들고 그 기록은
    /// 허브의 기기 목록과 이어지지 않는다 — 삭제는 절반만 일어난다.
    #[test]
    fn the_hub_identity_travels_into_the_ssh_pairing() {
        let mut asked = request(true);
        asked.device_id = Some("device_2f9c81aa".to_string());

        let arguments = pairing_arguments(&asked);

        let flag = arguments
            .iter()
            .position(|argument| argument == "--device-id")
            .expect("신원 인자");
        assert_eq!(
            arguments.get(flag + 1).map(String::as_str),
            Some("device_2f9c81aa")
        );
    }

    /// 삭제의 단위는 줄 하나가 아니라 폰 하나다. 같은 폰이 다시 짝지으면
    /// 서버에 줄이 하나 더 늘고, 앞의 것을 남겨 두면 그 폰은 지운 뒤에도
    /// 그대로 들어간다 — 사용자가 "여전히 되는 애가 있다"고 말한 그 상태다.
    #[test]
    fn every_pairing_of_the_same_phone_is_collected() {
        let listing = r#"{
            "schemaVersion": 1,
            "registry": "/Users/x/.hmux/paired-devices.json",
            "devices": [
                { "device_id": "device_2f9c81aa", "fingerprint": "SHA256:phone", "paired_at_unix_ms": 20 },
                { "device_id": "4ef42451-154d-43ba", "fingerprint": "SHA256:phone", "paired_at_unix_ms": 10 },
                { "device_id": "device_00000000", "fingerprint": "SHA256:other", "paired_at_unix_ms": 10 },
                { "device_id": "paired-again", "fingerprint": "SHA256:phone", "paired_at_unix_ms": 31 },
                { "device_id": "no-date", "fingerprint": "SHA256:phone" }
            ]
        }"#;
        let removed = KeysOf::ThePhone { until_ms: 30 };

        // A pairing from after the removal stays, also one that does not say
        // when it was made.
        assert_eq!(
            ssh_pairings_of_device(listing, "device_2f9c81aa", removed).unwrap(),
            vec!["device_2f9c81aa", "4ef42451-154d-43ba"]
        );
        // 다른 폰은 건드리지 않는다. 기기 하나를 지우는 일이 온 집안의 폰을
        // 끊는 일이 되면 아무도 그 버튼을 못 누른다.
        assert_eq!(
            ssh_pairings_of_device(listing, "device_00000000", removed).unwrap(),
            vec!["device_00000000"]
        );
    }

    /// The same server fails for each pairing it got a key of, and another one
    /// may still give up its own.
    #[cfg(unix)]
    #[test]
    fn every_pairing_is_asked_for_and_a_server_is_named_once() {
        use std::os::unix::process::ExitStatusExt as _;
        let answer = |failing: &[&str], code: i32| std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: serde_json::to_vec(&serde_json::json!({
                "hosts": failing.iter().map(|name| serde_json::json!({
                    "name": name, "failure": "Offline",
                })).collect::<Vec<_>>(),
            }))
            .unwrap(),
            stderr: Vec::new(),
        };
        let pairings = ["first", "second", "third"].map(String::from);
        let asked = std::cell::RefCell::new(Vec::new());
        let revoke = |id: &str| {
            asked.borrow_mut().push(id.to_string());
            Ok(match id {
                "first" => answer(&["build box"], 1),
                "second" => answer(&["build box", "other box"], 1),
                _ => answer(&[], 0),
            })
        };
        let left = remove_each(&pairings, false, revoke).unwrap();
        let names: Vec<_> = left.iter().map(|failure| failure.name.as_str()).collect();
        assert_eq!(names, ["build box", "other box"]);
        assert!(left.iter().all(|row| row.failure == "Offline"));
        assert_eq!(*asked.borrow(), pairings);
        assert!(remove_each(&pairings, false, |_| Ok(answer(&[], 1))).is_err());
    }

    /// A code taken back unused: the phone that used only its invite may be
    /// paired under another device, and stays so.
    #[test]
    fn taking_a_code_back_collects_that_pairing_alone() {
        let listing = r#"{
            "devices": [
                { "device_id": "device_2f9c81aa", "fingerprint": "SHA256:phone" },
                { "device_id": "device_00000000", "fingerprint": "SHA256:phone" }
            ]
        }"#;

        assert_eq!(
            ssh_pairings_of_device(listing, "device_00000000", KeysOf::ThisPairing).unwrap(),
            vec!["device_00000000"]
        );
        assert!(
            ssh_pairings_of_device(listing, "device_11111111", KeysOf::ThisPairing)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_failed_lookup_still_stops_the_invite_and_reports_the_failure() {
        let stopped = std::cell::Cell::new(false);
        let result = remove_keys_and_invite(
            || Err(KeyRemovalError::Other("could not list keys".into())),
            || {
                stopped.set(true);
                true
            },
        );
        assert!(stopped.get());
        assert_eq!(result.unwrap_err(), "could not list keys");
    }

    #[test]
    fn a_busy_registry_leaves_the_installation_for_the_next_try() {
        let result = remove_keys_and_invite(
            || pairing_revoke_failures(r#"{"registryBusy":true,"hosts":[]}"#),
            || panic!("the installation must finish first"),
        );
        assert!(result.unwrap_err().contains("still updating"));
    }

    #[test]
    fn the_keys_go_before_the_invite_and_again_after_one_that_was_waiting() {
        for (waiting, expected) in [(false, "keys stop"), (true, "keys stop keys")] {
            let log = std::cell::RefCell::new(Vec::new());
            remove_keys_and_invite(
                || {
                    log.borrow_mut().push("keys");
                    Ok(Vec::new())
                },
                || {
                    log.borrow_mut().push("stop");
                    waiting
                },
            )
            .unwrap();
            assert_eq!(log.borrow().join(" "), expected);
        }
    }

    #[test]
    fn only_internal_pairing_reads_keep_the_cli_reason() {
        let directory = tempfile::tempdir().unwrap();
        let hmux = directory.path().join("hmux");
        let script = "#!/bin/sh\necho 'Could not read the inventory' >&2\nexit 1\n";
        crate::fixture_executable::write_fixture_executable(&hmux, script);
        assert_eq!(
            access_report::<serde_json::Value>(&mut Command::new(&hmux)).unwrap_err(),
            "hmux_pairing_access_failed"
        );
        assert_eq!(
            listed_pairings(&hmux).unwrap_err(),
            "Could not read the paired device list: Could not read the inventory"
        );
    }

    /// A removal may outlast the server's row in the app's list.
    #[test]
    fn one_server_is_switched_off_by_what_hmux_recorded() {
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        let script = format!(
            "#!/bin/sh\nfor last; do case \"$previous\" in --inventory) cat \"$last\" > '{0}';; esac; \
             previous=\"$last\"; done\necho \"$*\" > '{1}'\necho '{{\"outcome\":\"removed\"}}'\n",
            at("list").display(),
            at("arguments").display(),
        );
        crate::fixture_executable::write_fixture_executable(at("hmux"), &script);
        let hmux = HmuxRecords {
            binary: at("hmux"),
            inventory: at("agents.json"),
            switches: || Ok(at("hmux")),
        };
        let row: Row = serde_json::from_value(serde_json::json!({
            "id": "build", "name": "Build", "host": "old.example", "port": 22, "user": "me",
            "auth": "auto", "key_path": "/old", "ssh_config_alias": "via", "installed": true
        }))
        .unwrap();
        let recorded = ("old.example", "via", "/old");
        for (host, key, expected) in [
            // Not in the app's list, at another address there, and as it was.
            (None, "/new", recorded),
            (Some("new.example"), "/new", recorded),
            (Some("old.example"), "/new", ("old.example", "via", "/new")),
        ] {
            let servers: Vec<_> = host
                .iter()
                .map(|host| {
                    serde_json::json!({
                        "id": "build", "host": host, "port": 22, "user": "me",
                        "sshConfigAlias": " via ", "auth": "key", "keyPath": key
                    })
                })
                .collect();
            let saved = serde_json::json!({ "agents": [], "sshHosts": servers });
            std::fs::write(at("agents.json"), saved.to_string()).unwrap();
            let route = server_route(&at("agents.json"), "build");
            assert_eq!(route.as_ref().map(|route| route.host.as_str()), host);
            assert_eq!(
                route.is_some_and(|route| route == row.route()),
                expected.2 == "/new"
            );

            let answer = hmux.off("phone", &row);
            assert!(matches!(answer, Ok(AccessOutcome::Removed)));
            let list: serde_json::Value =
                serde_json::from_slice(&std::fs::read(at("list")).unwrap()).unwrap();
            let asked = &list["sshHosts"][0];
            assert_eq!(list["sshHosts"].as_array().unwrap().len(), 1);
            let text = |name: &str| asked[name].as_str().unwrap().to_string();
            let (address, alias, key_path) = expected;
            assert_eq!(
                [
                    text("id"),
                    text("host"),
                    text("sshConfigAlias"),
                    text("keyPath")
                ],
                ["build", address, alias, key_path]
            );
            let arguments = std::fs::read_to_string(at("arguments")).unwrap();
            assert!(arguments.starts_with("pair set-access --json --inventory "));
            assert!(arguments.contains("--device-id=phone --host-id=build --set off"));
        }

        let old = HmuxRecords {
            binary: at("hmux"),
            inventory: at("agents.json"),
            switches: || Err("hmux_pairing_update_required".to_string()),
        };
        assert!(old.off("phone", &row).is_err());
    }

    /// An hmux from before `--no-key-check` refuses it the way clap does.
    #[cfg(unix)]
    #[test]
    fn an_older_hmux_is_listed_again_without_the_key_check_flag() {
        let directory = tempfile::tempdir().unwrap();
        let hmux = directory.path().join("hmux");
        let script = "#!/bin/sh\nfor argument in \"$@\"; do\n  if [ \"$argument\" = --no-key-check ]; \
                      then\n    echo \"error: unexpected argument '--no-key-check' found\" >&2\n    \
                      exit 2\n  fi\ndone\nprintf '%s' '{\"devices\":[]}'\n";
        crate::fixture_executable::write_fixture_executable(&hmux, script);

        let listing = list_pairings(&hmux).unwrap();

        assert!(listing.status.success());
        assert_eq!(String::from_utf8_lossy(&listing.stdout), "{\"devices\":[]}");
    }

    /// 목록에 없는 id 는 지울 것이 없다는 뜻이다: 허브에만 등록된 기기와, 이
    /// 경로가 생기기 전에 짝지은 기기가 그렇다. 실패가 아니다.
    #[test]
    fn an_unlisted_device_collects_nothing() {
        let listing = r#"{"devices": [{ "device_id": "device_2f9c81aa" }]}"#;

        assert!(ssh_pairings_of_device(
            listing,
            "device_00000000",
            KeysOf::ThePhone { until_ms: 30 }
        )
        .unwrap()
        .is_empty());
        assert!(ssh_pairings_of_device(
            r#"{"devices": []}"#,
            "device_2f9c81aa",
            KeysOf::ThePhone { until_ms: 30 }
        )
        .unwrap()
        .is_empty());
        assert!(ssh_pairings_of_device(
            "사람이 읽는 문장",
            "device_2f9c81aa",
            KeysOf::ThePhone { until_ms: 30 }
        )
        .is_err());
    }

    /// 지문을 아직 적지 않던 판의 기록은 자기 자신하고만 묶인다. 빈 값끼리
    /// 같다고 보면 서로 무관한 폰들이 한 번에 끊긴다.
    #[test]
    fn records_without_a_fingerprint_group_only_with_themselves() {
        let listing = r#"{
            "devices": [
                { "device_id": "device_a", "fingerprint": "" },
                { "device_id": "device_b", "fingerprint": "" }
            ]
        }"#;

        assert_eq!(
            ssh_pairings_of_device(listing, "device_a", KeysOf::ThePhone { until_ms: 30 }).unwrap(),
            vec!["device_a"]
        );
    }

    #[test]
    fn removal_separates_a_connection_warning_from_a_key_failure() {
        let report = r#"{"hosts":[
            {"name":"one","removed":true,"connections":"ended"},
            {"name":"two","removed":true,"connectionWarning":"Check SSH"},
            {"name":"three","removed":true},
            {"name":"four","removed":false,"failure":"Offline"},
            {"name":"retry","removed":false},
            {"name":"unused","removed":false,"skipped":true}
        ]}"#;
        let left = pairing_revoke_failures(report).unwrap();
        assert_eq!(left.len(), 4);
        assert!(left[3].connection_only);
        assert_eq!(left[0].name, "two");
        assert!(left[0].connection_only);
        assert!(left[1].connection_only);
        assert!(!left[2].connection_only);
    }

    #[test]
    fn revoke_report_keeps_the_failed_server_and_cause() {
        let report = r#"{
            "schemaVersion": 1,
            "deviceId": "device_a",
            "hosts": [
                { "name": "Gate1", "failure": null },
                {
                    "name": "build box",
                    "failure": "Load key /old-key.pem: Operation not permitted"
                }
            ]
        }"#;

        assert_eq!(
            pairing_revoke_failures(report).unwrap(),
            vec![PairingRevokeFailure {
                name: "build box".into(),
                failure: "Load key /old-key.pem: Operation not permitted".into(),
                connection_only: false,
            }]
        );
    }

    #[test]
    fn the_watcher_keeps_the_running_pairing_stoppable() {
        let process = waiting_for(None);
        let watched = process.running.clone();
        let watcher = std::thread::spawn(move || wait_for_child(&watched));

        process.stop();

        assert!(watcher.join().unwrap().is_none());
        assert!(process.running.lock().unwrap().is_none());
    }

    fn waiting_for(device_id: Option<&str>) -> PairingProcess {
        let process = PairingProcess::default();
        *process.running.lock().unwrap() = Some(Running {
            child: Command::new("sleep").arg("30").spawn().unwrap(),
            device_id: device_id.map(str::to_string),
        });
        process
    }

    /// The code before may be taken back after the next one's invite started.
    #[test]
    fn only_the_invite_of_that_device_is_stopped() {
        let process = waiting_for(Some("device_new"));
        assert!(!process.stop_for("device_old"));
        assert!(process.runs_for("device_new") && !process.runs_for("device_old"));
        assert_eq!(process.inviting().as_deref(), Some("device_new"));
        assert!(process.running.lock().unwrap().is_some());
        assert!(process.stop_for("device_new"));
        assert!(process.running.lock().unwrap().is_none());
        assert!(!process.stop_for("device_new"));
        assert!(!process.runs_for("device_new"));
        assert_eq!(process.inviting(), None);
    }

    #[test]
    fn a_verified_independent_cli_wins_over_the_transitional_bundle() {
        let temp = tempfile::TempDir::new().unwrap();
        let installed = temp.path().join("installed-hmux");
        let bundled = temp.path().join("bundled-hmux");
        std::fs::write(&installed, b"installed").unwrap();
        std::fs::write(&bundled, b"bundled").unwrap();

        assert_eq!(
            select_hmux_binary(None, || Ok(Some(installed.clone())), [bundled], Ok).unwrap(),
            installed
        );
    }

    #[test]
    fn an_absent_or_legacy_install_uses_the_transitional_bundle() {
        let temp = tempfile::TempDir::new().unwrap();
        let bundled = temp.path().join("bundled-hmux");
        std::fs::write(&bundled, b"bundled").unwrap();

        assert_eq!(
            select_hmux_binary(None, || Ok(None), [bundled.clone()], Ok).unwrap(),
            bundled
        );
    }

    #[test]
    fn a_corrupt_independent_install_never_falls_back_to_another_build() {
        let temp = tempfile::TempDir::new().unwrap();
        let bundled = temp.path().join("bundled-hmux");
        std::fs::write(&bundled, b"bundled").unwrap();

        assert_eq!(
            select_hmux_binary(
                None,
                || Err("hmux_independent_install_invalid: build mismatch".to_string()),
                [bundled],
                Ok,
            )
            .unwrap_err(),
            "hmux_independent_install_invalid: build mismatch"
        );
    }

    #[test]
    fn a_payload_line_is_read_by_its_prefix() {
        assert_eq!(
            payload_from_line("payload: hmux-pair:1?a=1.2.3.4&p=47823"),
            Some("hmux-pair:1?a=1.2.3.4&p=47823")
        );
    }

    /// CLI의 다른 출력이 페이로드로 오해되면 화면이 QR 자리에 안내 문장을
    /// 그린다. 접두사로만 인정한다.
    #[test]
    fn other_output_is_not_mistaken_for_a_payload() {
        for line in [
            "휴대폰으로 이 QR을 스캔하세요 — 300초 동안 한 번만 유효합니다.",
            "주소 / address: 100.90.1.2:47823",
            "이 줄에는 payload: 라는 말이 중간에 있다",
            "payload:",
            "payload: ",
            "",
        ] {
            assert_eq!(payload_from_line(line), None, "{line:?}");
        }
    }

    #[test]
    fn a_payload_line_survives_surrounding_whitespace() {
        assert_eq!(
            payload_from_line("  payload: hmux-pair:1?a=1  \n"),
            Some("hmux-pair:1?a=1")
        );
    }

    /// 100.64.0.0/10. 대역 경계를 양쪽에서 확인한다 — 한쪽만 보면 인접한 사설
    /// 주소를 테일넷이라고 부르게 되고, 화면이 "다른 망에서도 닿습니다"라는
    /// 틀린 말을 한다.
    #[test]
    fn the_tailnet_range_is_recognised_at_both_edges() {
        assert!(looks_tailnet(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(looks_tailnet(Ipv4Addr::new(100, 127, 255, 254)));

        assert!(!looks_tailnet(Ipv4Addr::new(100, 63, 255, 255)));
        assert!(!looks_tailnet(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(!looks_tailnet(Ipv4Addr::new(192, 168, 1, 10)));
        assert!(!looks_tailnet(Ipv4Addr::new(10, 0, 0, 1)));
    }

    /// One entry as the OS reports it for an interface that is up.
    fn entry(interface: &str, address: &str) -> InterfaceAddress {
        let address: std::net::IpAddr = address.parse().unwrap();
        InterfaceAddress {
            interface_name: interface.to_string(),
            flags: InterfaceFlags::IFF_UP,
            address: Some(std::net::SocketAddr::new(address, 0).into()),
            netmask: None,
            broadcast: None,
            destination: None,
        }
    }

    fn offered(entries: Vec<InterfaceAddress>) -> Vec<String> {
        choices_from(entries.into_iter())
            .iter()
            .map(|choice| format!("{} {}", choice.interface, choice.address))
            .collect()
    }

    /// Whoever opens this list usually wants an address that also works from
    /// another network. The rest keep the OS's order.
    #[test]
    fn tailnet_addresses_are_offered_first() {
        assert_eq!(
            offered(vec![
                entry("wlan0", "192.168.0.5"),
                entry("docker0", "172.17.0.1"),
                entry("tailscale0", "100.90.1.2"),
            ]),
            [
                "tailscale0 100.90.1.2",
                "wlan0 192.168.0.5",
                "docker0 172.17.0.1",
            ]
        );
    }

    /// Choosing one of these would put an address in the QR that the phone
    /// cannot reach.
    #[test]
    fn addresses_a_phone_cannot_use_are_not_offered() {
        let loopback = |address| InterfaceAddress {
            flags: InterfaceFlags::IFF_UP | InterfaceFlags::IFF_LOOPBACK,
            ..entry("lo", address)
        };
        assert_eq!(
            offered(vec![
                loopback("127.0.0.1"),
                loopback("10.255.255.254"),
                InterfaceAddress {
                    flags: InterfaceFlags::empty(),
                    ..entry("eth1", "192.168.1.9")
                },
                InterfaceAddress {
                    address: None,
                    ..entry("eth0", "192.168.0.5")
                },
                entry("eth0", "fe80::1"),
                entry("eth0", "192.168.0.5"),
            ]),
            ["eth0 192.168.0.5"]
        );
    }

    /// The address this computer sends from is one a phone on the same network
    /// can reach, so it must be offered whatever programs are installed (#1360).
    #[test]
    fn the_address_this_computer_sends_from_is_offered() {
        // Connecting a UDP socket only picks a route; nothing is sent.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        if socket.connect("192.0.2.1:9").is_err() {
            return; // No network here, so no address to offer.
        }
        let address = socket.local_addr().unwrap().ip().to_string();

        let choices = network_choices().unwrap();
        assert!(
            choices.iter().any(|choice| choice.address == address),
            "{address} is not in {choices:?}"
        );
    }

    #[test]
    fn a_payload_becomes_a_square_matrix() {
        let matrix = mobile_pairing_qr("hmux-pair:1?a=100.90.1.2&p=47823&t=abc".into())
            .expect("a short payload encodes");

        assert_eq!(matrix.modules.len(), matrix.size * matrix.size);
        assert!(matrix.size >= 21, "the smallest QR is 21 modules");
        assert!(matrix.modules.iter().any(|dark| *dark));
    }

    /// 위치 표식(finder pattern)을 모듈 단위로 확인한다.
    ///
    /// 모서리 한 칸만 보는 것으로는 부족했다 — 처음에 오른쪽 아래가 밝다고
    /// 단언했는데 그건 데이터 영역이라 어두울 수 있고, 테스트가 내 착각을
    /// 검사하고 있었다. 사양이 정한 7×7 무늬는 그렇지 않다:
    ///
    /// ```text
    /// 1111111
    /// 1000001
    /// 1011101
    /// ```
    ///
    /// 이걸로 잡히는 것: 흑백 반전, 행/열 인덱싱 실수, 한 칸 밀림.
    /// 이걸로 안 잡히는 것: 전치(transpose) — 위치 표식은 대칭이라 뒤집혀도
    /// 같아 보인다. 그건 폰으로 실제 스캔해야 드러난다.
    #[test]
    fn the_finder_patterns_have_the_shape_the_spec_defines() {
        let matrix = mobile_pairing_qr("hmux-pair:1?a=1".into()).expect("encodes");
        let at = |row: usize, column: usize| matrix.modules[row * matrix.size + column];
        let last = matrix.size - 7;

        for (top, left) in [(0, 0), (0, last), (last, 0)] {
            for column in 0..7 {
                assert!(at(top, left + column), "{top},{left} 위쪽 테두리");
                assert!(at(top + 6, left + column), "{top},{left} 아래쪽 테두리");
            }
            for row in 1..6 {
                assert!(at(top + row, left), "{top},{left} 왼쪽 테두리");
                assert!(at(top + row, left + 6), "{top},{left} 오른쪽 테두리");
            }
            // 테두리 안쪽 한 겹은 비어 있고, 그 안의 3×3이 다시 차 있다.
            for column in 1..6 {
                assert!(!at(top + 1, left + column), "{top},{left} 안쪽 여백");
            }
            for row in 2..5 {
                for column in 2..5 {
                    assert!(at(top + row, left + column), "{top},{left} 가운데");
                }
            }
        }
    }
}
