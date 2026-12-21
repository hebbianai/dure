//! 화면이 허브를 켜고 기기를 관리하는 자리.
//!
//! 여기에는 판단이 없다 — 경로를 찾고, 아래 모듈들을 부르고, 오류를 사람이 읽을
//! 문자열로 바꾼다. 판단은 [`dure_phone_hub::identity`],
//! [`dure_phone_hub::devices`], [`dure_phone_hub::server`] 에 있고 그쪽은 Tauri
//! 없이 시험된다.

use super::host;
use super::host_state::HostStateCell;
use super::last_phone::Phones;
use super::phones::{self, Cut, Granted, Hubs, PairingOffer, PhoneHost};
use super::removed_phones::{self, Asks, Removal, RemovedPhone, RemovedPhones, Tried};
use super::screen;
use dure_hub_protocol::agent_setting::{AgentSettingRefusal, HubAgentSettingResult};
use dure_hub_protocol::git_status::BranchFacts;
use dure_hub_protocol::session_account::{
    AccountUsage, HubSessionAccountResult, SeparateLimitUsage, SessionAccountChoice,
    SessionAccountOutcome, UsageWindow,
};
use dure_hub_protocol::start_agent::HubStartAgentResult;
use dure_hub_protocol::{
    GitBranch, GitCommit, GitFileChange, GitReview, GitReviewer, HubFileDiffResult,
    HubGitStatusResult,
};
use dure_phone_hub::agent_setting::PendingAgentSetting;
use dure_phone_hub::app_host::task::HostTask;
use dure_phone_hub::devices::{DeviceRegistry, PairedDevice};
use dure_phone_hub::file_diff::PendingFileDiff;
use dure_phone_hub::git_status::PendingGitStatus;
use dure_phone_hub::host::{this_box_label, THIS_BOX_ID};
use dure_phone_hub::identity;
use dure_phone_hub::layout::{LayoutState, SidebarLayout};
use dure_phone_hub::listener;
use dure_phone_hub::pairing::OfferGrant;
use dure_phone_hub::pairing_codes::{PairingCodes, Whom, Withdrawal, CODE_LIFETIME};
use dure_phone_hub::push::{PushService, ServiceInUse};
use dure_phone_hub::relay_dial;
use dure_phone_hub::screen_link::desktop::DesktopScreen;
use dure_phone_hub::server::{GatewayProcess, HubServer, HubServices, HubStatus};
use dure_phone_hub::session_account::PendingSessionAccount;
use dure_phone_hub::start_agent::{LaunchOfferState, PendingStartAgent};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::Emitter as _;
use tauri::Manager as _;

#[derive(Default)]
pub struct HubState {
    server: HubServer,
    registry: OnceLock<Arc<DeviceRegistry>>,
    /// The one-time pairing codes the hub in this app has drawn.
    codes: Arc<PairingCodes>,
    /// Each phone's paste budget, which this app's listener and relay link
    /// share.
    paste_budget: Arc<dure_phone_hub::session_file::PasteBudget>,
    /// 릴레이와의 연결. QR 이 릴레이 주소를 실을지 여기서 정해진다.
    pub relay: Arc<dure_phone_hub::relay_dial::RelayLink>,
    /// 화면이 내려보낸 사이드바 배치. 카탈로그가 세션마다 여기서 자리를 찾는다.
    pub layout: Arc<LayoutState>,
    /// 화면의 변경 목록을 기다리고 있는 왕복들.
    pub pending_status: Arc<PendingGitStatus>,
    /// 화면이 에이전트를 띄우기를 기다리고 있는 왕복들.
    pub pending_launch: Arc<PendingStartAgent>,
    /// 화면이 내려보낸, 지금 띄울 수 있는 자리와 종류.
    pub launch: Arc<LaunchOfferState>,
    /// 화면의 패치를 기다리고 있는 왕복들. 목록과 다른 이름 공간이다 —
    /// 겹치면 한 질문의 답이 다른 질문에 붙는다(`roundtrip.rs`).
    pub pending_diff: Arc<PendingFileDiff>,
    /// Account reads and switches waiting for the screen. Their own namespace,
    /// like every other kind (`roundtrip.rs`).
    pub pending_account: Arc<PendingSessionAccount>,
    /// Agent settings waiting for the screen to apply them.
    pub pending_agent_setting: Arc<PendingAgentSetting>,
    pub terminal_widths: Arc<dure_phone_hub::terminal_width::TerminalWidths>,
    /// Where this app's phone connection lives, as the host task publishes it.
    pub host: HostStateCell,
    /// What the backend last said of team chat's switch.
    pub(super) team_switch: super::team_switch::TeamSwitchCell,
    /// The task that decides that (`host.rs`).
    pub(super) task: OnceLock<HostTask>,
    /// What this app keeps as the screen of a hub the backend hosts.
    pub(crate) screen: DesktopScreen,
    /// The server keys that wait on the person, as this app's own hub serves
    /// them (`ssh::phone`).
    pub(crate) key_asks: Arc<dure_phone_hub::ssh_key_asks::KeyAskState>,
    /// Who tells each Host's own phone hub the person's choices next.
    pub(super) host_turns: super::host_hub::HostTurns,
    /// When the hub in this app ends without a phone.
    last_phone: super::last_phone::LastPhone,
    /// The removed phones this run could not write down.
    unwritten: removed_phones::Unwritten,
}

/// Chat-owned agents the sidebar listed, served from their backend profile.
fn agent_chats(
    app: &tauri::AppHandle,
    state: &HubState,
) -> Arc<dyn dure_phone_hub::agent_chat::AgentChatSink> {
    Arc::new(dure_phone_hub::agent_chat::BackendAgentChats {
        agents: Arc::clone(&state.layout) as Arc<dyn dure_phone_hub::host::ChatAgents>,
        backend: Arc::new(super::desktop_host::TransportBackend { app: app.clone() }),
        // A clock before 1970 is not a time to stamp a press with; the
        // backend refuses the zero rather than ordering it.
        now_ms: || crate::dure_backend_transport::now_ms().unwrap_or(0),
        deadline: dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE,
    })
}

/// Everything a phone reaches on this desktop, the same over the local
/// network and the relay: the local sessions, the gateway, and each request
/// the screen answers through its own round trip table.
fn screen_services(app: &tauri::AppHandle, state: &HubState) -> Result<HubServices, String> {
    let services = HubServices::with_gateway(
        Arc::new(super::desktop_host::local_sessions(
            Arc::clone(&state.layout),
            THIS_BOX_ID.to_string(),
            this_box_label(),
        )),
        gateway_process(app)?,
    )
    .observing_terminal_widths(state.terminal_widths(app))
    .reporting_status(screen::round_trip(app, &state.pending_status))
    .launching(
        screen::round_trip(app, &state.pending_launch),
        Arc::clone(&state.launch),
    )
    .reporting_diffs(screen::round_trip(app, &state.pending_diff))
    .saving_pastes_with(
        Arc::new(dure_phone_hub::session_file::LocalPastes::new(Arc::new(
            super::desktop_host::ThisDesktop,
        ))),
        Arc::clone(&state.paste_budget),
    )
    .switching_accounts(screen::round_trip(app, &state.pending_account))
    .changing_agent_settings(screen::round_trip(app, &state.pending_agent_setting))
    .serving_agent_chats(agent_chats(app, state))
    .redeeming(Arc::clone(&state.codes))
    .asking_keys(dure_phone_hub::ssh_key_asks::KeyAsks::new(
        Arc::clone(&state.key_asks),
        Arc::new(crate::ssh::phone::AppKeyAnswers { app: app.clone() }),
    ))
    .registering_push_with(Arc::new(push_service()?));
    // A phone's pictures go with the app's own chat attachments, and the
    // pictures a message attached as files are read back from there.
    let conversations = super::desktop_host::local_conversations();
    let services = match crate::app_home::app_root_resolution() {
        Ok((root, _)) => {
            let attachments = root.join("chat-attachments");
            services
                .serving_conversations(Arc::new(
                    conversations.reading_attachments_in(attachments.clone()),
                ))
                .saving_attachments_in(attachments)
        }
        Err(_) => services.serving_conversations(Arc::new(conversations)),
    };
    Ok(match dirs::home_dir() {
        Some(home) => services.browsing_folders_in(home),
        None => services,
    })
}

impl HubState {
    fn terminal_widths(
        &self,
        app: &tauri::AppHandle,
    ) -> Arc<dure_phone_hub::terminal_width::TerminalWidths> {
        let app = app.clone();
        self.terminal_widths
            .set_publisher(Arc::new(move |snapshot| {
                let _ = app.emit(dure_phone_hub::terminal_width::EVENT, snapshot);
            }));
        Arc::clone(&self.terminal_widths)
    }

    pub(super) fn registry(&self, app: &tauri::AppHandle) -> Result<Arc<DeviceRegistry>, String> {
        if let Some(existing) = self.registry.get() {
            return Ok(existing.clone());
        }
        let root = hub_root(app)?;
        // 경쟁에서 진 쪽은 이긴 쪽을 쓴다. 같은 경로를 가리키므로 어느 쪽이든
        // 같은 파일을 읽는다.
        let _ = self.registry.set(Arc::new(DeviceRegistry::new(&root)));
        Ok(self
            .registry
            .get()
            .expect("The value was just initialized here or by another thread")
            .clone())
    }
}

pub(super) fn hub_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    Ok(root)
}

/// The push service of the hub this app hosts. The Dure home it shares with
/// its backend says which (`dure_phone_hub::push::OVERRIDE_FILE`), so the hub
/// sends to the same one wherever it moves.
fn push_service() -> Result<PushService, String> {
    let (home, _) = crate::app_home::app_root_resolution()?;
    Ok(PushService::of_dure_home(home))
}

fn gateway_process(app: &tauri::AppHandle) -> Result<GatewayProcess, String> {
    Ok(GatewayProcess::new(
        THIS_BOX_ID.to_string(),
        crate::mobile_pairing::resolve_hmux(app)?,
        crate::hmux::product_discovery_root_path()
            .ok_or_else(|| "Could not find the Hmux session storage location".to_string())?,
    ))
}

/// 허브를 켠다. 어느 주소에 붙일지는 화면이 고른다
/// (`mobile_pairing_networks` 가 후보를 준다).
///
/// 포트에 0 을 주면 OS 가 고르고, 고른 값이 반환값에 담긴다 — 폰이 그 포트로
/// 오므로 화면은 요청한 값이 아니라 이 값을 보여줘야 한다.
fn hub_start(app: tauri::AppHandle, address: String, port: u16) -> Result<HubStatus, String> {
    let state = app.state::<HubState>();
    let root = hub_root(&app)?;
    let certificate =
        identity::load_or_create_certificate(&root).map_err(|error| error.to_string())?;
    let registry = state.registry(&app)?;
    // A device list that cannot be read would refuse every phone.
    registry.load().map_err(|error| error.to_string())?;

    let status = state.server.start_with_gateway(
        &address,
        port,
        &certificate,
        registry,
        screen_services(&app, &state)?,
    )?;
    // 켠 것을 기억한다. 이 기록이 없으면 앱을 다시 켤 때마다 폰 쪽에서는
    // 컴퓨터가 그냥 꺼진 것으로 보이고, 양쪽 화면 어디에도 이유가 안 나온다.
    // 실패해도 켜는 것 자체는 막지 않는다 — 기억하지 못하는 것과 못 켜는 것은
    // 다른 무게다.
    if let Err(error) = super::autostart::remember_hub(&root, &address) {
        eprintln!("[hub] Could not save the automatic resume record: {error}");
    }
    Ok(status)
}

/// 릴레이에 등록해 같은 와이파이 밖에서도 닿게 한다.
///
/// **허브가 먼저 켜져 있어야 한다.** 릴레이는 폰을 이 프로세스로 데려올 뿐이고,
/// 데려온 뒤에 서빙하는 것은 허브다. 순서를 강제하지 않으면 등록은 성공하고
/// 접속만 실패하는 상태가 만들어진다.
fn hub_relay_start(app: tauri::AppHandle, endpoint: String) -> Result<(), String> {
    let state = app.state::<HubState>();
    if !state.server.status().running {
        return Err("Enable the hub first. The relay only connects the phone to it".to_string());
    }
    let root = hub_root(&app)?;
    let certificate =
        identity::load_or_create_certificate(&root).map_err(|error| error.to_string())?;
    let server_id = identity::load_or_create_server_id(&root).map_err(|error| error.to_string())?;
    let tls = listener::server_config(&certificate).map_err(|error| error.to_string())?;

    // 기록에 쓸 값이라 옮기기 전에 복사해 둔다.
    let recorded_endpoint = endpoint.clone();
    relay_dial::start_with_gateway(
        &state.relay,
        endpoint,
        server_id,
        Arc::new(certificate),
        tls,
        state.registry(&app)?,
        screen_services(&app, &state)?,
    );
    if let Err(error) = super::autostart::remember_relay(&root, &recorded_endpoint) {
        eprintln!("[hub] Could not save the relay automatic resume record: {error}");
    }
    Ok(())
}

/// A main window opened. The task that owns the phone connection looks again at
/// where it should live, and starts what is not running.
#[tauri::command]
pub fn hub_resume(app: tauri::AppHandle) -> Result<(), String> {
    host::task(&app)?.decide();
    Ok(())
}

/// Start the hub in this app again, if the person turned it on and it does not
/// run. It opens nothing they had not opened.
///
/// A hub that runs is left alone: starting it again would drop the phones that
/// are connected.
pub(super) fn resume_in_app(app: &tauri::AppHandle) -> Result<(), String> {
    if app.state::<HubState>().server.status().running {
        return Ok(());
    }
    let root = hub_root(app)?;
    let Some(record) = super::autostart::load(&root) else {
        return Ok(());
    };
    // The record outlives the last phone. With no phone nothing is opened
    // (#2485); the next pairing turns it on again.
    if see_phones(app)? == Phones::None {
        return Ok(());
    }
    // An older app pairs a phone without saying so here.
    a_phone_may_come(app);
    // 기억한 주소가 없어졌으면 지금 있는 것 중 가장 나은 것으로 켠다. 거기서
    // 포기하면 "항상 켜짐" 이 "네트워크가 바뀌기 전까지" 가 된다.
    let Some(address) = super::autostart::address_to_resume(
        &record.address,
        &crate::mobile_pairing::network_choices()?,
    ) else {
        eprintln!("[hub] Not resumed: this computer has no network address a phone can reach");
        return Ok(());
    };
    if address != record.address {
        eprintln!(
            "[hub] The saved address is unavailable on this computer; using another address: {} → {address}",
            record.address
        );
    }
    hub_start(app.clone(), address, 0)?;
    // 허브만 돌아오고 릴레이가 안 돌아오면 "집에서는 되는데 밖에서는 안 되는"
    // 상태가 된다 — 이 기능이 없애려던 실패보다 설명하기 어려운 실패다.
    if let Some(endpoint) = record.relay_endpoint {
        if let Err(error) = hub_relay_start(app.clone(), endpoint) {
            eprintln!("[hub] Could not register with the relay again: {error}");
        }
    }
    Ok(())
}

/// Stop the hub in this app and wait until its relay link is gone. What the
/// person turned on stays on: the record is not touched.
pub(super) fn stop_in_app(app: &tauri::AppHandle) {
    let state = app.state::<HubState>();
    state.server.stop();
    state.relay.stop();
    state.relay.join();
}

/// Stop the hub in this app when no phone may come to it any more
/// ([`super::last_phone`]), and say what was seen.
pub(super) fn end_without_a_phone(app: &tauri::AppHandle) -> Result<Phones, String> {
    let state = app.state::<HubState>();
    let phones = see_phones(app)?;
    let runs = state.server.status().running || state.relay.status().running;
    let speaks = state.last_phone.may_still_speak(std::time::Instant::now());
    if phones == Phones::None && runs && !speaks {
        stop_in_app(app);
    }
    Ok(phones)
}

/// Whether a phone may come to the hub in this app ([`Phones::seen`]).
fn see_phones(app: &tauri::AppHandle) -> Result<Phones, String> {
    let state = app.state::<HubState>();
    let registry = state.registry(app)?;
    Ok(Phones::seen(&hub_root(app)?, &registry, &state.codes))
}

/// A phone was paired with the hub in this app, or may be now.
fn a_phone_may_come(app: &tauri::AppHandle) {
    match hub_root(app) {
        Ok(root) => super::last_phone::remember_turned_off(&root, false),
        Err(error) => eprintln!("[hub] Could not remember that a phone may come: {error}"),
    }
}

/// What the team space reads of this computer's phone hub (one switch, the
/// backend's word): whether it is offered, whether the team organizations'
/// link may start here, and how many the backend hosts. `None` when the hub
/// could not say. The phone hub's operations are the app's native side's
/// only, so a window asks here.
#[derive(Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubTeamSpace {
    /// The person may turn team chat on and off here: Settings shows the
    /// switch.
    pub offered: bool,
    pub link: bool,
    pub hosted: usize,
    /// Why this computer can't found a workspace now, when the hub says so
    /// before it is asked: `route` while it has no relay, which the first phone
    /// that pairs gives it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosting: Option<&'static str>,
}

#[tauri::command]
pub async fn hub_team_space(app: tauri::AppHandle) -> Result<Option<HubTeamSpace>, String> {
    let hub = super::backend_hub::BackendHub::local(&app)?;
    let status = match super::team_switch::status(&app, &hub).await {
        Ok(status) => status,
        // A backend without a phone hub has nothing of it.
        Err(super::backend_hub::BackendHubError::Unsupported) => {
            return Ok(Some(HubTeamSpace::default()))
        }
        Err(_) => return Ok(None),
    };
    let relay = status.relay.endpoint.clone();
    Ok(Some(
        team_space_of(&status.hub.features, relay.as_deref(), |on| async move {
            // Where the link may start, what a founding cut short left is
            // finished or undone as the app comes up.
            if on {
                let settling = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    super::team_commands::settle(&settling);
                })
                .await;
            }
            // Sealed ones only: one being founded is no workspace yet.
            hub.team_list().await.map_or(0, |listed| {
                super::team_commands::hosted_of(&listed, &Default::default()).len()
            })
        })
        .await,
    ))
}

/// The switch from what the hub lists, and only where it is on or offered
/// how many the hub hosts, told whether it is on: while it is off, they wait
/// for it, and the window says so.
async fn team_space_of<F: std::future::Future<Output = usize>>(
    features: &[String],
    relay: Option<&str>,
    hosted: impl FnOnce(bool) -> F,
) -> HubTeamSpace {
    let super::team_switch::TeamSwitch { offered, on } =
        super::team_switch::TeamSwitch::of(features);
    HubTeamSpace {
        offered,
        link: on,
        hosted: if on || offered { hosted(on).await } else { 0 },
        // The hub founds a workspace only once it has a relay for its members.
        hosting: (on && relay.is_none()).then_some("route"),
    }
}

#[tauri::command]
pub async fn hub_devices(app: tauri::AppHandle) -> Result<Vec<PairedDevice>, String> {
    host::task(&app)?
        .inside(move |route| async move { phones::devices(&phones::AppHubs(&app), route).await })
        .await
}

/// Remove a phone, or a code nobody paired with, which has no `label`. It gets in
/// here no more once this returns. `servers` are those whose own hub may hold it
/// too (#2247). They and the keys it has on the person's servers follow by
/// themselves ([`removed_phones`]). After an error the app goes on with all of it.
///
/// The listener goes on: each connection reads the list anew.
#[tauri::command]
pub async fn hub_device_revoke(
    app: tauri::AppHandle,
    device_id: String,
    label: Option<String>,
    servers: Vec<phones::AskedServer>,
) -> Result<(), String> {
    let invite = app.state::<crate::mobile_pairing::PairingProcess>();
    let invited = invite.runs_for(&device_id);
    let phone = RemovedPhone::new(&device_id, label, servers);
    let cut = cut_off(&app, &device_id);
    let state = app.state::<HubState>();
    let answer = removed_phones::remove(&removed_phones(&app, &state), phone, cut).await;
    tell_removals(&app);
    if invited && answer.is_ok() {
        // Another code may follow, whose invite ends this one.
        go_on_removing_after_one_try(&app, &device_id).await;
    } else {
        tauri::async_runtime::spawn(go_on_removing(app.clone(), device_id));
    }
    answer
}

/// The phones and codes that are still being removed. Off the main thread: it
/// waits while a change to them is written.
#[tauri::command(async)]
pub fn hub_removals(app: tauri::AppHandle) -> Vec<Removal> {
    let state = app.state::<HubState>();
    let removed = removed_phones(&app, &state);
    let hubs = phones::AppHubs(&app);
    removed.listed(|profile_id| hubs.knows_host(profile_id))
}

/// Ask the servers of one of them again now.
#[tauri::command]
pub async fn hub_removal_retry(app: tauri::AppHandle, device_id: String) {
    try_to_remove(&app, &device_id, Asks::ThePerson).await;
}

/// Stop removing one of them. A server that did not answer may still let it in.
#[tauri::command]
pub async fn hub_removal_stop(app: tauri::AppHandle, device_id: String) -> Result<(), String> {
    let state = app.state::<HubState>();
    let removed = removed_phones(&app, &state);
    let invites = phones::AppInvites(app.clone());
    let answer = removed_phones::stop(&invites, &removed, &device_id).await;
    tell_removals(&app);
    answer
}

/// Said to every window when [`hub_removals`] may have changed.
const REMOVALS: &str = "hub://removals";

fn tell_removals(app: &tauri::AppHandle) {
    if let Err(error) = app.emit(REMOVALS, ()) {
        eprintln!("[hub] Could not tell the windows about a removal: {error}");
    }
}

fn removed_phones<'a>(app: &tauri::AppHandle, state: &'a HubState) -> RemovedPhones<'a> {
    RemovedPhones::new(hub_root(app), &state.unwritten)
}

/// End the access of a phone to this computer.
async fn cut_off(app: &tauri::AppHandle, device_id: &str) -> Result<Cut, String> {
    let (asked, device_id) = (app.clone(), device_id.to_string());
    host::task(app)?
        .inside(move |route| async move {
            phones::revoke_device(&phones::AppHubs(&asked), route, &device_id).await
        })
        .await
}

async fn try_to_remove(app: &tauri::AppHandle, device_id: &str, asks: Asks) -> Tried {
    let state = app.state::<HubState>();
    let removed = removed_phones(app, &state);
    let hubs = phones::AppHubs(app);
    let cut = cut_off(app, device_id);
    let computer = super::host_commands::own_certificate(app);
    let tried = removed_phones::attempt(&hubs, &removed, device_id, asks, cut, computer).await;
    tell_removals(app);
    tried
}

/// Ask for `device_id` until nothing is left to do.
async fn go_on_removing(app: tauri::AppHandle, device_id: String) {
    let tried = try_to_remove(&app, &device_id, Asks::TheApp).await;
    removed_phones::until_done(
        tried,
        TAKE_BACK_AGAIN,
        || try_to_remove(&app, &device_id, Asks::TheApp),
        tokio::time::sleep,
    )
    .await;
}

/// The same, where this waits for the first try. An invite that is under way is
/// over after that: a key it was giving could land later than the last look.
async fn go_on_removing_after_one_try(app: &tauri::AppHandle, device_id: &str) {
    if try_to_remove(app, device_id, Asks::TheApp).await != Tried::Done {
        tauri::async_runtime::spawn(go_on_removing(app.clone(), device_id.to_string()));
    }
}

/// [`phones::SshInvites::giving_up`].
pub(super) fn giving_up(app: &tauri::AppHandle, device_id: &str) {
    let state = app.state::<HubState>();
    removed_phones(app, &state).begin(RemovedPhone::code(device_id));
}

/// [`phones::SshInvites::gave_up`].
pub(super) fn gave_up(app: &tauri::AppHandle, device_id: &str, removed: Option<Cut>) {
    let state = app.state::<HubState>();
    let phones = removed_phones(app, &state);
    if let Some(cut) = removed {
        phones.is_cut(device_id, cut);
        tauri::async_runtime::spawn(go_on_removing(app.clone(), device_id.to_string()));
    } else if let Err(error) = phones.drop(device_id) {
        eprintln!("[hub] {error}");
    }
}

/// Creates one complete phone pairing offer.
///
/// This is the single setup boundary: it starts the hub when needed,
/// registers the relay, and embeds the direct SSH/Tailscale inventory invite.
/// A QR is never returned before the relay is actually reachable.
///
/// The screen takes a one-time code back once it stops showing it
/// ([`hub_code_withdraw`]). Once its time is up the app does so itself.
#[tauri::command]
pub async fn hub_pairing_offer(
    app: tauri::AppHandle,
    device_label: String,
    advertised_address: String,
    relay_endpoint: String,
    one_time: bool,
) -> Result<PairingOffer, String> {
    let request = phones::PairingRequest {
        device_label,
        advertised_address,
        relay_endpoint,
        one_time,
    };
    let asked = app.clone();
    let offer = host::task(&app)?
        .inside(move |route| async move {
            phones::pairing_offer(&phones::AppHubs(&asked), route, request).await
        })
        .await?;
    if let Some(left) = offer.redeemable_for_ms {
        let left = std::time::Duration::from_millis(left);
        take_back_later(app, offer.device_id.clone(), left);
    }
    Ok(offer)
}

/// How long a server that keeps something of a code or a phone is left alone,
/// first and at most. It may be gone for good.
const TAKE_BACK_AGAIN: (std::time::Duration, std::time::Duration) = (
    std::time::Duration::from_secs(600),
    std::time::Duration::from_secs(24 * 60 * 60),
);

/// Take back the code drawn for `device_id` after `wait`, until the hub answered.
/// The screen does it sooner when it can; a window that went away and a hub that
/// did not answer are made good here.
fn take_back_later(app: tauri::AppHandle, device_id: String, wait: std::time::Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(wait).await;
        let take_back = || async {
            // What is left once the hub answered is a removal's.
            withdraw_code(&app, &device_id).await.map_or_else(
                |error| {
                    eprintln!("[hub] Could not take back a pairing code: {error}");
                    Tried::Later
                },
                |_| Tried::Done,
            )
        };
        let tried = take_back().await;
        removed_phones::until_done(tried, TAKE_BACK_AGAIN, take_back, tokio::time::sleep).await;
    });
}

/// Stop the invite of a code no phone is known to have redeemed, and of a phone
/// that was removed, as the app quits: its QR is gone, and nobody would see who
/// uses it. The other kind's device is on the list, and its invite goes on.
pub fn stop_open_invites(app: &tauri::AppHandle) {
    let invite = app.state::<crate::mobile_pairing::PairingProcess>();
    let state = app.state::<HubState>();
    let codes = phones::open_codes(app).and_then(|codes| codes.all());
    let codes = codes.unwrap_or_default().into_iter();
    for device_id in codes.chain(removed_phones(app, &state).ids()) {
        invite.stop_for(&device_id);
    }
}

/// Take back the codes the last run of this app left open, and go on with the
/// phones it was removing. An invite it could not stop, because it crashed, has
/// ended by the time a code is taken back.
pub(super) fn take_back_left_open(app: &tauri::AppHandle) {
    match phones::open_codes(app).and_then(|codes| codes.all()) {
        Ok(left) => {
            for device_id in left {
                take_back_later(app.clone(), device_id, CODE_LIFETIME);
            }
        }
        Err(error) => eprintln!("[hub] {error}"),
    }
    let state = app.state::<HubState>();
    for device_id in removed_phones(app, &state).ids() {
        tauri::async_runtime::spawn(go_on_removing(app.clone(), device_id));
    }
}

/// Take back the one-time code drawn for `device_id`, unless a phone has
/// redeemed it. The server keys its SSH invite gave go as a removed phone's do
/// ([`removed_phones::settle_code`]): the app goes on with a server that is off.
#[tauri::command]
pub async fn hub_code_withdraw(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<Withdrawal, String> {
    withdraw_code(&app, &device_id).await
}

async fn withdraw_code(app: &tauri::AppHandle, device_id: &str) -> Result<Withdrawal, String> {
    let (asked, id) = (app.clone(), device_id.to_string());
    let outcome = host::task(app)?
        .inside(move |route| async move {
            phones::withdraw_code(&phones::AppHubs(&asked), route, &id).await
        })
        .await?;
    let left = {
        let state = app.state::<HubState>();
        let invites = phones::AppInvites(app.clone());
        removed_phones::settle_code(&invites, &removed_phones(app, &state), device_id, outcome)
    };
    if left {
        go_on_removing_after_one_try(app, device_id).await;
    }
    Ok(outcome)
}

/// The hub this app hosts, as pairing, the device list, revoking and alerts
/// reach it (`phones.rs`).
pub(super) struct InAppHub<'a> {
    app: &'a tauri::AppHandle,
}

impl<'a> InAppHub<'a> {
    pub(super) fn new(app: &'a tauri::AppHandle) -> Self {
        Self { app }
    }

    fn state(&self) -> tauri::State<'a, HubState> {
        self.app.state::<HubState>()
    }

    fn registry(&self) -> Result<Arc<DeviceRegistry>, String> {
        self.state().registry(self.app)
    }

    /// The certificate a phone pins. Asked before a device or a code is made:
    /// without it there is no QR to put them in.
    fn fingerprint(&self) -> Result<String, String> {
        self.state()
            .server
            .status()
            .fingerprint
            .ok_or_else(|| HUB_INCOMPLETE.to_string())
    }
}

const HUB_INCOMPLETE: &str = "The hub state is incomplete. Turn it off and on again";

impl PhoneHost for InAppHub<'_> {
    async fn endpoint(&self, advertised: &str) -> Result<(String, u16), String> {
        let mut status = self.state().server.status();
        if !status.running {
            let advertised = advertised.trim();
            if advertised.is_empty() {
                return Err(phones::NO_ADDRESS.to_string());
            }
            status = hub_start(self.app.clone(), advertised.to_string(), 0)?;
            // For the pairing this begins, in whose turn it runs: this is looked
            // at once that ended, with a phone, a code or neither.
            super::last_phone::look_after(self.app, std::time::Duration::ZERO);
        }
        match (status.address, status.port, status.fingerprint) {
            (Some(address), Some(port), Some(_)) => Ok((address, port)),
            _ => Err(HUB_INCOMPLETE.to_string()),
        }
    }

    async fn relay(&self) -> Result<relay_dial::RelayStatus, String> {
        Ok(self.state().relay.status())
    }

    async fn dial_relay(&self, endpoint: &str) -> Result<(), String> {
        hub_relay_start(self.app.clone(), endpoint.to_string())
    }

    async fn register(&self, label: String) -> Result<Granted, String> {
        let fingerprint = self.fingerprint()?;
        let device = self
            .registry()?
            .register(label)
            .map_err(|error| error.to_string())?;
        a_phone_may_come(self.app);
        Ok(Granted {
            device_id: device.device_id,
            grant: OfferGrant::Token(device.token),
            redeemable_for: None,
            fingerprint,
            box_label: this_box_label(),
        })
    }

    async fn draw_code(&self, label: String) -> Result<Option<Granted>, String> {
        let fingerprint = self.fingerprint()?;
        let code = self
            .state()
            .codes
            .draw(label)
            .map_err(|error| error.to_string())?;
        super::last_phone::look_after(self.app, CODE_LIFETIME);
        a_phone_may_come(self.app);
        Ok(Some(Granted {
            device_id: code.device_id,
            grant: OfferGrant::Secret(code.secret),
            redeemable_for: Some(CODE_LIFETIME),
            fingerprint,
            box_label: this_box_label(),
        }))
    }

    async fn withdraw_code(&self, device_id: &str) -> Result<Withdrawal, String> {
        let withdrawal = self
            .state()
            .codes
            .withdraw(self.registry()?.as_ref(), device_id)
            .map_err(|error| error.to_string())?;
        super::last_phone::look_after(self.app, std::time::Duration::ZERO);
        Ok(withdrawal)
    }

    async fn revoke(&self, device_id: &str) -> Result<Cut, String> {
        let registry = self.registry()?;
        let revoked = self
            .state()
            .codes
            .revoke(registry.as_ref(), Whom::One(device_id))
            .map_err(|error| error.to_string())?
            .any();
        if revoked {
            self.state().server.disconnect_device(device_id);
            self.state().relay.disconnect_device(device_id);
            // It comes back within seconds and only then hears that it was
            // removed (#1413).
            self.state().last_phone.wait_for_last_words();
            super::last_phone::look_after(self.app, super::last_phone::LAST_WORDS);
            // Now, for an app that quits before that.
            let _ = see_phones(self.app);
        }
        Ok(if registry.is_saved() {
            Cut::Saved
        } else {
            Cut::Unsaved
        })
    }

    async fn devices(&self) -> Result<Vec<PairedDevice>, String> {
        let origin = push_service()?.origin();
        self.registry()?
            .list(origin.as_deref())
            .map_err(|error| error.to_string())
    }

    /// Also while the hub is off: its phones know this computer by it.
    async fn certificate(&self) -> Result<Option<String>, String> {
        use dure_phone_hub::identity::{load_certificate, IdentityError};
        match load_certificate(&hub_root(self.app)?) {
            Ok(certificate) => Ok(Some(certificate.fingerprint())),
            Err(IdentityError::Missing(_)) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn alert(
        &self,
        event: dure_phone_hub::push::PushEvent,
        provider: Option<&str>,
        told_by_host: &[String],
    ) -> Result<(), String> {
        dure_phone_hub::push::send_agent_notification(
            self.registry()?,
            Arc::new(push_service()?),
            event,
            provider,
            told_by_host,
        )
        .await
    }

    async fn push_service_in_use(&self) -> Result<Option<ServiceInUse>, String> {
        Ok(push_service()?.in_use())
    }

    async fn is_on(&self) -> Result<bool, String> {
        let state = self.state();
        Ok(state.server.status().running || state.relay.status().running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A notice's receipt reaches the backend only as short tokens, so a
    /// window cannot hand it a text or a field the backend does not know.
    #[test]
    fn a_notice_receipt_is_sent_only_as_tokens() {
        let receipt = |notice: &str, status: &str, reason: Option<&str>| HubNoticeReceipt {
            notice: notice.into(),
            subscriber: format!("s.{}", "a".repeat(32)),
            status: status.into(),
            reason: reason.map(str::to_string),
        };
        assert_eq!(
            receipt("n.1", "not_sent", Some("muted")).body(),
            Some(serde_json::json!({
                "schemaVersion": 1,
                "notice": "n.1",
                "subscriber": format!("s.{}", "a".repeat(32)),
                "desktop": { "status": "not_sent", "reason": "muted" },
            }))
        );
        assert_eq!(
            receipt("n.1", "shown", None).body().unwrap()["desktop"],
            serde_json::json!({ "status": "shown" })
        );
        // An agent's kept notice is named by its place in the conversation.
        let kept = format!("cnv-{}:9", "a".repeat(32));
        assert_eq!(
            receipt(&kept, "shown", None).body().unwrap()["notice"],
            serde_json::json!(kept)
        );
        for refused in [
            receipt("n 1", "shown", None),
            receipt("n.1", "cnv:9", None),
            receipt("n.1", "", None),
            receipt("n.1", "failed", Some("could not \n show")),
            receipt(&"n".repeat(65), "shown", None),
        ] {
            assert_eq!(refused.body(), None);
        }
        assert!(
            serde_json::from_value::<HubNoticeReceipt>(serde_json::json!({
                "notice": "n.1", "subscriber": "s.1", "status": "shown", "text": "x"
            }))
            .is_err()
        );
    }

    /// A relayed notice reaches this computer's backend only with a server
    /// name the hub takes, push ids and a text within the size it reads.
    #[test]
    fn a_relayed_notice_is_sent_only_in_the_shape_the_hub_takes() {
        let relayed =
            |server: &str, notice: &str, key: Option<&str>, text: &str| HubRelayedNotice {
                server: server.into(),
                notice: notice.into(),
                key: key.map(str::to_string),
                text: text.into(),
                on_host: None,
            };
        assert_eq!(
            relayed("build box", "n.1", Some("agent-1"), "done").body(&[]),
            Some(serde_json::json!({
                "schemaVersion": 1,
                "text": "done",
                "origin": { "server": "build box", "notice": "n.1", "key": "agent-1" },
            }))
        );
        assert_eq!(
            relayed("build box", "n.1", None, "done").body(&[]).unwrap()["origin"],
            serde_json::json!({ "server": "build box", "notice": "n.1" })
        );
        let told = ["phone-1".to_string()];
        assert_eq!(
            relayed("build box", "n.1", None, "done")
                .body(&told)
                .unwrap()["origin"],
            serde_json::json!({ "server": "build box", "notice": "n.1", "toldByHost": ["phone-1"] })
        );
        for refused in [
            relayed("", "n.1", None, "done"),
            relayed("\u{200B}\u{FEFF} \n build box", "n.1", None, "done"),
            relayed("build box", "n 1", None, "done"),
            relayed("build box", &"n".repeat(65), None, "done"),
            relayed("build box", "n.1", Some("agent/1"), "done"),
            relayed("build box", "n.1", Some(&"k".repeat(65)), "done"),
            relayed("build box", "n.1", None, ""),
            relayed("build box", "n.1", None, &"x".repeat(1_121)),
        ] {
            assert_eq!(refused.body(&[]), None);
        }
        assert!(
            serde_json::from_value::<HubRelayedNotice>(serde_json::json!({
                "server": "build box", "notice": "n.1", "text": "x", "sender": {}
            }))
            .is_err()
        );
    }

    /// The person's name for a server is shown by what the hub takes of it,
    /// rather than refused for a character nobody sees.
    #[test]
    fn a_server_is_shown_by_what_the_hub_takes_of_its_name() {
        for (name, shown) in [
            ("build box", Some("build box")),
            ("  build box  ", Some("build box")),
            ("build box\nsecond line", Some("build box")),
            ("build\r\nbox", Some("build")),
            (
                "\u{1F469}\u{200D}\u{1F4BB} dev",
                Some("\u{1F469}\u{1F4BB} dev"),
            ),
            ("\u{FEFF}build\tbox\u{00AD}", Some("buildbox")),
            ("build\u{202E}box", Some("buildbox")),
            ("\u{200B} \u{2060}", None),
            ("", None),
        ] {
            assert_eq!(shown_server_name(name).as_deref(), shown, "{name:?}");
        }
        let long = format!("{}{}", "서".repeat(60), "\u{1F600}".repeat(10));
        let cut = shown_server_name(&long).unwrap();
        assert_eq!(cut.chars().count(), 64);
        assert_eq!(cut, format!("{}{}", "서".repeat(60), "\u{1F600}".repeat(4)));
        assert_eq!(
            shown_server_name(&format!("{} x", "a".repeat(63))).as_deref(),
            Some("a".repeat(63).as_str()),
            "a name cut before a space ends without it"
        );
    }

    /// Only a rate-limited answer asks the window to try again.
    #[test]
    fn only_a_rate_limited_relay_is_tried_again() {
        assert_eq!(
            retry_after_ms(
                &serde_json::json!({ "status": "rate_limited", "retryAfterMs": 20_000 })
            ),
            Some(20_000)
        );
        assert_eq!(
            retry_after_ms(&serde_json::json!({ "status": "rate_limited" })),
            Some(1_000)
        );
        for answer in ["delivered", "not_delivered"] {
            assert_eq!(
                retry_after_ms(&serde_json::json!({ "status": answer })),
                None
            );
        }
    }

    #[tokio::test]
    async fn the_team_space_is_the_hub_s_team_link_and_only_then_what_it_hosts() {
        let asked = std::cell::Cell::new(false);
        let hosted = |_| async {
            asked.set(true);
            2
        };
        let off = super::team_space_of(&["host.v1".to_string()], None, hosted).await;
        assert_eq!(off, super::HubTeamSpace::default());
        assert!(!asked.get(), "no list where it is not offered");
        let link = ["host.v1".to_string(), "team_link.v1".to_string()];
        let on = super::team_space_of(&link, Some("relay.example:443"), |on| async move {
            assert!(on);
            2
        })
        .await;
        assert_eq!(
            on,
            super::HubTeamSpace {
                offered: false,
                link: true,
                hosted: 2,
                hosting: None,
            }
        );
        // Offered and off: Settings can turn it on, and the workspaces hosted
        // here wait for it. Nothing is founded then, so no reason is given.
        let choice = ["host.v1".to_string(), "team_link_choice.v1".to_string()];
        let offered = super::team_space_of(&choice, None, |on| async move {
            assert!(!on, "nothing is settled while it is off");
            2
        })
        .await;
        assert_eq!(
            offered,
            super::HubTeamSpace {
                offered: true,
                link: false,
                hosted: 2,
                hosting: None,
            }
        );
        // No relay yet: phones can't reach it, and the hub founds nothing.
        let unrouted = super::team_space_of(&link, None, |_| async { 0 }).await;
        assert_eq!(unrouted.hosting, Some("route"));
    }

    /// The screen's reply crosses the window boundary as the TypeScript bridge
    /// writes it, and a reading outside 0–100 is clamped rather than wrapped.
    #[test]
    fn the_account_reply_survives_the_window_boundary() {
        let reply: HubSessionAccountReply = serde_json::from_value(serde_json::json!({
            "outcome": "scheduled",
            "accounts": [
                { "accountId": null, "current": false, "pending": false },
                {
                    "accountId": "account-work", "label": "Work", "current": true, "pending": false,
                    "usage": { "usedPercent": 104.2, "window": "weekly", "resetsIn": "2d 4h" },
                    "separateLimits": [
                        { "name": "Fable 5.1", "usedPercent": 99.6, "window": "weekly", "resetsIn": "1d 2h" },
                        { "name": " ", "usedPercent": 7.2, "resetsIn": "" },
                    ],
                    "agentRan": true,
                },
                {
                    "accountId": "account-spare", "label": "Spare", "current": false, "pending": true,
                    "usage": { "usedPercent": 11.6, "window": "five_hour", "resetsIn": " " },
                    "agentRan": false,
                },
            ],
        }))
        .expect("the bridge's reply deserializes");
        let result = reply.into_result();
        assert_eq!(result.outcome, SessionAccountOutcome::Scheduled);
        assert_eq!(result.accounts[0].account_id, None);
        let work = result.accounts[1].usage.as_ref().expect("usage");
        assert_eq!(work.used_percent, 100);
        assert_eq!(work.window, UsageWindow::Weekly);
        assert_eq!(
            result.accounts[1].separate_limits,
            [
                SeparateLimitUsage {
                    name: Some("Fable 5.1".to_string()),
                    used_percent: 100,
                    window: Some(UsageWindow::Weekly),
                    resets_in: Some("1d 2h".to_string()),
                },
                SeparateLimitUsage {
                    name: None,
                    used_percent: 7,
                    window: None,
                    resets_in: None,
                },
            ]
        );
        let spare = result.accounts[2].usage.as_ref().expect("usage");
        assert_eq!(spare.used_percent, 12);
        assert_eq!(spare.resets_in, None);
        assert!(result.accounts[2].pending);
        assert!(result.accounts[2].separate_limits.is_empty());
        // Whether an agent ran crosses as the bridge said it, and the default
        // account, which the bridge never marks, stays unknown.
        assert_eq!(result.accounts[0].agent_ran, None);
        assert_eq!(result.accounts[1].agent_ran, Some(true));
        assert_eq!(result.accounts[2].agent_ran, Some(false));
    }

    /// The bridge's reply as `agentSettingBridge.ts` writes it: an applied
    /// setting carries nothing else, and a refusal keeps its code.
    #[test]
    fn the_agent_setting_reply_survives_the_window_boundary() {
        let applied: HubAgentSettingReply =
            serde_json::from_value(serde_json::json!({ "applied": true })).expect("applied");
        assert_eq!(applied.into_result(), HubAgentSettingResult::applied());

        let refused: HubAgentSettingReply = serde_json::from_value(serde_json::json!({
            "applied": false,
            "code": "agent_unknown",
            "detail": "This computer has no such agent",
        }))
        .expect("refused");
        let result = refused.into_result();
        assert!(!result.applied);
        assert_eq!(result.code, Some(AgentSettingRefusal::AgentUnknown));

        let bare: HubAgentSettingReply =
            serde_json::from_value(serde_json::json!({ "applied": false })).expect("bare");
        assert_eq!(bare.into_result().code, Some(AgentSettingRefusal::Unknown));
    }

    #[test]
    fn an_account_refusal_keeps_its_code_and_drops_any_accounts() {
        let reply: HubSessionAccountReply = serde_json::from_value(serde_json::json!({
            "outcome": "refused",
            "accounts": [{ "accountId": "account-work", "label": "Work" }],
            "detail": "That account is no longer registered on this computer.",
            "code": "account_missing",
        }))
        .expect("reads");
        let result = reply.into_result();
        assert_eq!(result.outcome, SessionAccountOutcome::Refused);
        assert_eq!(result.code.as_deref(), Some("account_missing"));
        assert!(result.accounts.is_empty());
    }

    #[test]
    fn git_status_reply_deserializes_as_one_named_value() {
        let reply: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [{ "path": "src/main.ts", "status": "M" }],
            "branch": "main",
            "ahead": 2,
            "behind": 0,
            "baseRef": "origin/main",
            "detail": null
        }))
        .expect("typed git status reply");

        assert_eq!(reply.files.len(), 1);
        assert_eq!(reply.branch.as_deref(), Some("main"));
        assert_eq!(reply.ahead, Some(2));
        assert_eq!(reply.behind, Some(0));
        assert_eq!(reply.base_ref.as_deref(), Some("origin/main"));
        assert_eq!(reply.detail, None);
    }

    /// 커밋 탭이 물어 얻은 값이 폰까지 가야 한다.
    ///
    /// 이 구조체에 `commits` 자리가 없던 동안, 브리지는 커밋을 다 읽어
    /// 보내는데 serde 가 모르는 필드로 버렸다 — 화면 쪽 코드는 완성돼 보이고
    /// 폰은 계속 "노트북이 아직 안 보냅니다" 를 그렸다. 여기서 두 값을 함께
    /// 붙잡아 둔다.
    #[test]
    fn the_commits_tab_answer_survives_the_window_boundary() {
        let reply: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [],
            "branch": "fix/payment-retry",
            "commits": [{
                "short_sha": "1fb0321",
                "subject": "fix(disk): size the guard to this volume",
                "author": "kattpish",
                "when": "2 hours ago"
            }],
            "commits_read": true
        }))
        .expect("typed git status reply");

        let result = reply.into_result();

        assert!(result.commits_read);
        assert_eq!(result.commits.len(), 1);
        assert_eq!(result.commits[0].short_sha, "1fb0321");
    }

    /// 브랜치 카드는 물어본 탭의 개수만 말한다.
    ///
    /// 커밋 탭과 PR 탭의 답은 파일을 싣지 않는다. 그 빈 목록이 "깨끗하다" 로
    /// 읽히면 더러운 워크트리 위에 "0 changed" 가 그려진다.
    #[test]
    fn only_the_tab_that_read_the_files_may_claim_a_count() {
        let changes: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [{ "path": "src/main.ts", "status": "M" }], "files_read": true
        }))
        .expect("typed git status reply");
        let commits: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [], "commits": [], "commits_read": true
        }))
        .expect("typed git status reply");

        assert!(changes.into_result().files_read);
        assert!(!commits.into_result().files_read);
    }

    /// 커밋이 **없다**는 답과, 못 물어봤다는 침묵은 다른 사실이다.
    ///
    /// base 에 그대로 앉은 워크트리가 여기서 가장 흔한 상태다. 빈 목록만으로
    /// 가르면 그 정상 상태가 전부 "아직 안 보냅니다" 로 보인다.
    #[test]
    fn no_commits_is_an_answer_and_silence_is_not() {
        let answered: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [], "commits": [], "commits_read": true
        }))
        .expect("typed git status reply");
        let silent: HubGitStatusReply = serde_json::from_value(serde_json::json!({ "files": [] }))
            .expect("typed git status reply");

        assert!(answered.into_result().commits_read);
        assert!(!silent.into_result().commits_read);
    }

    /// PR 탭도 같은 경계를 넘어야 한다. `review` 없이 `review_read` 만 참인
    /// 답이 "아직 리뷰가 없다" 이고, 그건 만들기 버튼이 존재하는 이유다.
    #[test]
    fn the_pull_request_tab_answer_survives_the_window_boundary() {
        let open: HubGitStatusReply = serde_json::from_value(serde_json::json!({
            "files": [],
            "review": {
                "number": 42,
                "title": "Size the build-storage guard to this volume",
                "state": "OPEN",
                "url": "https://example.invalid/pull/42",
                "is_draft": false,
                "base_ref": "main"
            },
            "review_read": true
        }))
        .expect("typed git status reply");
        let none: HubGitStatusReply =
            serde_json::from_value(serde_json::json!({ "files": [], "review_read": true }))
                .expect("typed git status reply");

        let open = open.into_result();
        assert!(open.review_read);
        assert_eq!(open.review.expect("a review").number, 42);

        let none = none.into_result();
        assert!(none.review_read);
        assert!(none.review.is_none());
    }
}

/// 화면이 사이드바 배치를 내려보낸다.
///
/// store 가 바뀔 때마다 부른다. 통째로 갈아 끼우는 이유는 [`LayoutState`] 의
/// 시험에 적혀 있다 — 합치면 사이드바에서 지운 세션을 폰에서 지울 방법이 없다.
///
/// 실패할 것이 없다. 판단은 폰이 하고(자리 없는 세션은 그리지 않는다), 여기서
/// 하는 일은 받아 두는 것뿐이다.
#[tauri::command]
pub fn hub_set_sidebar_layout(state: tauri::State<'_, HubState>, layout: SidebarLayout) {
    state.screen.publish_layout(&state.layout, layout);
}

/// 화면이 읽어 온 변경 목록을 기다리는 왕복에 돌려준다.
///
/// 모르는 `request_id` 는 거짓을 돌려준다. 마감을 넘긴 왕복이 정상적으로 그렇게
/// 되고, 그것은 화면의 잘못이 아니다.
/// 화면이 읽어 온 답. 탭마다 채워지는 자리가 다르다.
///
/// **탭이 묻는 값들은 여기 이름이 있어야 한다.** 이 구조체는
/// `deny_unknown_fields` 가 아니라서, 화면이 보낸 필드에 여기 짝이 없으면
/// serde 가 조용히 버린다 — 커밋 탭과 PR 탭이 정확히 그렇게, 브리지가 값을
/// 다 계산해 놓고도 폰까지 아무것도 못 보내는 상태로 있었다. 새 탭을 붙일 때
/// 이 구조체를 같이 고치지 않으면 화면 쪽 코드는 완성돼 보이는데 폰은 계속
/// "아직 안 보냅니다" 를 그린다.
///
/// 이름은 `camelCase` 로 읽는다(`baseRef`). 두 read 플래그만 그대로 두는데,
/// 그것이 폰까지 가는 이름이고 여기서 이름을 갈면 한 사실이 세 이름을 갖는다.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGitStatusReply {
    files: Vec<GitFileChange>,
    branch: Option<String>,
    ahead: Option<u32>,
    behind: Option<u32>,
    base_ref: Option<String>,
    detail: Option<String>,
    /// 거절의 종류. 폰이 문장이 아니라 이 값으로 분기한다.
    #[serde(default)]
    code: Option<String>,
    /// 파일 목록을 실제로 물어봤나. 커밋 탭과 PR 탭의 답은 파일을 싣지
    /// 않으므로, 그 빈 목록이 "깨끗하다" 로 읽히면 안 된다.
    #[serde(default, rename = "files_read")]
    files_read: bool,
    /// 기준 브랜치 이후의 커밋들. 커밋 탭이 물었을 때만 온다.
    #[serde(default)]
    commits: Vec<GitCommit>,
    /// 커밋을 실제로 물어봤나. 빈 목록 하나로 "없다" 와 "못 물어봤다" 를 함께
    /// 나르지 않으려고 따로 온다.
    #[serde(default, rename = "commits_read")]
    commits_read: bool,
    /// 이 브랜치에 열린 리뷰. 없으면 `review_read` 가 참인지로 갈라 읽는다.
    #[serde(default)]
    review: Option<GitReview>,
    #[serde(default, rename = "review_read")]
    review_read: bool,
    /// 이 저장소의 브랜치들. 전환 시트가 물었을 때만 온다.
    #[serde(default)]
    branches: Vec<GitBranch>,
    #[serde(default, rename = "branches_read")]
    branches_read: bool,
    /// 커밋 하나의 메시지 본문. 커밋 상세가 물었을 때만 온다.
    #[serde(default, rename = "commit_body")]
    commit_body: Option<String>,
    /// 리뷰를 부탁할 만한 사람들. 리뷰어 시트가 물었을 때만 온다.
    #[serde(default)]
    reviewers: Vec<GitReviewer>,
    #[serde(default, rename = "reviewers_read")]
    reviewers_read: bool,
}

impl HubGitStatusReply {
    fn into_result(self) -> HubGitStatusResult {
        // 이유가 붙어 오면 못 읽은 것이다. 빈 목록과 갈라 두는 이유는
        // `git_status.rs` 에 있다 — 깨끗한 저장소와 못 읽은 저장소는 다른 사실이다.
        match self.detail {
            // 이유가 붙어 와도 브랜치는 버리지 않는다. 화면이 그것을 읽었다면
            // 폰이 그것을 못 볼 이유가 없다.
            Some(reason) => match self.code {
                Some(code) => HubGitStatusResult::refused_with_code(reason, code, self.branch),
                None => HubGitStatusResult::refused_knowing(reason, self.branch),
            },
            None => HubGitStatusResult {
                files_read: self.files_read,
                commits: self.commits,
                commits_read: self.commits_read,
                branches: self.branches,
                branches_read: self.branches_read,
                reviewers: self.reviewers,
                reviewers_read: self.reviewers_read,
                commit_body: self.commit_body,
                review: self.review,
                review_read: self.review_read,
                ..HubGitStatusResult::read(
                    self.files,
                    BranchFacts {
                        branch: self.branch,
                        ahead: self.ahead,
                        behind: self.behind,
                        base_ref: self.base_ref,
                    },
                )
            },
        }
    }
}

/// 화면이 원격 상자에 소스 컨트롤을 물을 때 쓴다.
///
/// # 왜 화면이 직접 SSH 를 열지 않는가
///
/// 열쇠는 여기 있다. 그리고 어느 상자인지도 여기서 정한다 — 화면은 `box_id`
/// 하나를 말하고, 그 id 는 화면이 스스로 내려보낸 배치표에 있는 것이다
/// (`LayoutState::remote_host`). 호스트도, 경로도, 리비전도 화면이 짓지 않는다.
///
/// # 실패는 왜 `Err` 인가
///
/// 부르는 쪽(`gitStatusBridge`)이 이 실패를 **`session_elsewhere` 로 되돌려야**
/// 하기 때문이다. 폰은 그 코드에서만 자기 SSH 로 폴백한다. 이 노트북이 그
/// 상자에 못 닿는 경우(그 상자가 이 노트북의 `known_hosts` 에 없다든가)는
/// 실제로 있고, 그때 폰은 자기 힘으로 읽을 수 있다 — 여기서 다른 코드를 만들면
/// 그 길이 막힌다.
#[tauri::command]
pub async fn hub_remote_git_status(
    state: tauri::State<'_, HubState>,
    box_id: String,
    session_id: String,
    workspace_id: String,
    want: Option<String>,
) -> Result<RemoteGitStatus, String> {
    let host = state
        .layout
        .remote_host(&box_id)
        .ok_or_else(|| format!("no_remote_host:{box_id}"))?;
    let want = match want.as_deref() {
        Some("commits") => hmux_ssh_transport::SourceControlWant::Commits,
        Some("pull_request") => hmux_ssh_transport::SourceControlWant::PullRequest,
        _ => hmux_ssh_transport::SourceControlWant::Changes,
    };
    let request_id = format!("hub-scm-{box_id}");
    let document = tauri::async_runtime::spawn_blocking(move || {
        crate::remote_hmux::hub_remote_source_control(
            &host,
            request_id,
            session_id,
            workspace_id,
            want,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(RemoteGitStatus::from(document))
}

/// 원격 상자의 답을 화면이 쓰는 모양으로. 프로토콜 타입을 그대로 내보내지
/// 않는 이유는 [`HubGitStatusReply`] 와 같다 — 약속과 화면은 따로 움직인다.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStatus {
    /// `read` | `not_versioned` | `unavailable`.
    pub kind: String,
    /// `unavailable` 일 때만. 상자가 민 닫힌 낱말이다.
    pub reason: Option<String>,
    pub branch: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub base_ref: Option<String>,
    pub files: Vec<GitFileChange>,
    pub files_read: bool,
    pub commits: Vec<GitCommit>,
    pub commits_read: bool,
    /// 커밋을 못 읽은 이유. 못 물어본 것과 갈라 둔다.
    pub commits_reason: Option<String>,
    pub review: Option<GitReview>,
    pub review_read: bool,
    pub review_reason: Option<String>,
}

impl From<hmux_ssh_transport::SourceControlDocument> for RemoteGitStatus {
    fn from(document: hmux_ssh_transport::SourceControlDocument) -> Self {
        use hmux_ssh_transport::{SourceControlBody, SourceControlCommits, SourceControlReview};
        let empty = |kind: &str, reason: Option<String>| Self {
            kind: kind.to_string(),
            reason,
            branch: None,
            ahead: None,
            behind: None,
            base_ref: None,
            files: Vec::new(),
            files_read: false,
            commits: Vec::new(),
            commits_read: false,
            commits_reason: None,
            review: None,
            review_read: false,
            review_reason: None,
        };
        match document.body {
            SourceControlBody::NotVersioned => empty("not_versioned", None),
            SourceControlBody::Unavailable { reason } => empty("unavailable", Some(reason)),
            SourceControlBody::Read(snapshot) => {
                let (commits, commits_read, commits_reason) = match snapshot.commits {
                    Some(SourceControlCommits::Read { commits, .. }) => (
                        commits
                            .into_iter()
                            .map(|commit| GitCommit {
                                short_sha: commit.short_sha,
                                subject: commit.subject,
                                author: commit.author,
                                when: commit.when,
                            })
                            .collect(),
                        true,
                        None,
                    ),
                    Some(SourceControlCommits::Unavailable { reason }) => {
                        (Vec::new(), false, Some(reason))
                    }
                    None => (Vec::new(), false, None),
                };
                let (review, review_read, review_reason) = match snapshot.review {
                    Some(SourceControlReview::Open(open)) => (
                        Some(GitReview {
                            number: open.number,
                            title: open.title,
                            state: open.state,
                            url: open.url,
                            is_draft: open.is_draft,
                            base_ref: open.base_ref,
                            // 상자의 게이트웨이는 체크도 리뷰어도 읽지 않는다.
                            // 못 물어본 것이지 "없다" 가 아니므로, 없는 채로 둔다.
                            requested_reviewers: Vec::new(),
                            review_decision: String::new(),
                            checks: None,
                        }),
                        true,
                        None,
                    ),
                    // 물어봤고, 아직 없다. 만들기 버튼이 존재하는 상태다.
                    Some(SourceControlReview::None) => (None, true, None),
                    Some(SourceControlReview::Unavailable { reason }) => {
                        (None, false, Some(reason))
                    }
                    None => (None, false, None),
                };
                Self {
                    kind: "read".to_string(),
                    reason: None,
                    branch: snapshot.branch,
                    ahead: snapshot.ahead,
                    behind: snapshot.behind,
                    base_ref: snapshot.base_ref,
                    files: snapshot
                        .files
                        .into_iter()
                        .map(|file| GitFileChange {
                            path: file.path,
                            status: file.status,
                            old_path: file.old_path,
                            added: file.added,
                            deleted: file.deleted,
                            // 상자는 HEAD 대비 비교를 하지 않는다. 모른다고
                            // 말하는 것이 맞다 — 거짓으로 접으면 그 상자의 모든
                            // 줄이 "커밋할 것 없음" 으로 그려진다. 어차피 쓰기는
                            // 이 경로로 갈 수 없다(SSH 페어링 키는 읽기 전용).
                            uncommitted: None,
                        })
                        .collect(),
                    files_read: snapshot.files_read,
                    commits,
                    commits_read,
                    commits_reason,
                    review,
                    review_read,
                    review_reason,
                }
            }
        }
    }
}

/// 화면이 "지금 띄울 수 있는 자리와 종류" 를 내려보낸다.
///
/// [`hub_set_sidebar_layout`] 과 같은 모양이고 같은 이유다 — 통째로 갈아 끼운다.
/// 합치면 화면에서 지운 폴더를 폰에서 지울 방법이 없다.
///
/// 실패할 것이 없다. 판단은 폰이 하고(누를 수 없는 자리는 그리되 눌리지 않는다),
/// 여기서 하는 일은 받아 두는 것뿐이다.
#[tauri::command]
pub fn hub_publish_launch_offer(
    state: tauri::State<'_, HubState>,
    targets: Vec<dure_hub_protocol::launch_offer::LaunchTarget>,
    kinds: Vec<dure_hub_protocol::launch_offer::AgentKind>,
) {
    state.screen.publish_launch_offer(
        &state.launch,
        dure_hub_protocol::launch_offer::HubLaunchOffer::published(targets, kinds),
    );
}

/// The person's alert rules, from the notification settings: at start-up and
/// on each change. They reach the backend's hub only when it takes them
/// (`host.rs`); its own alerts follow them while the app is closed.
/// `agent_messages` is the desktop's "Messages from agents" under its master
/// switch (#1246 S3 PR 8c). A finished turn alerts nothing by itself
/// (#3124), so no rule follows the finished turns of managed agents.
#[tauri::command]
pub fn hub_publish_alert_rules(state: tauri::State<'_, HubState>, agent_messages: bool) {
    state
        .screen
        .publish_alert_rules(dure_phone_hub::alerts::AlertRules { agent_messages });
}

/// The person's alert choices, for the phone hub of the Host the backend
/// profile `profile_id` reaches (#2247). One without a hub of its own is told
/// nothing. A failure is the screen's to try again.
#[tauri::command]
pub async fn hub_tell_host_alert_choices(
    app: tauri::AppHandle,
    profile_id: String,
    choices: super::host_hub::AlertChoices,
) -> Result<(), String> {
    let hub = &super::host_hub::HostHub::on(&app, &profile_id);
    let turns = &app.state::<HubState>().host_turns;
    turns.note(&profile_id, choices);
    turns
        .take(
            &profile_id,
            |latest| async move { hub.follow(&latest).await },
        )
        .await
        .transpose()
        .map(drop)
        .map_err(|error| error.wire_code().to_owned())
}

/// 화면이 띄운 결과를 기다리는 왕복에 돌려준다.
///
/// 모르는 `request_id` 는 거짓을 돌려준다. 마감을 넘긴 왕복이 정상적으로 그렇게
/// 되고, 그것은 화면의 잘못이 아니다.
#[tauri::command]
pub fn hub_start_agent_result(
    state: tauri::State<'_, HubState>,
    request_id: String,
    result: HubStartAgentReply,
) -> bool {
    state
        .pending_launch
        .settle(&request_id, result.into_result())
}

/// 화면이 돌려주는 시작 결과.
///
/// 프로토콜 타입을 그대로 받지 않는 이유는 [`HubGitStatusReply`] 와 같다 — 약속과
/// 화면은 따로 움직인다. 그리고 이 방향이라야 `hub_start_agent_version` 을 화면이
/// 채우지 않는다: 판을 아는 것은 이쪽이다.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStartAgentReply {
    started: bool,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

impl HubStartAgentReply {
    fn into_result(self) -> HubStartAgentResult {
        if self.started {
            // 세션 id 가 없어도 뜬 것은 뜬 것이다 — 접으면 잘 뜬 에이전트가
            // 실패로 보이고, 사람은 같은 것을 한 번 더 띄운다.
            return HubStartAgentResult::started(
                self.agent_id.unwrap_or_default(),
                self.session_id,
            );
        }
        HubStartAgentResult::refused_with_code(
            self.detail
                .unwrap_or_else(|| "The desktop did not provide a reason".to_string()),
            self.code.unwrap_or_else(|| "failed".to_string()),
        )
    }
}

/// The screen's answer to a phone's account read or switch.
///
/// An unknown `request_id` returns false: a round trip past its deadline
/// normally ends that way, and that is not the screen's fault.
#[tauri::command]
pub fn hub_session_account_result(
    state: tauri::State<'_, HubState>,
    request_id: String,
    result: HubSessionAccountReply,
) -> bool {
    state
        .pending_account
        .settle(&request_id, result.into_result())
}

/// The screen's answer to a phone's agent setting. An unknown `request_id`
/// returns false, as for [`hub_session_account_result`].
#[tauri::command]
pub fn hub_agent_setting_result(
    state: tauri::State<'_, HubState>,
    request_id: String,
    result: HubAgentSettingReply,
) -> bool {
    state
        .pending_agent_setting
        .settle(&request_id, result.into_result())
}

/// What the screen sends back. Not the protocol type, for the reason
/// [`HubStartAgentReply`] gives.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubAgentSettingReply {
    applied: bool,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    code: Option<AgentSettingRefusal>,
}

impl HubAgentSettingReply {
    fn into_result(self) -> HubAgentSettingResult {
        if self.applied {
            return HubAgentSettingResult::applied();
        }
        HubAgentSettingResult::refused(
            self.detail
                .unwrap_or_else(|| "The desktop did not provide a reason".to_string()),
            self.code.unwrap_or(AgentSettingRefusal::Unknown),
        )
    }
}

/// What the screen sends back.
///
/// Not the protocol type, for the reason [`HubStartAgentReply`] gives: the
/// promise and the screen move separately, and the version is this side's to
/// fill. Percentages arrive as the screen's numbers and are clamped here, so a
/// reading outside 0–100 never reaches the phone as a different claim.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSessionAccountReply {
    outcome: SessionAccountOutcome,
    #[serde(default)]
    accounts: Vec<HubSessionAccountChoiceReply>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubSessionAccountChoiceReply {
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    current: bool,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    usage: Option<HubAccountUsageReply>,
    #[serde(default)]
    separate_limits: Vec<HubSeparateLimitReply>,
    #[serde(default)]
    agent_ran: Option<bool>,
    #[serde(default)]
    unnamed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubAccountUsageReply {
    used_percent: f64,
    window: UsageWindow,
    #[serde(default)]
    resets_in: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubSeparateLimitReply {
    #[serde(default)]
    name: Option<String>,
    used_percent: f64,
    #[serde(default)]
    window: Option<UsageWindow>,
    #[serde(default)]
    resets_in: Option<String>,
}

/// The screen's percentage as the phone may read it: clamped first, so the
/// cast cannot wrap or saturate into a different claim, and none at all for
/// a number that is not one.
fn reply_percent(used_percent: f64) -> Option<u8> {
    used_percent
        .is_finite()
        .then(|| used_percent.clamp(0.0, 100.0).round() as u8)
}

/// A blank reset or name says nothing, so it is not sent as one.
fn reply_text(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

impl HubSessionAccountReply {
    fn into_result(self) -> HubSessionAccountResult {
        if self.outcome == SessionAccountOutcome::Refused {
            return HubSessionAccountResult::refused(
                self.detail
                    .unwrap_or_else(|| "The desktop did not provide a reason".to_string()),
                self.code.unwrap_or_else(|| "failed".to_string()),
            );
        }
        let accounts = self
            .accounts
            .into_iter()
            .map(|choice| SessionAccountChoice {
                account_id: choice.account_id,
                label: choice.label,
                current: choice.current,
                pending: choice.pending,
                usage: choice.usage.and_then(|usage| {
                    Some(AccountUsage {
                        used_percent: reply_percent(usage.used_percent)?,
                        window: usage.window,
                        resets_in: reply_text(usage.resets_in),
                    })
                }),
                separate_limits: choice
                    .separate_limits
                    .into_iter()
                    .filter_map(|limit| {
                        Some(SeparateLimitUsage {
                            name: reply_text(limit.name),
                            used_percent: reply_percent(limit.used_percent)?,
                            window: limit.window,
                            resets_in: reply_text(limit.resets_in),
                        })
                    })
                    .collect(),
                agent_ran: choice.agent_ran,
                unnamed: choice.unnamed,
            })
            .collect();
        let mut result = HubSessionAccountResult::answered(self.outcome, accounts);
        result.detail = self.detail;
        result.code = self.code;
        result
    }
}

/// The push service phone alerts go to now, for Settings → Mobile. None
/// when the backend that hosts the phones does not say.
#[tauri::command]
pub async fn hub_push_service(app: tauri::AppHandle) -> Result<Option<ServiceInUse>, String> {
    host::task(&app)?
        .inside(move |route| async move {
            phones::push_service_in_use(&phones::AppHubs(&app), route).await
        })
        .await
}

/// Whether phones can reach this computer now, for Settings → Mobile.
#[tauri::command]
pub async fn hub_connection_on(app: tauri::AppHandle) -> Result<bool, String> {
    host::task(&app)?
        .inside(
            move |route| async move { phones::connection_on(&phones::AppHubs(&app), route).await },
        )
        .await
}

/// What the window that shows the app's alerts did with a notice a backend
/// told it (`dure notify`, #1246 S3 PR 8b), under the subscriber the feed
/// named. The backend counts it only for a notice it told that
/// subscriber, within its wait, and reads the status and reason in a closed
/// set of its own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubNoticeReceipt {
    notice: String,
    subscriber: String,
    status: String,
    #[serde(default)]
    reason: Option<String>,
}

impl HubNoticeReceipt {
    /// The receipt's body, when its ids are ones a backend gives and the rest
    /// are short tokens as the backend names them.
    fn body(&self) -> Option<serde_json::Value> {
        let token = |value: &str| {
            !value.is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        };
        let valid = dure_hub_protocol::notice::is_notice_id(&self.notice)
            && dure_hub_protocol::notice::is_notice_id(&self.subscriber)
            && token(&self.status)
            && self.reason.as_deref().is_none_or(token);
        valid.then(|| {
            let mut desktop = serde_json::json!({ "status": self.status });
            if let Some(reason) = &self.reason {
                desktop["reason"] = serde_json::json!(reason);
            }
            serde_json::json!({
                "schemaVersion": 1,
                "notice": self.notice,
                "subscriber": self.subscriber,
                "desktop": desktop,
            })
        })
    }
}

/// Tell the backend of `profile_id`, the one whose feed told the window of
/// the notice, what became of it on the desktop.
#[tauri::command]
pub async fn hub_notice_receipt(
    app: tauri::AppHandle,
    profile_id: String,
    receipt: HubNoticeReceipt,
) -> Result<(), String> {
    let Some(body) = receipt.body() else {
        return Err("The notice receipt is invalid".into());
    };
    app.state::<crate::dure_backend_transport::DureBackendTransportState>()
        .request_result(&profile_id, "phone_hub.notice_receipt", body, None)
        .await
        .map(|_| ())
        .map_err(|error| error.code().to_owned())
}

/// A server's notice that the window showed, for this computer's phones
/// (#1246 S3 PR 8c). `server` is the app's own name for that server, never
/// one the server gave. This computer's backend checks it all again, charges
/// the server's one budget, mints its own id and tells no app, so the notice
/// is never relayed twice.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubRelayedNotice {
    server: String,
    /// The server's id of the notice.
    notice: String,
    /// The key the phone lists the sender under, when it is an agent there.
    #[serde(default)]
    key: Option<String>,
    text: String,
    /// The Host the sender runs on, whose own phone hub may have told a phone
    /// of it already (#2247).
    #[serde(default)]
    on_host: Option<super::host_hub::OnHost>,
}

/// The longest notice text the backend reads, before its code points are
/// counted.
const MAX_NOTICE_TEXT_BYTES: usize = 1_120;
/// The longest server name the hub shows, in code points.
const MAX_SERVER_NAME: usize = 64;

/// The person's name for a server as the hub takes it: its first line,
/// without the characters the notice rules refuse (controls, and those nobody
/// sees or that reorder text), cut to 64 code points. None when nothing is
/// left.
pub(super) fn shown_server_name(name: &str) -> Option<String> {
    let line = name.split(['\n', '\r']).next().unwrap_or_default();
    let kept: String = line
        .chars()
        .filter(|character| {
            !character.is_control() && !dure_hub_protocol::notice::is_unseen_character(*character)
        })
        .collect();
    let cut: String = kept.trim().chars().take(MAX_SERVER_NAME).collect();
    let cut = cut.trim_end();
    dure_hub_protocol::notice::check_server_name(cut)
        .is_ok()
        .then(|| cut.to_string())
}

/// The person's name for a server as the desktop and the phones show it: the
/// one cleaning, so a desktop title and the phone's "via …" read the same.
#[tauri::command]
pub fn hub_shown_server_name(name: String) -> Option<String> {
    shown_server_name(&name)
}

impl HubRelayedNotice {
    /// The request's body, when something is left of the server's name, the
    /// ids are short push ids and the text is within the size the backend
    /// reads. The backend checks the text's characters. `told_by_host` are the
    /// phones that have it from the server, by device id.
    fn body(&self, told_by_host: &[String]) -> Option<serde_json::Value> {
        let server = shown_server_name(&self.server)?;
        let valid = dure_hub_protocol::notice::is_notice_id(&self.notice)
            && self
                .key
                .as_deref()
                .is_none_or(dure_hub_protocol::notice::is_notice_id)
            && !self.text.is_empty()
            && self.text.len() <= MAX_NOTICE_TEXT_BYTES;
        valid.then(|| {
            let mut origin = serde_json::json!({ "server": server, "notice": self.notice });
            if let Some(key) = &self.key {
                origin["key"] = serde_json::json!(key);
            }
            // An older backend refuses the field, and none lists held Hosts.
            if !told_by_host.is_empty() {
                origin["toldByHost"] = serde_json::json!(told_by_host);
            }
            serde_json::json!({ "schemaVersion": 1, "text": self.text, "origin": origin })
        })
    }
}

/// How long the backend asks a rate-limited notice to wait, in milliseconds;
/// None for any other answer.
fn retry_after_ms(answer: &serde_json::Value) -> Option<u64> {
    (answer["status"] == "rate_limited").then(|| answer["retryAfterMs"].as_u64().unwrap_or(1_000))
}

/// Hand a server's notice to this computer's backend, whose hub serves the
/// phones. Answers how long to wait before trying again when the backend
/// rate-limited it, else nothing: the desktop showed the notice already, and
/// the server's sender was answered by the window's receipt.
#[tauri::command]
pub async fn hub_relay_notice(
    app: tauri::AppHandle,
    notice: HubRelayedNotice,
) -> Result<Option<u64>, String> {
    let route = app.state::<HubState>().host.current().route;
    let told = phones::told_by_host(
        &phones::AppHubs(&app),
        route,
        notice.on_host.as_ref(),
        phones::AskedAlert {
            kind: dure_hub_protocol::push::PushKind::Message,
            event_id: &format!("notify:{}", notice.notice),
            key: notice.key.as_deref(),
        },
    )
    .await;
    let Some(body) = notice.body(&told) else {
        return Err("The relayed notice is invalid".into());
    };
    app.state::<crate::dure_backend_transport::DureBackendTransportState>()
        .request_result(
            dure_phone_hub::host::LOCAL_PROFILE,
            "phone_hub.notify",
            body,
            None,
        )
        .await
        .map(|answer| retry_after_ms(&answer))
        .map_err(|error| error.code().to_owned())
}

/// Send one agent's alert to the paired phones (`push.rs`), but those that
/// have it from the Host the agent runs on already (`on_host`, #2247).
#[tauri::command]
pub async fn hub_push_agent_notification(
    app: tauri::AppHandle,
    event: dure_phone_hub::push::PushEvent,
    provider: Option<String>,
    on_host: Option<super::host_hub::OnHost>,
) {
    // Sent outside the host task, so it reads the route itself.
    let route = app.state::<HubState>().host.current().route;
    phones::alert(
        &phones::AppHubs(&app),
        route,
        event,
        provider.as_deref(),
        on_host.as_ref(),
    )
    .await;
}

#[tauri::command]
pub fn hub_git_status_result(
    state: tauri::State<'_, HubState>,
    request_id: String,
    reply: HubGitStatusReply,
) -> bool {
    state
        .pending_status
        .settle(&request_id, reply.into_result())
}

/// 화면이 읽어 낸 패치 하나.
///
/// [`HubGitStatusReply`] 와 같은 이유로 약속 타입을 그대로 받지 않는다 — 화면과
/// 약속은 따로 움직이고, 한쪽 필드 이름을 바꾸는 것이 다른 쪽 파싱을 조용히
/// 깨뜨려서는 안 된다.
///
/// `binary` 와 `truncated` 는 `false` 가 기본이다. 둘 다 **주장**이라, 화면이
/// 말하지 않았으면 하지 않은 것이다.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubFileDiffReply {
    /// 물어본 경로 그대로. 폰이 답과 줄을 맞춘다.
    path: String,
    /// 통합 diff 본문. 이진 파일이면 없다 — 빈 문자열이 아니다.
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    binary: bool,
    /// 답한 쪽이 이미 잘랐나.
    ///
    /// [`HubFileDiffResult::read`] 도 자기 상한에서 자르지만, 상자는 더 작은
    /// 상한(256 KiB)에서 자른다. 그 사실을 여기서 안 실으면 이 노트북의 상한
    /// 아래인 본문은 `truncated: false` 로 다시 태어나고, 폰은 잘린 파일을
    /// 끝까지 본 것으로 그린다.
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    added: Option<u32>,
    #[serde(default)]
    deleted: Option<u32>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

impl HubFileDiffReply {
    fn into_result(self) -> HubFileDiffResult {
        // 이유가 붙어 오면 못 읽은 것이다. 본문이 비어 있는 것과 갈라 둔다 —
        // 빈 본문은 "이 파일에서 바뀐 게 없다" 라는 답이다.
        if let Some(reason) = self.detail {
            return match self.code {
                Some(code) => HubFileDiffResult::refused_with_code(self.path, reason, code),
                None => HubFileDiffResult::refused(self.path, reason),
            };
        }
        if self.binary {
            return HubFileDiffResult::binary(self.path);
        }
        // 본문도 이유도 없다. 화면이 답을 만들지 못했다는 뜻이고, 조용한 빈
        // 화면보다 그 사실을 말하는 편이 낫다.
        let Some(patch) = self.patch else {
            return HubFileDiffResult::refused(
                self.path,
                "The desktop could not generate the patch",
            );
        };
        let mut result =
            HubFileDiffResult::read(self.path, patch).with_counts(self.added, self.deleted);
        // 둘 중 하나라도 잘랐으면 잘린 것이다. 덮어쓰면 상자가 자른 사실을
        // 이 노트북의 상한이 지운다.
        result.truncated = result.truncated || self.truncated;
        result
    }
}

#[tauri::command]
pub fn hub_file_diff_result(
    state: tauri::State<'_, HubState>,
    request_id: String,
    reply: HubFileDiffReply,
) -> bool {
    state.pending_diff.settle(&request_id, reply.into_result())
}

/// 화면이 원격 상자에 파일 하나의 패치를 물을 때 쓴다.
///
/// 왜 화면이 직접 SSH 를 열지 않는지는 [`hub_remote_git_status`] 와 같다.
/// 다른 것은 이 요청이 **폰이 고른 경로**를 싣는다는 점 하나이고, 그것을 거르는
/// 자리는 여기가 아니라 상자다: 게이트웨이가 자기 목록을 먼저 읽고, 그 목록에
/// 없는 경로는 거절한다. 여기서 한 벌 더 거르면 두 규칙이 갈리는 날 상자가
/// 허용한 것을 노트북이 막거나 그 반대가 된다.
#[tauri::command]
pub async fn hub_remote_file_diff(
    state: tauri::State<'_, HubState>,
    box_id: String,
    session_id: String,
    workspace_id: String,
    path: String,
    commit: Option<String>,
) -> Result<RemoteFileDiff, String> {
    let host = state
        .layout
        .remote_host(&box_id)
        .ok_or_else(|| format!("no_remote_host:{box_id}"))?;
    let request_id = format!("hub-diff-{box_id}");
    let document = tauri::async_runtime::spawn_blocking(move || {
        crate::remote_hmux::hub_remote_file_diff(
            &host,
            request_id,
            session_id,
            workspace_id,
            path,
            commit,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(RemoteFileDiff::from(document))
}

/// 원격 상자의 패치를, 화면이 쓰는 모양으로.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileDiff {
    /// `read` | `binary` | `unavailable`.
    pub kind: String,
    /// `unavailable` 일 때만. 상자가 민 닫힌 낱말이다.
    pub reason: Option<String>,
    pub path: String,
    pub patch: Option<String>,
    pub truncated: bool,
    pub added: Option<u32>,
    pub deleted: Option<u32>,
}

impl From<hmux_ssh_transport::FileDiffDocument> for RemoteFileDiff {
    fn from(document: hmux_ssh_transport::FileDiffDocument) -> Self {
        let path = document.path;
        match document.body {
            hmux_ssh_transport::FileDiffBody::Read { patch, truncated } => Self {
                kind: "read".to_string(),
                reason: None,
                path,
                patch: Some(patch),
                truncated,
                added: document.added,
                deleted: document.deleted,
            },
            hmux_ssh_transport::FileDiffBody::Binary => Self {
                kind: "binary".to_string(),
                reason: None,
                path,
                patch: None,
                truncated: false,
                added: None,
                deleted: None,
            },
            hmux_ssh_transport::FileDiffBody::Unavailable { reason } => Self {
                kind: "unavailable".to_string(),
                reason: Some(reason),
                path,
                patch: None,
                truncated: false,
                added: None,
                deleted: None,
            },
        }
    }
}

#[tauri::command]
pub fn hub_terminal_widths(app: tauri::AppHandle) -> dure_phone_hub::terminal_width::Snapshot {
    let state = app.state::<HubState>();
    state
        .screen
        .widths()
        .unwrap_or_else(|| state.terminal_widths(&app).snapshot())
}
