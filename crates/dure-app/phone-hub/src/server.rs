//! 리스너의 수명. 켜고, 끄고, 지금 상태를 말한다.
//!
//! # 왜 스레드마다 한 연결인가, 그리고 왜 개수를 묶나
//!
//! 이 리스너는 네트워크에 열려 있다. 연결마다 스레드를 무한히 띄우면 아직
//! 아무것도 증명하지 않은 쪽이 이 프로세스의 스레드를 원하는 만큼 쓰게 만들 수
//! 있다 — `hmux-runtime` 의 accept 루프가 같은 모양이지만, 그것은 도달 가능성이
//! 곧 같은 사용자를 뜻하는 유닉스 소켓이라는 단서가 붙어 있다. 여기에는 그
//! 단서가 없다.
//!
//! 그래서 동시 연결 수를 묶고, 넘으면 **받자마자 닫는다**. 대기열에 쌓지 않는
//! 이유: 쌓아 두면 메모리로 같은 문제가 되고, 폰은 다시 붙으면 그만이다.
//!
//! # 왜 `accept` 를 논블로킹으로 도나
//!
//! 끄려면 `accept` 를 깨워야 한다. 자기 자신에게 붙어 깨우는 방법도 있지만,
//! 그러면 인증 없는 연결이 하나 생기고 "그 연결은 예외" 라는 것을 아는 코드가 두
//! 곳에 필요해진다. 논블로킹 + 짧은 잠은 끄기 지연이 조금 늘 뿐이고, 그 지연은
//! 사람이 스위치를 누르는 시간에 묻힌다.

use super::agent_setting;
use super::catalog::{
    self, HUB_CATALOG_VERSION, HubBox, HubCatalog, HubCatalogEntry, UnreachableBox,
};
use super::conversation;
use super::devices::DeviceRegistry;
use super::file_diff;
use super::git_status;
use super::host::{ChatAgents, ListedBox, LocalBox, RemoteBoxes, RemoteGateway, UnplacedAgents};
use super::identity::{self, DeviceToken, HubCertificate};
use super::layout::{ChatAgent, SidebarLayout};
use super::listener;
use super::pairing_codes::{self, PairingCodes};
use super::permission::PhonePermission;
use super::places::{self, Budget, Holder};
use super::seats::{self, SessionKey};
use super::session_account;
use super::start_agent;
use super::terminal_width::TerminalWidths;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::PersonalFailure;
use dure_hub_protocol::watch::{self, Changes, Ender, WatchPace, WatchSignal};
use hmux_client::{SessionDescriptor, SessionLifecycle};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// 논블로킹 `accept` 사이의 잠. 끄기 지연의 상한이기도 하다.
const ACCEPT_IDLE: std::time::Duration = std::time::Duration::from_millis(50);

/// 방금 이 허브가 놓은 포트를 OS 가 완전히 반환할 때까지 기다리는 상한.
///
/// 아무 포트나 재시도하면 실제 충돌을 숨긴다. 아래 재시도는 `HubServer` 가 직전에
/// 소유했던 정확한 endpoint 에만 적용되고, 그 밖의 `AddrInUse` 는 첫 bind 에서
/// 그대로 실패한다.
const OWNED_RESTART_BIND_BUDGET: std::time::Duration = std::time::Duration::from_millis(250);
const OWNED_RESTART_BIND_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

/// TLS 핸드셰이크와 인증을 마치기까지 주는 전체 시간.
///
/// `CONNECTION_TIMEOUT` 과 다른 것을 재는 값이다. 그쪽은 read 하나가 기다리는
/// 시간이고 이쪽은 연결이 인증 없이 살아 있을 수 있는 총 시간이다. 앞의 것만
/// 있으면 read 마다 예산이 새로 나와서 천천히 흘려보내는 상대를 막지 못한다.
pub(super) const PRE_AUTH_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// 붙어 놓고 아무것도 보내지 않는 상대가 슬롯을 잡아 두지 못하게 하는 시간.
pub(super) const CONNECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether the listener runs, and where.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HubStatus {
    pub running: bool,
    /// 실제로 바인딩된 주소. 요청한 포트가 0 이면 OS 가 고른 값이 여기 들어온다.
    pub address: Option<String>,
    pub port: Option<u16>,
    /// 폰이 고정할 인증서 지문.
    pub fingerprint: Option<String>,
}

/// How this box's own `hmux mobile-gateway` runs for an `Attach`: the box it
/// serves, the hmux binary and the discovery root the host chose.
#[derive(Clone)]
pub struct GatewayProcess {
    pub(crate) box_id: String,
    pub(crate) binary: PathBuf,
    pub(crate) discovery_root: PathBuf,
    /// Run before each spawn, when the host validated the binary: an `Err`
    /// says it is no longer the binary the host checked, and nothing runs.
    pub(crate) verify: Option<GatewayCheck>,
}

/// A host's check of its hmux binary before the gateway is spawned.
pub type GatewayCheck = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

impl GatewayProcess {
    #[must_use]
    pub fn new(box_id: String, binary: PathBuf, discovery_root: PathBuf) -> Self {
        Self {
            box_id,
            binary,
            discovery_root,
            verify: None,
        }
    }

    /// Check the binary with `check` before each spawn.
    #[must_use]
    pub fn verified_by(mut self, check: GatewayCheck) -> Self {
        self.verify = Some(check);
        self
    }
}

/// 이 연결이 닿을 수 있는 것들.
///
/// 셋을 따로 나르면 함수마다 인자가 늘고, 어느 조합이 유효한지를 각 자리에서
/// 다시 읽어야 한다 — 게이트웨이는 없을 수 있고 답 받을 곳도 없을 수 있는데,
/// 그 둘은 서로 무관하다. 한 묶음으로 두면 그 사실이 타입에 적힌다.
pub(super) struct ServedHub<'a> {
    pub agent_spawn: Option<&'a dyn super::agent_spawn::AgentSpawnBackend>,
    /// The connection it is served over. None in tests without one.
    pub connection: Option<&'a ConnectionRegistration>,
    /// What anything needs to write for the phone on it.
    pub permission: PhonePermission,
    pub source: &'a dyn CatalogSource,
    pub gateway: Option<&'a GatewayProcess>,
    /// 세션의 변경 목록을 읽어 줄 수 있는 쪽. 답과 무관하게 없을 수 있다.
    pub statuses: Option<&'a git_status::GitStatusSink>,
    /// 에이전트를 띄워 줄 수 있는 쪽.
    pub launches: Option<&'a start_agent::StartAgentSink>,
    /// 화면이 내려보낸 자리 목록. 화면이 없는 빌드에서는 "아직 안 보냄" 이다.
    pub launch: Option<&'a start_agent::LaunchOfferState>,
    /// 파일 하나의 패치를 읽어 줄 수 있는 쪽. 목록과 같은 화면이지만 다른
    /// 왕복이라 따로 붙는다 — 목록만 아는 빌드가 패치를 아는 척하면 안 된다.
    pub diffs: Option<&'a file_diff::FileDiffSink>,
    /// The side that saves a picture pasted for one of this box's sessions
    /// itself (`StageSessionFileV2`, and an older phone's
    /// `StageSessionFileV1`), and each phone's budget for it. None: such a
    /// paste is refused.
    pub pastes: Option<&'a super::session_file::Pasting>,
    /// The side that reads and switches a session's provider account.
    pub accounts: Option<&'a session_account::SessionAccountSink>,
    /// The side that changes a setting of the desktop's Agent.
    pub agent_settings: Option<&'a agent_setting::AgentSettingSink>,
    /// The side that keeps this box's agents' read marks: its backend. None:
    /// the hub offers no row a mark.
    pub agent_reads: Option<&'a dyn super::agent_read::AgentReads>,
    /// The side that holds this box's agents' mutes. Without it only the
    /// screen changes one.
    pub agent_mutes: Option<&'a dyn super::agent_mute::AgentMutes>,
    /// The side that reads an agent's conversation and types a prompt into it.
    pub conversations: Option<&'a dyn conversation::ConversationSink>,
    /// The side that reads and drives a chat-owned agent's conversation.
    pub agent_chats: Option<&'a dyn super::agent_chat::AgentChatSink>,
    /// The side that keeps what this box's agents say to the person: its
    /// backend. None: it keeps nothing, and a phone's question reads as
    /// unknown.
    pub personal: Option<&'a Arc<dyn super::personal::PersonalBackend>>,
    /// The way to the messages servers keep: the open app. None: no server's
    /// are served.
    pub server_messages: Option<&'a Arc<super::screen_link::server_messages::ServerLink>>,
    pub terminal_widths: Option<&'a Arc<TerminalWidths>>,
    /// The home a phone browses and launches agents in. None opens no folder.
    pub home: Option<&'a std::path::Path>,
    /// Where the pictures a phone attaches to a prompt are saved: the app's
    /// chat attachments. None saves none, and such a prompt is refused.
    pub attachments: Option<&'a std::path::Path>,
    /// Where a phone's push subscription is registered. None: this computer
    /// has no push service.
    pub push: Option<&'a super::push::PushService>,
    /// The one-time codes this hub drew. None: it draws none.
    pub codes: Option<&'a PairingCodes>,
    /// The removed phones that have not heard so.
    pub untold: Option<&'a super::untold::Untold>,
    /// The notices its phones may read. None: it keeps none, and a phone's
    /// question reads as unknown.
    pub notices: Option<&'a super::notice::NoticeStore>,
    /// The server keys that wait on the person, and who answers them. None:
    /// no desktop app publishes any here.
    pub key_asks: Option<&'a super::ssh_key_asks::KeyAsks>,
}

impl ServedHub<'_> {
    /// Whether a request's box is this desktop's own, a remote host it
    /// reaches, or neither — the same distinction `Attach` makes.
    pub(super) fn box_route(&self, box_id: &str) -> conversation::BoxRoute {
        if self.gateway.is_some_and(|gateway| gateway.box_id == box_id) {
            conversation::BoxRoute::Local
        } else if self.source.remote_host(box_id).is_some() {
            conversation::BoxRoute::Remote
        } else {
            conversation::BoxRoute::Unknown
        }
    }

    /// Who keeps what the agents of `box_id` say to the person (#2824): this
    /// box's own backend, given as `own`, or a server's. One of its own that
    /// keeps nothing yet is not asked, since a question would make it a place to
    /// keep it in. Any other box goes to the app, which alone knows which
    /// servers have a backend: the layout names some only by their sessions.
    pub(super) fn messages_of(
        &self,
        own: &Arc<dyn super::personal::PersonalBackend>,
        box_id: &str,
    ) -> Result<Arc<dyn super::personal::PersonalBackend>, PersonalFailure> {
        match self.box_route(box_id) {
            conversation::BoxRoute::Local if own.has_any() => Ok(Arc::clone(own)),
            conversation::BoxRoute::Local => Err(PersonalFailure::RemoteUnsupported),
            conversation::BoxRoute::Remote | conversation::BoxRoute::Unknown => {
                let servers = self
                    .server_messages
                    .ok_or(PersonalFailure::RemoteUnsupported)?;
                Ok(Arc::new(
                    super::screen_link::server_messages::ScreenMessages::new(
                        Arc::clone(servers),
                        box_id,
                    ),
                ))
            }
        }
    }

    /// Whether a phone may ask for messages here: this box's own, or those of
    /// servers, which the open app asks. Said also while the app is closed, so
    /// a phone keeps what it read of a server and says it can't be reached.
    pub(super) fn has_messages(&self) -> bool {
        self.personal
            .is_some_and(|own| own.has_any() || self.server_messages.is_some())
    }
}

#[derive(Clone)]
pub struct HubServices {
    pub(crate) agent_spawn: Option<Arc<dyn super::agent_spawn::AgentSpawnBackend>>,
    pub(crate) source: Arc<dyn CatalogSource>,
    pub(crate) gateway: Option<GatewayProcess>,
    /// 세션의 변경 목록을 읽어 줄 수 있는 쪽.
    pub(crate) statuses: Option<Arc<git_status::GitStatusSink>>,
    /// 에이전트를 띄워 줄 수 있는 쪽.
    pub(crate) launches: Option<Arc<start_agent::StartAgentSink>>,
    /// 화면이 내려보낸 자리 목록.
    pub(crate) launch: Option<Arc<start_agent::LaunchOfferState>>,
    /// 파일 하나의 패치를 읽어 줄 수 있는 쪽.
    pub(crate) diffs: Option<Arc<file_diff::FileDiffSink>>,
    /// The side that saves a picture pasted for one of this box's sessions,
    /// and each phone's budget for it.
    pub(crate) pastes: Option<super::session_file::Pasting>,
    /// The side that reads and switches a session's provider account.
    pub(crate) accounts: Option<Arc<session_account::SessionAccountSink>>,
    /// The side that changes a setting of the desktop's Agent.
    pub(crate) agent_settings: Option<Arc<agent_setting::AgentSettingSink>>,
    /// The side that keeps this box's agents' read marks.
    pub(crate) agent_reads: Option<Arc<dyn super::agent_read::AgentReads>>,
    pub(crate) agent_mutes: Option<Arc<dyn super::agent_mute::AgentMutes>>,
    /// The side that reads an agent's conversation and types a prompt into it.
    pub(crate) conversations: Option<Arc<dyn conversation::ConversationSink>>,
    /// The side that reads and drives a chat-owned agent's conversation.
    pub(crate) agent_chats: Option<Arc<dyn super::agent_chat::AgentChatSink>>,
    /// The side that keeps what this box's agents say to the person.
    pub(crate) personal: Option<Arc<dyn super::personal::PersonalBackend>>,
    pub(crate) server_messages: Option<Arc<super::screen_link::server_messages::ServerLink>>,
    pub(crate) terminal_widths: Option<Arc<TerminalWidths>>,
    /// The home a phone browses and launches agents in.
    pub(crate) home: Option<PathBuf>,
    /// Where the pictures a phone attaches to a prompt are saved.
    pub(crate) attachments: Option<PathBuf>,
    /// Where a phone's push subscription is registered.
    pub(crate) push: Option<Arc<super::push::PushService>>,
    /// The one-time codes this hub drew.
    pub(crate) codes: Option<Arc<PairingCodes>>,
    /// The removed phones that have not heard so.
    pub(crate) untold: Option<Arc<super::untold::Untold>>,
    /// The notices its phones may read.
    pub(crate) notices: Option<Arc<super::notice::NoticeStore>>,
    /// The server keys that wait on the person, and who answers them.
    pub(crate) key_asks: Option<super::ssh_key_asks::KeyAsks>,
}

impl HubServices {
    pub fn observing_terminal_widths(mut self, widths: Arc<TerminalWidths>) -> Self {
        self.terminal_widths = Some(widths);
        self
    }

    /// Save the pictures pasted into this box's sessions' terminals with
    /// `pastes` (`session_file::LocalPastes`), with no screen, each phone
    /// within its budget in `budget`. The host keeps one budget for the hub,
    /// so every link it serves shares it, as they share its devices.
    #[must_use]
    pub fn saving_pastes_with(
        mut self,
        pastes: Arc<dyn super::session_file::SessionPastes>,
        budget: Arc<super::session_file::PasteBudget>,
    ) -> Self {
        self.pastes = Some(super::session_file::Pasting { pastes, budget });
        self
    }

    pub fn catalog_only(source: Arc<dyn CatalogSource>) -> Self {
        Self {
            source,
            gateway: None,
            statuses: None,
            launches: None,
            launch: None,
            diffs: None,
            pastes: None,
            accounts: None,
            agent_settings: None,
            agent_reads: None,
            agent_mutes: None,
            conversations: None,
            agent_chats: None,
            personal: None,
            server_messages: None,
            agent_spawn: None,
            terminal_widths: None,
            home: None,
            attachments: None,
            push: None,
            codes: None,
            untold: None,
            notices: None,
            key_asks: None,
        }
    }

    pub fn with_gateway(source: Arc<dyn CatalogSource>, gateway: GatewayProcess) -> Self {
        Self {
            gateway: Some(gateway),
            ..Self::catalog_only(source)
        }
    }

    /// What one connection reaches, borrowed for as long as it is served.
    pub(super) fn served<'a>(&'a self, connection: &'a ConnectionRegistration) -> ServedHub<'a> {
        ServedHub {
            connection: Some(connection),
            ..self.reaching(connection.permission())
        }
    }

    /// What a request reaches that may write as `permission` says.
    pub(super) fn reaching(&self, permission: PhonePermission) -> ServedHub<'_> {
        ServedHub {
            connection: None,
            permission,
            source: self.source.as_ref(),
            gateway: self.gateway.as_ref(),
            statuses: self.statuses.as_deref(),
            launches: self.launches.as_deref(),
            launch: self.launch.as_deref(),
            diffs: self.diffs.as_deref(),
            pastes: self.pastes.as_ref(),
            accounts: self.accounts.as_deref(),
            agent_settings: self.agent_settings.as_deref(),
            agent_reads: self.agent_reads.as_deref(),
            agent_mutes: self.agent_mutes.as_deref(),
            conversations: self.conversations.as_deref(),
            agent_chats: self.agent_chats.as_deref(),
            personal: self.personal.as_ref(),
            server_messages: self.server_messages.as_ref(),
            agent_spawn: self.agent_spawn.as_deref(),
            terminal_widths: self.terminal_widths.as_ref(),
            home: self.home.as_deref(),
            attachments: self.attachments.as_deref(),
            push: self.push.as_deref(),
            codes: self.codes.as_deref(),
            untold: self.untold.as_deref(),
            notices: self.notices.as_deref(),
            key_asks: self.key_asks.as_ref(),
        }
    }

    /// Let phones read the notices the host keeps in `notices`.
    #[must_use]
    pub fn keeping_notices(mut self, notices: Arc<super::notice::NoticeStore>) -> Self {
        self.notices = Some(notices);
        self
    }

    /// Show this hub's own paired phones the server keys that wait on the
    /// person, and take their answers to `key_asks`.
    #[must_use]
    pub fn asking_keys(mut self, key_asks: super::ssh_key_asks::KeyAsks) -> Self {
        self.key_asks = Some(key_asks);
        self
    }

    /// Let phones redeem the one-time codes the host draws in `codes`.
    #[must_use]
    pub fn redeeming(mut self, codes: Arc<PairingCodes>) -> Self {
        self.codes = Some(codes);
        self
    }

    /// Strike a removed phone off `untold` once it heard that it was removed.
    #[must_use]
    pub fn telling_removed(mut self, untold: Arc<super::untold::Untold>) -> Self {
        self.untold = Some(untold);
        self
    }

    /// Register phones' push subscriptions with `push`.
    #[must_use]
    pub fn registering_push_with(mut self, push: Arc<super::push::PushService>) -> Self {
        self.push = Some(push);
        self
    }

    /// Let phones browse, create and launch agents in folders inside `home`.
    #[must_use]
    pub fn browsing_folders_in(mut self, home: PathBuf) -> Self {
        self.home = Some(home);
        self
    }

    /// Save the pictures a phone attaches to a prompt in `root`, the app's
    /// chat attachments (`prompt_images`).
    #[must_use]
    pub fn saving_attachments_in(mut self, root: PathBuf) -> Self {
        self.attachments = Some(root);
        self
    }

    /// 에이전트를 띄워 줄 쪽과, 화면이 내려보낸 자리 목록을 붙인다.
    ///
    /// 둘을 한 번에 받는 이유: 하나만 있으면 폰이 고를 수는 있는데 누를 수 없거나,
    /// 누를 수는 있는데 무엇을 고를지 모르는 화면이 된다. 둘 다 없는 것은 정상이고
    /// (시험용 리스너), 하나만 있는 것은 배선 실수다.
    #[must_use]
    pub fn launching(
        mut self,
        launches: Arc<start_agent::StartAgentSink>,
        launch: Arc<start_agent::LaunchOfferState>,
    ) -> Self {
        self.launches = Some(launches);
        self.launch = Some(launch);
        self
    }

    /// 변경 목록을 읽어 줄 쪽을 붙인다. 없으면 조회는 이유와 함께 거절된다.
    #[must_use]
    pub fn reporting_status(mut self, statuses: Arc<git_status::GitStatusSink>) -> Self {
        self.statuses = Some(statuses);
        self
    }

    /// 패치를 읽어 줄 쪽을 붙인다. 없으면 패치 요청은 이유와 함께 거절된다.
    #[must_use]
    pub fn reporting_diffs(mut self, diffs: Arc<file_diff::FileDiffSink>) -> Self {
        self.diffs = Some(diffs);
        self
    }

    /// Attach the side that reads and switches session accounts. Without it,
    /// account requests are refused with a reason.
    #[must_use]
    pub fn switching_accounts(
        mut self,
        accounts: Arc<session_account::SessionAccountSink>,
    ) -> Self {
        self.accounts = Some(accounts);
        self
    }

    /// Raise this box's agents' read marks with `reads`, its backend, and
    /// offer it on their rows (`mark_read`, #2056).
    #[must_use]
    pub fn marking_reads(mut self, reads: Arc<dyn super::agent_read::AgentReads>) -> Self {
        self.agent_reads = Some(reads);
        self
    }

    /// Hold this box's agents' mutes with `mutes`, its backend, and say them
    /// on their rows (#2247).
    #[must_use]
    pub fn holding_mutes(mut self, mutes: Arc<dyn super::agent_mute::AgentMutes>) -> Self {
        self.agent_mutes = Some(mutes);
        self
    }

    /// Attach the side that changes a setting of the desktop's Agent.
    /// Without it, setting requests are refused `screen_unreachable`.
    #[must_use]
    pub fn changing_agent_settings(
        mut self,
        agent_settings: Arc<agent_setting::AgentSettingSink>,
    ) -> Self {
        self.agent_settings = Some(agent_settings);
        self
    }

    /// Ask the screen behind `link` every kind only it answers (#1246):
    /// source control, patches, launches, accounts and settings. `offer` is
    /// the launch offer that screen published. A kind no
    /// screen answers is answered by the hub itself, at once
    /// (`screen_link::hub::ScreenSink`).
    #[must_use]
    pub fn asking_screen(
        self,
        link: &Arc<super::screen_link::hub::HubLink>,
        offer: Arc<start_agent::LaunchOfferState>,
        key_asks: Arc<super::ssh_key_asks::KeyAskState>,
    ) -> Self {
        use super::screen_link::hub::ScreenSink;
        let link = || Arc::clone(link);
        self.asking_keys(super::ssh_key_asks::KeyAsks::new(
            key_asks,
            Arc::new(super::screen_link::key_asks::ScreenKeyAnswers::new(link())),
        ))
        .reporting_status(Arc::new(
            ScreenSink::<dure_hub_protocol::HubGitStatusResult>::new(link()),
        ))
        .launching(
            Arc::new(ScreenSink::<
                dure_hub_protocol::start_agent::HubStartAgentResult,
            >::new(link())),
            offer,
        )
        .reporting_diffs(Arc::new(
            ScreenSink::<dure_hub_protocol::HubFileDiffResult>::new(link()),
        ))
        .switching_accounts(Arc::new(ScreenSink::<
            dure_hub_protocol::session_account::HubSessionAccountResult,
        >::new(link())))
        .changing_agent_settings(Arc::new(ScreenSink::<
            dure_hub_protocol::agent_setting::HubAgentSettingResult,
        >::new(link())))
    }

    /// Attach the side that serves chat-owned agents. Without it, their
    /// requests are refused `unavailable`.
    #[must_use]
    pub fn serving_agent_chats(
        mut self,
        agent_chats: Arc<dyn super::agent_chat::AgentChatSink>,
    ) -> Self {
        self.agent_chats = Some(agent_chats);
        self
    }

    /// Let phones read and answer what this box's agents say to the person,
    /// which `personal` keeps, and say so in the catalog (#2824).
    #[must_use]
    pub fn serving_personal(mut self, personal: Arc<dyn super::personal::PersonalBackend>) -> Self {
        self.personal = Some(personal);
        self
    }

    /// Let them also read and answer what agents on servers say, which the app
    /// attached to `link` reaches.
    #[must_use]
    pub fn serving_server_messages(mut self, link: &Arc<super::screen_link::hub::HubLink>) -> Self {
        self.server_messages = Some(Arc::new(
            super::screen_link::server_messages::ServerLink::new(Arc::clone(link)),
        ));
        self
    }

    /// Offer New only while the backend itself advertises its contract.
    #[must_use]
    pub fn serving_agent_spawn(
        mut self,
        backend: Arc<dyn super::agent_spawn::AgentSpawnBackend>,
    ) -> Self {
        self.agent_spawn = Some(backend);
        self
    }

    /// Attach the side that serves agent conversations. Without it,
    /// conversation requests are refused `unavailable`.
    #[must_use]
    pub fn serving_conversations(
        mut self,
        conversations: Arc<dyn conversation::ConversationSink>,
    ) -> Self {
        self.conversations = Some(conversations);
        self
    }
}

/// 돌고 있는 허브 하나. Tauri 상태로 관리된다.
#[derive(Default)]
pub struct HubServer {
    state: Mutex<HubServerState>,
}

#[derive(Default)]
struct HubServerState {
    running: Option<Running>,
    /// 명시적인 `stop` 뒤의 `start` 도 같은 소유권 근거를 쓸 수 있어야 한다.
    /// 다음 start 한 번이 가져가므로 오래된 포트에 재시도를 계속 허용하지 않는다.
    last_stopped: Option<StoppedEndpoint>,
}

struct Running {
    requested_address: String,
    requested_port: u16,
    address: String,
    port: u16,
    fingerprint: String,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    connections: Arc<LiveConnections>,
}

struct StoppedEndpoint {
    requested_address: String,
    requested_port: u16,
    bound_address: String,
    bound_port: u16,
}

impl StoppedEndpoint {
    fn from_running(running: &Running) -> Self {
        Self {
            requested_address: running.requested_address.clone(),
            requested_port: running.requested_port,
            bound_address: running.address.clone(),
            bound_port: running.port,
        }
    }

    fn matches(&self, address: &str, port: u16) -> bool {
        port != 0
            && ((self.requested_address == address && self.requested_port == port)
                || (self.bound_address == address && self.bound_port == port))
    }
}

/// 지금 붙어 있는 연결들. 끄기와 인증 마감이 둘 다 이것을 통해 손을 뻗는다.
///
/// # 왜 필요한가
///
/// 연결마다 띄운 스레드는 detached 다. 그 스레드는 `read` 안에 들어가 있고,
/// 밖에서 그것을 깨우는 유일한 방법은 소켓을 닫는 것이다. 이 등록부가 없으면
/// 두 가지가 불가능하다:
///
/// 1. **끄기가 이미 붙은 폰을 끊는 것.** `stop` 은 accept 루프만 세우므로,
///    등록부 없이는 앱을 종료해야 연결이 끊긴다 — 기기 접근을 취소한 사용자가
///    "취소했는데 왜 아직 붙어 있나" 를 겪는다.
/// 2. **인증 전 총 시간을 묶는 것.** `set_read_timeout` 은 `SO_RCVTIMEO` 라 read
///    하나마다 걸린다. 19 초마다 1 바이트씩 흘려보내는 상대는 매번 새 예산을
///    받아 슬롯을 무한히 잡는다.
/// 3. **Who has a place.** It knows whose each connection is, so it decides who
///    gets one (`places`), and lets the oldest stranger go for a new one.
pub(super) struct LiveConnections {
    /// The oldest first.
    entries: Mutex<Vec<LiveConnection>>,
    /// Members' devices that were removed a moment ago. Locked only while `entries` is:
    /// a connection of such a device is either there to be ended, or finds it here.
    removed: Mutex<Vec<RemovedDevice>>,
    budget: Budget,
    /// Wakes the deadline sweeper ([`Self::enforce_deadlines`]) when a
    /// connection arrives or the registry closes.
    changed: std::sync::Condvar,
    next_id: AtomicUsize,
    /// `close_all` 이 한 번이라도 돌았다. 그 뒤로는 아무것도 등록하지 않는다.
    ///
    /// 없으면 좁은 경합이 하나 남는다: accept 루프가 `stop` 을 확인한 뒤부터
    /// `register` 까지 사이에 `close_all` 이 지나가면, 그 연결은 이미 훑고 간
    /// 벡터에 뒤늦게 들어간다. 루프는 곧 `stop` 을 보고 끝나고 `Running` 이
    /// 버려지므로 이 등록부에 손을 뻗을 길이 사라진다 — 다음 `start` 는 새
    /// 등록부를 만든다. 그러면 그 연결은 앱을 종료해야 끊긴다.
    closed: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    permits_nothing: AtomicBool,
}

struct RemovedDevice {
    organization: String,
    device: String,
    /// When whatever it has open is cut.
    by: std::time::Instant,
    /// Whatever was without a place at the removal and has none by then was cut.
    until: std::time::Instant,
}

struct LiveConnection {
    id: usize,
    /// `shutdown` 만 부르는 복제본. 읽고 쓰는 것은 연결 스레드가 가진 쪽이다.
    handle: std::net::TcpStream,
    /// 이 시각을 넘기면 닫는다. 붙은 폰에게는 없다 — 붙은 뒤에는 조용한 것이
    /// 정상이고(터미널은 사용자가 타이핑할 때만 말한다), 그때부터 시간으로
    /// 끊으면 보고만 있는 폰이 끊긴다.
    deadline: Option<std::time::Instant>,
    /// Whose it is, once proved.
    holder: Option<Holder>,
    /// It made room for another one, or its device was removed, and it is ending.
    let_go: bool,
    /// It is a member's watch, which has no end of its own.
    watch: bool,
    /// Ends what it has open elsewhere, as a terminal on a server.
    end: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Ends what its watch waits on. A watch with nothing to tell sleeps for
    /// seconds and reads nothing meanwhile, so its socket doesn't wake it.
    wake: Option<Arc<Ender>>,
}

/// One connection in the registry, for as long as this is held.
///
/// The registry has a second handle to the socket, so the other side sees the
/// connection end only once it is forgotten. That happens when this is dropped,
/// also when whoever served the connection panicked.
pub(super) struct ConnectionRegistration {
    registry: Arc<LiveConnections>,
    id: usize,
}

impl Drop for ConnectionRegistration {
    fn drop(&mut self) {
        self.registry.forget(self.id);
    }
}

impl ConnectionRegistration {
    /// Give the connection `budget` from now in place of the deadline it had, unless
    /// it is ending.
    pub(super) fn allow(&self, budget: std::time::Duration) {
        self.registry.change(self.id, |entry| {
            if !entry.let_go {
                entry.deadline = Some(std::time::Instant::now() + budget);
            }
        });
    }

    /// Whether the hub is ending it: it made room, or its device was removed.
    pub(super) fn is_ending(&self) -> bool {
        self.registry.is_ending(self.id)
    }

    /// Whether whoever is on it still may have what it asked for: no longer once the
    /// hub ends the connection, or it has ended.
    pub(super) fn permission(&self) -> PhonePermission {
        let (registry, id) = (Arc::clone(&self.registry), self.id);
        PhonePermission::given_while(move || registry.serves(id))
    }

    /// `end` ends what the connection has open elsewhere, once the hub ends the
    /// connection: at once where it already does.
    pub(super) fn ends_with(&self, end: impl Fn() + Send + Sync + 'static) {
        let end: Arc<dyn Fn() + Send + Sync> = Arc::new(end);
        let ours = Arc::clone(&end);
        self.registry
            .change(self.id, move |entry| entry.end = Some(ours));
        if self.is_ending() {
            end();
        }
    }

    /// `wake` ends what the connection's watch waits on, once the hub ends the
    /// connection or closes all of them: at once where it already did.
    fn wakes_with(&self, wake: Ender) {
        let wake = Arc::new(wake);
        let ours = Arc::clone(&wake);
        self.registry
            .change(self.id, move |entry| entry.wake = Some(ours));
        if self.is_ending() || self.registry.closed.load(Ordering::Acquire) {
            wake();
        }
    }

    /// The caller proved to be a paired phone. Give it a place of the phones' for as
    /// long as it likes, or say that they have none left.
    pub(super) fn prove_phone(&self, device: &str) -> bool {
        self.registry
            .prove(self.id, Holder::phone(device), None, 0, false)
    }

    /// The caller proved to be `holder`, of one of `hosted` organizations. Give it a
    /// place of theirs for `budget` from now, or say that they have none left.
    pub(super) fn prove_team(
        &self,
        holder: Holder,
        hosted: usize,
        budget: std::time::Duration,
    ) -> bool {
        self.registry
            .prove(self.id, holder, Some(budget), hosted, false)
    }

    /// As [`Self::prove_team`], for a watch. A device has one of an organization:
    /// this one ends the older and has its place.
    pub(super) fn prove_watch(
        &self,
        holder: Holder,
        hosted: usize,
        budget: std::time::Duration,
    ) -> bool {
        self.registry
            .prove(self.id, holder, Some(budget), hosted, true)
    }
}

/// Serve a phone's watch until what it follows ends, a write finds the phone
/// gone, or the hub ends its `connection`: whoever stops the hub waits for the
/// thread that serves it.
pub(super) fn serve_watch(
    connection: Option<&ConnectionRegistration>,
    changes: &dyn Changes,
    pace: WatchPace,
    say: impl FnMut(WatchSignal) -> std::io::Result<()>,
) {
    if let Some(connection) = connection {
        connection.wakes_with(changes.ender());
    }
    watch::serve(changes, pace, say);
}

/// One of a fixed number of places, given back however the connection that took
/// it ends. One that a panic kept would be gone for good, and
/// `relay_dial::RelayLink::join` would wait for it.
pub(super) struct Place(Arc<AtomicUsize>);

impl Place {
    /// A place among `limit`, or `None` when all are taken.
    pub(super) fn take(taken: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        // One thread takes the places of a link, so this can't go past the limit.
        if taken.load(Ordering::Acquire) >= limit {
            return None;
        }
        taken.fetch_add(1, Ordering::AcqRel);
        Some(Self(Arc::clone(taken)))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Default for LiveConnections {
    fn default() -> Self {
        Self::new(places::PHONES)
    }
}

impl LiveConnections {
    pub(super) fn new(budget: Budget) -> Self {
        Self {
            entries: Mutex::default(),
            removed: Mutex::default(),
            budget,
            changed: std::sync::Condvar::new(),
            next_id: AtomicUsize::default(),
            closed: AtomicBool::default(),
            #[cfg(any(test, feature = "test-support"))]
            permits_nothing: AtomicBool::default(),
        }
    }

    /// 등록하고, 들고 있는 동안만 등록부에 남는 손잡이를 돌려준다. A full pool
    /// lets its oldest go.
    ///
    /// `try_clone` 이 실패하면 등록하지 않고 `None` 을 돌려준다. 그 연결은
    /// 끄기로도 마감으로도 닫히지 않으므로, 호출자는 서빙하지 않고 버려야 한다 —
    /// 닫을 수 없는 연결을 받아 두는 것은 상한만 먹고 아무도 못 끊는 슬롯을
    /// 만드는 일이다.
    pub(super) fn register(
        self: &Arc<Self>,
        stream: &std::net::TcpStream,
        budget: std::time::Duration,
    ) -> Option<ConnectionRegistration> {
        let handle = stream.try_clone().ok()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        // 잠금 *안에서* 본다. 밖에서 보면 `close_all` 이 그 사이에 지나갈 수 있고,
        // 그것이 막으려는 경합 그 자체다.
        let unproved = |entry: &&mut LiveConnection| entry.holder.is_none() && !entry.let_go;
        if entries.iter_mut().filter(unproved).count() >= self.budget.unproved
            && let Some(oldest) = entries.iter_mut().find(unproved)
        {
            oldest.let_go = true;
            let _ = oldest.handle.shutdown(std::net::Shutdown::Both);
        }
        entries.push(LiveConnection {
            id,
            handle,
            deadline: Some(std::time::Instant::now() + budget),
            holder: None,
            let_go: false,
            watch: false,
            end: None,
            wake: None,
        });
        self.changed.notify_all();
        Some(ConnectionRegistration {
            registry: Arc::clone(self),
            id,
        })
    }

    /// 지금 등록된 연결 수. 시험이 "받아졌다" 를 고정 시간 대신 이것으로 기다린다.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    fn change(&self, id: usize, change: impl FnOnce(&mut LiveConnection)) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) {
            change(entry);
        }
        // The sweeper may sleep until a later deadline than this one's.
        self.changed.notify_all();
    }

    fn prove(
        &self,
        id: usize,
        holder: Holder,
        budget: Option<std::time::Duration>,
        hosted: usize,
        watch: bool,
    ) -> bool {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let older = |entry: &LiveConnection| {
            watch && entry.watch && !entry.let_go && entry.holder.as_ref() == Some(&holder)
        };
        // One that was let go meanwhile has lost its socket. It takes no place, and no
        // watch from its device.
        if !entries.iter().any(|entry| entry.id == id && !entry.let_go) {
            return false;
        }
        let mut leaving = 0;
        let held: Vec<_> = entries
            .iter()
            .filter_map(|entry| Some((entry, entry.holder.as_ref()?)))
            .filter(|(entry, holder)| {
                let ends = (entry.let_go || older(entry)) && !holder.stands_aside();
                leaving += usize::from(ends);
                !ends || leaving > places::LEAVING
            })
            .map(|(_, holder)| holder)
            .collect();
        let has_room = self.budget.has_room(&holder, held.iter().copied(), hosted);
        // Also without room for the new one. A device watches again when it has lost
        // the older, and the place of that one is what it waits for.
        for entry in entries.iter_mut().filter(|entry| older(entry)) {
            entry.let_go = true;
            let _ = entry.handle.shutdown(std::net::Shutdown::Both);
        }
        if !has_room {
            return false;
        }
        let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        // Let in just before its device was removed. It is ending from the start.
        let now = std::time::Instant::now();
        let removed = self
            .removed
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .find(|it| it.until > now && holder.is_of(&it.organization, &it.device))
            .map(|it| it.by);
        entry.holder = Some(holder);
        entry.watch = watch;
        entry.let_go = removed.is_some();
        #[cfg(any(test, feature = "test-support"))]
        if self.permits_nothing.load(Ordering::Acquire) {
            entry.let_go = true;
        }
        entry.deadline = removed.or_else(|| budget.map(|budget| now + budget));
        self.changed.notify_all();
        true
    }

    fn forget(&self, id: usize) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let gone = entries.iter().position(|entry| entry.id == id);
        let gone = gone.map(|at| entries.remove(at));
        // Not under the lock: letting go of a terminal on a server waits for the
        // thread of its SSH connection, which may be asking [`Self::serves`].
        drop(entries);
        drop(gone);
    }

    /// 인증을 마치지 못한 채 마감을 넘긴 연결을 닫는다.
    ///
    /// 등록부에서 지우지는 않는다. 지우는 것은 연결 스레드의 몫이고, 그 스레드는
    /// 닫힌 소켓에서 곧 오류를 받아 빠져나온다 — 여기서 함께 지우면 같은 id 를
    /// 두 번 지우는 경합이 생긴다.
    #[cfg(test)]
    fn close_expired(&self) {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        close_expired_in(&entries, std::time::Instant::now());
    }

    /// Close each connection that has not authenticated by its deadline, from
    /// a thread of its own, until [`Self::close_all`]. The thread sleeps until
    /// the earliest deadline still pending, so the budget never depends on a
    /// loop waking for something else: the relay link's loop blocks on its
    /// control socket, and the listener's on `accept`.
    pub(super) fn enforce_deadlines(self: &Arc<Self>) -> std::io::Result<()> {
        let registry = Arc::clone(self);
        std::thread::Builder::new()
            .name("hub-pre-auth-deadlines".to_string())
            .spawn(move || registry.sweep())
            .map(|_| ())
    }

    fn sweep(&self) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while !self.closed.load(Ordering::Acquire) {
            let now = std::time::Instant::now();
            entries = match close_expired_in(&entries, now) {
                Some(next) => {
                    self.changed
                        .wait_timeout(entries, next.saturating_duration_since(now))
                        .unwrap_or_else(|error| error.into_inner())
                        .0
                }
                None => self
                    .changed
                    .wait(entries)
                    .unwrap_or_else(|error| error.into_inner()),
            };
        }
    }

    /// 전부 닫는다. 인증 여부를 보지 않는다 — 끄기는 "지금 붙어 있는 것을
    /// 끊는다" 는 뜻이어야 한다.
    pub(super) fn close_all(&self) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // 잠금을 쥔 채로 세운다. 그래야 이 뒤에 도착한 `register` 는 잠금을
        // 기다렸다가 깃발을 보고 물러난다.
        self.closed.store(true, Ordering::Release);
        let mut wakes = Vec::new();
        for entry in entries.iter_mut() {
            let _ = entry.handle.shutdown(std::net::Shutdown::Both);
            wakes.extend(entry.wake.take());
        }
        self.changed.notify_all();
        // As in `forget`, not under the lock.
        drop(entries);
        for wake in wakes {
            wake();
        }
    }

    /// End what this member's device has open, within `grace`, and what it opens with a
    /// hello from before. Nothing is cut sooner: a call may be the one that removed it
    /// and has yet to be answered, and a watch is told why by its own thread. Whoever
    /// serves them asks [`ConnectionRegistration::is_ending`], and takes nothing more
    /// from the device.
    pub(super) fn end_team_device(
        &self,
        organization: &str,
        device: &str,
        grace: std::time::Duration,
    ) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let now = std::time::Instant::now();
        let by = now + grace;
        for entry in entries.iter_mut() {
            let holder = entry.holder.as_ref();
            if holder.is_some_and(|holder| holder.is_of(organization, device)) {
                entry.let_go = true;
                entry.deadline = Some(entry.deadline.map_or(by, |deadline| deadline.min(by)));
            }
        }
        let mut removed = self
            .removed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        removed.retain(|it| it.until > now);
        removed.push(RemovedDevice {
            organization: organization.to_string(),
            device: device.to_string(),
            by,
            until: now + grace.max(PRE_AUTH_BUDGET),
        });
        self.changed.notify_all();
    }

    /// Whether a phone's permission ends as it gets its place: it is answered then, as
    /// one that is removed right after.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn permit_nothing(&self, nothing: bool) {
        self.permits_nothing.store(nothing, Ordering::Release);
    }

    /// As a removal does, except that every socket stays: what still comes is read.
    #[cfg(test)]
    pub(super) fn let_go_of_all(&self) {
        for entry in self.entries.lock().unwrap().iter_mut() {
            entry.let_go = true;
        }
    }

    /// A phone's connections, with what they have open elsewhere. The phones' ids
    /// are no member device's.
    pub(super) fn close_device(&self, device_id: &str) {
        let phone = Holder::phone(device_id);
        let (ends, wakes): (Vec<_>, Vec<_>) = {
            let mut entries = self
                .entries
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let of_phone = |entry: &&mut LiveConnection| entry.holder.as_ref() == Some(&phone);
            entries
                .iter_mut()
                .filter(of_phone)
                .map(|entry| {
                    // First, so that nothing it still says is passed on.
                    entry.let_go = true;
                    let _ = entry.handle.shutdown(std::net::Shutdown::Both);
                    (entry.end.take(), entry.wake.take())
                })
                .unzip()
        };
        for end in ends.into_iter().flatten() {
            end();
        }
        for wake in wakes.into_iter().flatten() {
            wake();
        }
    }

    /// Whether the connection has its phone's place and the hub is ending neither it nor
    /// all.
    fn serves(&self, id: usize) -> bool {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        !self.closed.load(Ordering::Acquire)
            && entries
                .iter()
                .any(|entry| entry.id == id && entry.holder.is_some() && !entry.let_go)
    }

    fn is_ending(&self, id: usize) -> bool {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.iter().any(|entry| entry.id == id && entry.let_go)
    }
}

/// Close each connection in `entries` that is past its deadline, and answer when
/// the next pending one expires.
fn close_expired_in(
    entries: &[LiveConnection],
    now: std::time::Instant,
) -> Option<std::time::Instant> {
    let mut next = None::<std::time::Instant>;
    for entry in entries {
        let Some(deadline) = entry.deadline else {
            continue;
        };
        if now < deadline {
            next = Some(next.map_or(deadline, |next| next.min(deadline)));
        } else {
            let _ = entry.handle.shutdown(std::net::Shutdown::Both);
        }
    }
    next
}

/// 목록을 만들어 주는 것.
///
/// 트레이트로 두는 이유: 진짜 목록은 이 기계의 discovery root 를 읽고, 그건
/// 시험이 만들 수 없다. 리스너가 목록을 *흘리는지* 와 목록이 *무엇인지* 는 다른
/// 질문이고, 여기서 보는 것은 앞의 것이다.
pub trait CatalogSource: Send + Sync + 'static {
    fn catalog(&self) -> HubCatalog;

    fn remote_host(&self, _box_id: &str) -> Option<super::layout::RemoteHost> {
        None
    }

    /// Open the Hmux gateway of a remote box this source lists.
    fn remote_gateway(
        &self,
        _host: &super::layout::RemoteHost,
        _writable: bool,
        _asked: &PhonePermission,
    ) -> Result<RemoteGateway, String> {
        Err("this hub reaches no remote box".to_string())
    }

    /// Paste `picture` into the session `target` names on a remote box this
    /// source lists (`RemoteBoxes::paste`).
    fn remote_paste(
        &self,
        host: &super::layout::RemoteHost,
        target: &super::session_file::PasteTarget,
        image: &dure_hub_protocol::prompt_image::PromptImageHeader,
        picture: &[u8],
        until: std::time::Instant,
        permission: &PhonePermission,
    ) -> dure_hub_protocol::session_file::SessionFileResult {
        let _ = (host, target, image, picture, until, permission);
        dure_hub_protocol::session_file::SessionFileResult::refused(
            "This computer reaches no server's sessions",
        )
    }
}

/// 이 기계의 로컬 세션.
pub struct LocalSessions {
    pub box_id: String,
    pub box_label: String,
    /// 화면이 내려보낸 사이드바 배치. 세션마다 여기서 자리를 찾아 붙인다.
    ///
    /// 공유된다 — 화면은 store 가 바뀔 때마다 갱신하고, 카탈로그는 폰이 붙을
    /// 때마다 읽는다. 그 둘은 서로 다른 시각에 일어난다.
    pub layout: Arc<super::layout::LayoutState>,
    /// The chat-owned agents listed beside the sessions.
    pub chats: Arc<dyn ChatAgents>,
    /// Where this box's sessions are counted.
    pub local: Arc<dyn LocalBox>,
    /// How the remote boxes the layout names are reached.
    pub remotes: Arc<dyn RemoteBoxes>,
    /// Who names this box's agents that no seat names (`seats.rs`).
    pub unplaced: Arc<dyn UnplacedAgents>,
    /// What the hub's own readers read of this box's agents, for the rows
    /// no screen holds: the approval each waits on. None where nothing reads
    /// them.
    pub rows: Option<Arc<super::watched_rows::WatchedRows>>,
    /// Whether `rows` gives each row its state too: in a build that lists
    /// `live_states.v1`.
    pub live_states: bool,
    /// What recovery does for the agents, said beside their state.
    pub recovery: Arc<dyn crate::host::AgentRecovery>,
    /// The backend that keeps this box's agents' read marks, said beside
    /// their state too (#2056). None where the host keeps none: the rows
    /// then say nothing of how far they were read.
    pub reads: Option<Arc<dyn super::agent_read::AgentReads>>,
}

/// How long a list waits for the chat agents' records.
const CHAT_LIST_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a list waits for one remote box, when its own time allows.
pub(crate) const REMOTE_LIST_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);

/// How long a list waits for the host to name the agents no seat names.
const UNPLACED_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a list waits for what recovery does for the agents.
const RECOVERY_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// This box's sessions as they stand: one whose manifest still says ready
/// though the box proves its Host and provider gone ended without a record,
/// and goes to a phone ended, as the desktop shows it. Its row is then left
/// to Search, as the desktop's Work list leaves it, and no seat is found for it.
fn ended_where_gone(
    mut sessions: Vec<SessionDescriptor>,
    local: &dyn LocalBox,
) -> Vec<SessionDescriptor> {
    for session in &mut sessions {
        if session.lifecycle == SessionLifecycle::Ready && local.session_processes_gone(session) {
            session.lifecycle = SessionLifecycle::Exited;
        }
    }
    sessions
}

impl LocalSessions {
    /// Seat this box's running agents that `layout` does not (`seats.rs`).
    /// A layout no screen published stays unpublished: the phone keeps the
    /// one it remembers rather than a layout of these seats alone. Its
    /// agents are named all the same, in the sidebar this returns, which
    /// rows are presented from and no catalog carries: a full Host's own hub
    /// has no screen at all (#2247).
    fn seat_unplaced(
        &self,
        layout: &mut SidebarLayout,
        sessions: &[SessionDescriptor],
        chats: &[ChatAgent],
    ) -> Option<SidebarLayout> {
        let sessions = sessions
            .iter()
            .filter(|session| {
                session.lifecycle == SessionLifecycle::Ready
                    && !layout.placements.contains_key(&session.session_id)
            })
            .map(|session| SessionKey {
                session_id: session.session_id.clone(),
                workspace_id: session.workspace_id.clone(),
            })
            .collect::<Vec<_>>();
        let chats = chats
            .iter()
            .filter(|agent| !layout.placements.contains_key(&agent.agent_id))
            .cloned()
            .collect::<Vec<_>>();
        if sessions.is_empty() && chats.is_empty() {
            return None;
        }
        let agents = self.unplaced.find(&sessions, &chats, UNPLACED_BUDGET);
        if !layout.is_published() {
            return Some(seats::names(agents));
        }
        seats::seat(layout, agents);
        None
    }
}

impl CatalogSource for LocalSessions {
    fn catalog(&self) -> HubCatalog {
        let until = std::time::Instant::now() + super::roundtrip::ROUND_TRIP_DEADLINE;
        if let Some(rows) = &self.rows {
            rows.asked(rows.now_ms());
        }
        let (mut layout, screen) = self.layout.get_with_screen();
        // Chat-owned agents live on the backend, not in Hmux: a census that
        // fails does not take their rows away.
        let chats = self.chats.list(&layout, CHAT_LIST_BUDGET);
        let remote_hosts = layout.remote_hosts.clone();
        // Offered on a remote box's rows only by a hub whose host pastes there.
        let takes_pastes = self.remotes.takes_pastes();
        let within =
            REMOTE_LIST_BUDGET.min(until.saturating_duration_since(std::time::Instant::now()));
        std::thread::scope(|scope| {
            let remote = remote_hosts
                .iter()
                .map(|host| {
                    (
                        host,
                        scope.spawn(move || self.remotes.catalog(host, within)),
                    )
                })
                .collect::<Vec<_>>();
            // Read only where the rows carry states: recovery's records say
            // nothing beside an approval.
            let recovery = (self.live_states && self.rows.is_some())
                .then(|| scope.spawn(|| self.recovery.read(RECOVERY_BUDGET)));
            // The marks of the agents the hub serves rows of, beside their state.
            let marks = self
                .rows
                .as_ref()
                .zip(self.reads.as_ref())
                .filter(|_| self.live_states)
                .map(|(rows, reads)| {
                    let agents = rows.agents();
                    scope.spawn(move || reads.marks(&agents, super::agent_read::MARKS_BUDGET))
                });
            let census = self
                .local
                .census(std::time::Duration::from_millis(1_500))
                .map(|sessions| ended_where_gone(sessions, self.local.as_ref()));
            let names = self.seat_unplaced(
                &mut layout,
                census.as_deref().unwrap_or_default(),
                &chats.agents,
            );
            let shown = names.as_ref().unwrap_or(&layout);
            let mut catalog = HubCatalog {
                boxes: Vec::new(),
                // Kept by every hub. One that lists no Host of another hub,
                // as a full Host's own, is named none (#2247).
                held_hosts: true,
                chat_sessions: shown.chat_sessions(chats.agents, &self.box_id, &self.box_label),
                hub_catalog_version: HUB_CATALOG_VERSION,
                layout: layout.to_catalog_layout(),
                // Every host takes a grant (#660 S3). With no service to use,
                // the registration answers `not_configured`.
                push_registration: Some(dure_hub_protocol::push::PUSH_REGISTRATION_VERSION),
                sessions: Vec::new(),
                unreachable: Vec::new(),
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                personal: None,
                agent_spawn: None,
            };
            let recovery = recovery
                .map(|task| task.join().unwrap_or_default())
                .unwrap_or_default();
            let marks = marks.and_then(|task| task.join().ok().flatten());
            if let Some(rows) = &self.rows {
                rows.serve_chats(
                    &mut catalog.chat_sessions,
                    &screen,
                    self.live_states,
                    &recovery,
                    marks.as_ref(),
                );
            }
            match census {
                Ok(sessions) => {
                    catalog.sessions = sessions
                        .iter()
                        .map(|descriptor| {
                            let mut entry = catalog::entry_from(
                                descriptor,
                                &self.box_id,
                                &self.box_label,
                                self.local.recorded_conversations(),
                            );
                            shown.present(&mut entry);
                            entry
                        })
                        .collect::<Vec<HubCatalogEntry>>();
                    if let Some(rows) = &self.rows {
                        rows.serve(
                            &mut catalog.sessions,
                            &screen,
                            rows.now_ms(),
                            self.live_states,
                            &recovery,
                            marks.as_ref(),
                        );
                    }
                }
                Err(error) => catalog.unreachable.push(UnreachableBox {
                    box_id: self.box_id.clone(),
                    box_label: self.box_label.clone(),
                    detail: error.to_string(),
                }),
            }
            catalog
                .unreachable
                .extend(chats.unread.map(|detail| UnreachableBox {
                    box_id: self.box_id.clone(),
                    box_label: self.box_label.clone(),
                    detail,
                }));
            let mut read = Vec::new();
            for (host, task) in remote {
                match task.join() {
                    Ok(Ok(ListedBox { mut rows, account })) => {
                        read.push(&host.id);
                        rows.iter_mut().for_each(|row| {
                            shown.present(row);
                            row.paste_images = takes_pastes;
                        });
                        catalog.sessions.extend(rows);
                        // The account the rows were read as: a phone that holds
                        // that account's own hub takes them as its (#2247).
                        if let Some(account) = account {
                            catalog.name_box(host.id.clone(), account);
                        }
                    }
                    Ok(Err(detail)) => catalog.unreachable.push(UnreachableBox {
                        box_id: host.id.clone(),
                        box_label: host.name.clone(),
                        detail,
                    }),
                    Err(_) => catalog.unreachable.push(UnreachableBox {
                        box_id: host.id.clone(),
                        box_label: host.name.clone(),
                        detail: "remote catalog task stopped".to_string(),
                    }),
                }
            }
            // A server whose rows weren't read, by the account its backend proved
            // to the app: it may run chat agents alone, or none from here, and a
            // phone that holds its hub says by this which server that is (#2247).
            for HubBox { box_id, account } in &layout.box_accounts {
                if !read.contains(&box_id) {
                    catalog.name_box(box_id.clone(), account.clone());
                }
            }
            catalog
        })
    }

    fn remote_host(&self, box_id: &str) -> Option<super::layout::RemoteHost> {
        self.layout.remote_host(box_id)
    }

    fn remote_gateway(
        &self,
        host: &super::layout::RemoteHost,
        writable: bool,
        asked: &PhonePermission,
    ) -> Result<RemoteGateway, String> {
        self.remotes.gateway(host, writable, asked)
    }

    fn remote_paste(
        &self,
        host: &super::layout::RemoteHost,
        target: &super::session_file::PasteTarget,
        image: &dure_hub_protocol::prompt_image::PromptImageHeader,
        picture: &[u8],
        until: std::time::Instant,
        permission: &PhonePermission,
    ) -> dure_hub_protocol::session_file::SessionFileResult {
        self.remotes
            .paste(host, target, image, picture, until, permission)
    }
}

impl HubServer {
    /// 켠다. 이미 돌고 있으면 먼저 끈다 — 두 리스너가 같은 인증서로 다른 포트를
    /// 듣고 있으면 페어링 QR 이 어느 쪽을 가리키는지 알 수 없다.
    pub fn start(
        &self,
        address: &str,
        port: u16,
        certificate: &HubCertificate,
        registry: Arc<DeviceRegistry>,
        source: Arc<dyn CatalogSource>,
    ) -> Result<HubStatus, String> {
        self.start_with_budget(
            (address, port),
            certificate,
            registry,
            HubServices::catalog_only(source),
            PRE_AUTH_BUDGET,
        )
    }

    pub fn start_with_gateway(
        &self,
        address: &str,
        port: u16,
        certificate: &HubCertificate,
        registry: Arc<DeviceRegistry>,
        services: HubServices,
    ) -> Result<HubStatus, String> {
        self.start_with_budget(
            (address, port),
            certificate,
            registry,
            services,
            PRE_AUTH_BUDGET,
        )
    }

    /// 인증 마감을 주입하는 형태.
    ///
    /// 시험을 위해서만 갈라져 있다. 30 초를 기다리는 시험은 아무도 돌리지
    /// 않으므로, 마감이 *실제 루프를 지나 집행되는지* 를 보려면 그 값을 바꿔
    /// 끼울 수 있어야 한다 — 등록부를 직접 만들어 보는 시험은 루프가 그것을
    /// 부르는지까지는 말해 주지 못한다.
    fn start_with_budget(
        &self,
        endpoint: (&str, u16),
        certificate: &HubCertificate,
        registry: Arc<DeviceRegistry>,
        services: HubServices,
        pre_auth_budget: std::time::Duration,
    ) -> Result<HubStatus, String> {
        let (address, port) = endpoint;
        self.stop();

        let config = listener::server_config(certificate).map_err(|error| error.to_string())?;
        let owned_restart = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .last_stopped
                .take()
                .is_some_and(|endpoint| endpoint.matches(address, port))
        };
        let socket = bind_listener(address, port, owned_restart)
            .map_err(|error| format!("Could not open a listener at {address}:{port}: {error}"))?;
        let bound = socket.local_addr().map_err(|error| error.to_string())?;
        socket
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;

        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(LiveConnections::default());
        // 인증 마감은 등록부의 청소 스레드가 집행한다. 그것 없이 연결을 받으면
        // 마감 없는 슬롯이 생기므로, 띄우지 못하면 켜지 않는다.
        connections
            .enforce_deadlines()
            .map_err(|error| format!("Could not enforce the connection deadline: {error}"))?;
        let fingerprint = certificate.fingerprint();
        let handle = std::thread::spawn({
            let stop = stop.clone();
            let connections = Arc::clone(&connections);
            move || {
                serve_loop(
                    socket,
                    config,
                    registry,
                    services,
                    stop,
                    connections,
                    pre_auth_budget,
                )
            }
        });

        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.running = Some(Running {
            requested_address: address.to_string(),
            requested_port: port,
            address: bound.ip().to_string(),
            port: bound.port(),
            fingerprint: fingerprint.clone(),
            stop,
            handle: Some(handle),
            connections,
        });
        Ok(HubStatus {
            running: true,
            address: Some(bound.ip().to_string()),
            port: Some(bound.port()),
            fingerprint: Some(fingerprint),
        })
    }

    /// 끈다. 돌고 있지 않으면 아무 일도 하지 않는다.
    ///
    /// 스레드가 끝날 때까지 기다린다. 기다리지 않으면 다음 `start` 가 같은 포트에
    /// 바인딩하려다 "주소 사용 중" 으로 실패하고, 사용자에게는 "껐다 켰더니 안
    /// 된다" 로 보인다.
    pub fn stop(&self) {
        let taken = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.running.take()
        };
        if let Some(mut running) = taken {
            let stopped_endpoint = StoppedEndpoint::from_running(&running);
            running.stop.store(true, Ordering::Release);
            // 붙어 있는 연결을 먼저 닫는다. accept 루프만 세우면 그 스레드들은
            // `read` 안에 남아 앱이 끝날 때까지 계속 서빙한다 — 사용자가 끄기를
            // 누른 뒤에도.
            running.connections.close_all();
            if let Some(handle) = running.handle.take() {
                let _ = handle.join();
            }
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // 동시에 새 start 가 이미 성공했다면 그 리스너의 소유권을 덮지 않는다.
            if state.running.is_none() {
                state.last_stopped = Some(stopped_endpoint);
            }
        }
    }

    pub fn status(&self) -> HubStatus {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        match state.running.as_ref() {
            Some(running) => HubStatus {
                running: true,
                address: Some(running.address.clone()),
                port: Some(running.port),
                fingerprint: Some(running.fingerprint.clone()),
            },
            None => HubStatus::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn connections(&self) -> Arc<LiveConnections> {
        let state = self.state.lock().unwrap();
        Arc::clone(&state.running.as_ref().unwrap().connections)
    }

    pub fn disconnect_device(&self, device_id: &str) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(running) = state.running.as_ref() {
            running.connections.close_device(device_id);
        }
    }
}

fn bind_listener(address: &str, port: u16, owned_restart: bool) -> std::io::Result<TcpListener> {
    bind_listener_with_retry(
        address,
        port,
        owned_restart,
        OWNED_RESTART_BIND_BUDGET,
        OWNED_RESTART_BIND_INTERVAL,
        listener::bind,
    )
}

fn bind_listener_with_retry(
    address: &str,
    port: u16,
    owned_restart: bool,
    budget: std::time::Duration,
    interval: std::time::Duration,
    mut bind: impl FnMut(&str, u16) -> std::io::Result<TcpListener>,
) -> std::io::Result<TcpListener> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        match bind(address, port) {
            Ok(socket) => return Ok(socket),
            Err(error) if owned_restart && error.kind() == std::io::ErrorKind::AddrInUse => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return Err(error);
                }
                std::thread::sleep(interval.min(deadline.saturating_duration_since(now)));
            }
            Err(error) => return Err(error),
        }
    }
}

impl Drop for HubServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve_loop(
    socket: TcpListener,
    config: Arc<rustls::ServerConfig>,
    registry: Arc<DeviceRegistry>,
    services: HubServices,
    stop: Arc<AtomicBool>,
    connections: Arc<LiveConnections>,
    pre_auth_budget: std::time::Duration,
) {
    let live = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Acquire) {
        match socket.accept() {
            Ok((stream, _)) => {
                // 상한을 넘으면 받자마자 닫는다. 대기열에 쌓으면 메모리로 같은
                // 문제가 되고, 폰은 다시 붙으면 그만이다.
                let Some(place) = Place::take(&live, places::PHONES.threads()) else {
                    drop(stream);
                    continue;
                };
                // 닫을 손잡이를 못 얻으면 서빙하지 않는다. 그런 연결은 끄기로도
                // 마감으로도 닫히지 않아서, 받아 두면 아무도 못 끊는 슬롯이 된다.
                let Some(registration) = connections.register(&stream, pre_auth_budget) else {
                    drop(stream);
                    continue;
                };
                let config = config.clone();
                let registry = registry.clone();
                let services = services.clone();
                std::thread::spawn(move || {
                    let _place = place;
                    serve_one(
                        stream,
                        config,
                        registry.as_ref(),
                        services.served(&registration),
                        &registration,
                    );
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(ACCEPT_IDLE);
            }
            // 다른 오류로 루프를 멈추지 않는다. 한 연결이 실패하는 것과 리스너가
            // 죽는 것은 다르고, 후자는 사용자가 끌 때만 일어나야 한다.
            Err(_) => std::thread::sleep(ACCEPT_IDLE),
        }
    }
}

/// Give `connection` a place as `device`'s, or say that it has none. From then on it
/// is cut with its phone, so the list is read again only then: a phone is answered
/// while it is on the list.
fn takes_a_phones_place(
    connection: &ConnectionRegistration,
    registry: &DeviceRegistry,
    device: &DeviceToken,
) -> bool {
    if !connection.prove_phone(&device.device_id) {
        return false;
    }
    match registry.snapshot() {
        Ok(list) => identity::authenticate(&device.token, &list.devices).is_some(),
        Err(error) => {
            eprintln!(
                "[hub] Rejecting the connection because the device list could not be read: {error}"
            );
            false
        }
    }
}

/// Serve one phone, on a connection the listener accepted or the relay paired
/// with this hub.
pub(super) fn serve_one(
    stream: std::net::TcpStream,
    config: Arc<rustls::ServerConfig>,
    registry: &DeviceRegistry,
    hub: ServedHub<'_>,
    connection: &ConnectionRegistration,
) {
    // BSD 계열(macOS 포함)에서 `accept` 는 리스너의 O_NONBLOCK 를 물려준다.
    // 리눅스는 물려주지 않는다. 되돌리지 않으면 첫 `read` 가 `WouldBlock` 으로
    // 즉시 실패하고, 폰 쪽에서는 "붙자마자 끊긴다" 로만 보인다 — 그리고 그
    // 증상은 리눅스 CI 에서 재현되지 않는다.
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let _ = stream.set_read_timeout(Some(CONNECTION_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECTION_TIMEOUT));

    let Ok(mut tls) = listener::accept_tls(stream, config) else {
        return;
    };
    // 이유를 돌려주지 않는다 — 붙어 보는 것만으로 어떤 기기가 등록돼 있는지
    // 알 수 있게 되는 것을 막는다(`listener` 모듈 주석).
    let Ok(hello) = listener::read_hello(&mut tls) else {
        return;
    };
    // What is asked decides which credential the greeting holds, so it is
    // looked at before any credential is. A code's secret is never compared
    // with device tokens, nor a device token with anything but them.
    //
    // A redemption takes no phone's place ([`places`]): it is one short answer,
    // and it keeps the time of a connection that has proved nothing. One that is
    // cut off ends without a clean close, and the phone repeats it.
    if let HubRequest::RedeemOfferV1 {
        redemption_id,
        device_label,
        known_as,
    } = &hello.request
    {
        pairing_codes::serve(
            tls,
            registry,
            hub.codes,
            &hello.token,
            redemption_id,
            &pairing_codes::Phone {
                label: device_label,
                known_as: known_as.as_ref(),
            },
        );
        return;
    }

    // 연결마다 목록을 다시 읽는다. 켤 때 찍은 스냅샷을 들고 있으면 취소가 앱을
    // 다시 켤 때까지 반영되지 않는다 — `devices` 모듈 주석 참조.
    let devices = match registry.snapshot() {
        Ok(devices) => devices,
        Err(error) => {
            // 목록을 읽지 못하면 아무도 통과하지 못한다. 조용히 실패하면
            // "폰이 안 붙는다" 만 남고 이유가 어디에도 없다.
            eprintln!(
                "[hub] Rejecting the connection because the device list could not be read: {error}"
            );
            return;
        }
    };

    // A phone drops this computer only when its session list is refused. Its other
    // requests end the same way and change nothing there (`take_back_grant` in
    // `mobile/src-tauri/src/lib.rs`).
    let lists = matches!(hello.request, HubRequest::Catalog).then(|| hello.token.clone());
    let hello = match listener::authenticate(hello, &devices) {
        Ok(hello) => hello,
        // 이유를 돌려주지 않는다 — 붙어 보는 것만으로 어떤 기기가 등록돼 있는지
        // 알 수 있게 되는 것을 막는다(`listener` 모듈 주석). Only a phone this
        // hub removed, and that asked, hears that it was removed.
        Err(error) => {
            if listener::end_unaccepted(tls, &error)
                && let (Some(untold), Some(token)) = (hub.untold, lists)
            {
                untold.told(&token);
            }
            return;
        }
    };
    // 마감에서 벗어나는 지점. 여기까지 왔다는 것은 등록된 기기가 토큰을
    // 증명했다는 뜻이고, 그 뒤로 조용한 것은 정상이다 — 터미널은 사용자가
    // 타이핑할 때만 말한다.
    //
    // A phone whose places are all taken is cut off, as it was when the hub did
    // not answer its dial. It knows no other word for it. One that left the list
    // meanwhile hears so when it connects again.
    if !takes_a_phones_place(connection, registry, hello.device) {
        return;
    }
    if hello
        .device
        .redeemed
        .is_some_and(|redeemed| !redeemed.connected)
    {
        // Once per pairing. A failure keeps no phone out: its next connection
        // records it.
        if let Err(error) = registry.record_connection(&hello.device.device_id) {
            eprintln!("[hub] Could not record a phone's first connection: {error}");
        }
    }
    if listener::write_ack(&mut tls, hello.device).is_err() {
        return;
    }

    super::dispatch::serve(tls, registry, hello.device, hello.request, &hub);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::ListedChats;
    use crate::layout::{ChatAgent, LayoutState, RemoteHost, SidebarLayout};
    use dure_hub_protocol::hello;
    use std::io::{Read as _, Write as _};

    static HUB_TEST_NETWORK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct FixedCatalog(HubCatalog);

    impl CatalogSource for FixedCatalog {
        fn catalog(&self) -> HubCatalog {
            self.0.clone()
        }
    }

    fn empty_catalog() -> Arc<dyn CatalogSource> {
        Arc::new(FixedCatalog(HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            chat_sessions: Vec::new(),
            hub_catalog_version: HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            personal: None,
            agent_spawn: None,
        }))
    }

    /// 소켓이 *닫혔는지*. 타임아웃은 닫힌 것이 아니라 아직 살아 있는 것이다.
    ///
    /// `is_err()` 로 판정하면 읽기 타임아웃이 "닫혔다" 로 세어져, 연결이 멀쩡히
    /// 살아 있을 때도 통과하는 시험이 된다 — 실제로 한 번 그렇게 썼고, 고친 코드를
    /// 되돌려도 통과하는 것으로 들켰다.
    /// A box with no sessions, and its chat agents.
    struct OnlyChats(ListedChats);

    impl LocalBox for OnlyChats {
        fn catalog(&self) -> Result<hmux_client::LocalSessionCatalog, hmux_client::ClientError> {
            unreachable!("the list opens no session")
        }

        fn census(
            &self,
            _budget: std::time::Duration,
        ) -> Result<Vec<hmux_client::SessionDescriptor>, String> {
            Ok(Vec::new())
        }

        fn process_started_unix_ms(&self, _process_id: u32) -> Option<u64> {
            None
        }
    }

    impl ChatAgents for OnlyChats {
        fn list(&self, _: &SidebarLayout, _: std::time::Duration) -> ListedChats {
            self.0.clone()
        }

        fn find(&self, _: &str, _: std::time::Duration) -> Result<Option<ChatAgent>, String> {
            unreachable!("the list names every agent itself")
        }
    }

    impl RemoteBoxes for OnlyChats {
        fn catalog(&self, _: &RemoteHost, _: std::time::Duration) -> Result<ListedBox, String> {
            unreachable!("the layout names no remote box")
        }

        fn gateway(
            &self,
            _: &RemoteHost,
            _: bool,
            _: &PhonePermission,
        ) -> Result<RemoteGateway, String> {
            unreachable!("no phone attaches")
        }
    }

    fn chat(agent_id: &str, name: Option<&str>) -> ChatAgent {
        ChatAgent {
            runs_on: None,
            agent_id: agent_id.into(),
            backend_profile_id: "local".into(),
            provider_id: "claude".into(),
            name: name.map(str::to_string),
        }
    }

    fn listed(layout: Arc<LayoutState>, chats: Arc<dyn ChatAgents>) -> HubCatalog {
        LocalSessions {
            box_id: "this-laptop".into(),
            box_label: "Laptop".into(),
            layout,
            chats,
            local: Arc::new(OnlyChats(ListedChats::default())),
            remotes: Arc::new(OnlyChats(ListedChats::default())),
            unplaced: Arc::new(crate::host::NoUnplacedAgents),
            rows: None,
            live_states: false,
            recovery: Arc::new(crate::host::NoAgentRecovery),
            reads: None,
        }
        .catalog()
    }

    /// "No chat agents" and "some could not be read" are different facts. The
    /// phone is told which, and still lists the agents that were read.
    #[test]
    fn chat_agents_that_cannot_be_read_are_reported_not_left_out() {
        let none = listed(Arc::default(), Arc::new(OnlyChats(ListedChats::default())));
        assert!(none.chat_sessions.is_empty() && none.unreachable.is_empty());

        let some = listed(
            Arc::default(),
            Arc::new(OnlyChats(ListedChats {
                agents: vec![chat("agent-1", None)],
                unread: Some("could not read them all".into()),
            })),
        );
        assert_eq!(some.chat_sessions.len(), 1);
        assert_eq!(some.unreachable.len(), 1);
        assert_eq!(some.unreachable[0].box_id, "this-laptop");
        assert_eq!(some.unreachable[0].detail, "could not read them all");
    }

    /// An agent no sidebar placed is listed by the name its backend records.
    #[test]
    fn a_chat_agent_with_no_seat_is_listed_by_its_own_name() {
        let catalog = listed(
            Arc::default(),
            Arc::new(OnlyChats(ListedChats {
                agents: vec![chat("agent-1", Some("Fix the build"))],
                unread: None,
            })),
        );
        assert_eq!(catalog.chat_sessions.len(), 1);
        assert_eq!(
            catalog.chat_sessions[0].display_title.as_deref(),
            Some("Fix the build")
        );
    }

    /// The screen can publish its sidebar at any moment. A list is drawn from
    /// one of them: a seat that came meanwhile is in the next list, whole.
    #[test]
    fn a_list_is_drawn_from_one_layout() {
        /// Seats an agent just before the sidebar's chats are asked for.
        struct SeatedMeanwhile(Arc<LayoutState>);

        impl ChatAgents for SeatedMeanwhile {
            fn list(&self, layout: &SidebarLayout, within: std::time::Duration) -> ListedChats {
                let seat = serde_json::json!({
                    "desktop": "Workspace", "project": "dure", "title": "Late", "order": 0,
                });
                self.0.set(SidebarLayout {
                    placements: [("agent-1".to_string(), serde_json::from_value(seat).unwrap())]
                        .into(),
                    desktop_order: vec!["Workspace".into()],
                    chat_agents: vec![chat("agent-1", None)],
                    ..Default::default()
                });
                self.0.list(layout, within)
            }

            fn find(&self, _: &str, _: std::time::Duration) -> Result<Option<ChatAgent>, String> {
                unreachable!("the list names every agent itself")
            }
        }

        let layout = Arc::new(LayoutState::default());
        let chats = Arc::new(SeatedMeanwhile(Arc::clone(&layout)));
        assert!(listed(Arc::clone(&layout), chats).chat_sessions.is_empty());
        let next = listed(Arc::clone(&layout), layout).chat_sessions;
        assert_eq!(next[0].display_title.as_deref(), Some("Late"));
    }

    /// This box's sessions and chat agents, and who names the agents no
    /// seat names: it names each one it is asked about and remembers what it
    /// was asked.
    struct Census {
        sessions: Vec<hmux_client::SessionDescriptor>,
        /// The sessions whose Host and provider this box proves gone.
        gone: Vec<&'static str>,
        chats: ListedChats,
        asked: Mutex<Vec<(Vec<String>, Vec<String>)>>,
    }

    impl LocalBox for Census {
        fn catalog(&self) -> Result<hmux_client::LocalSessionCatalog, hmux_client::ClientError> {
            unreachable!("the list opens no session")
        }

        fn census(
            &self,
            _: std::time::Duration,
        ) -> Result<Vec<hmux_client::SessionDescriptor>, String> {
            Ok(self.sessions.clone())
        }

        fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
            None
        }

        fn session_processes_gone(&self, session: &hmux_client::SessionDescriptor) -> bool {
            self.gone.contains(&session.session_id.as_str())
        }
    }

    impl ChatAgents for Census {
        fn list(&self, _: &SidebarLayout, _: std::time::Duration) -> ListedChats {
            self.chats.clone()
        }

        fn find(&self, _: &str, _: std::time::Duration) -> Result<Option<ChatAgent>, String> {
            unreachable!("the list names every agent itself")
        }
    }

    impl UnplacedAgents for Census {
        fn find(
            &self,
            sessions: &[SessionKey],
            chats: &[ChatAgent],
            _: std::time::Duration,
        ) -> Vec<seats::UnplacedAgent> {
            self.asked.lock().unwrap().push((
                sessions
                    .iter()
                    .map(|session| session.session_id.clone())
                    .collect(),
                chats.iter().map(|agent| agent.agent_id.clone()).collect(),
            ));
            sessions
                .iter()
                .map(|session| session.session_id.clone())
                .chain(chats.iter().map(|agent| agent.agent_id.clone()))
                .map(|key| seats::UnplacedAgent {
                    agent_id: format!("agent-of-{key}"),
                    title: format!("Started while closed: {key}"),
                    project: "dure".into(),
                    provider: "claude".into(),
                    manager: None,
                    key,
                })
                .collect()
        }
    }

    fn session(session_id: &str, lifecycle: hmux_client::SessionLifecycle) -> SessionDescriptor {
        let mut session = crate::test_hub::descriptor();
        session.session_id = session_id.into();
        session.lifecycle = lifecycle;
        session
    }

    fn census_of(layout: SidebarLayout) -> (Arc<Census>, HubCatalog) {
        let census = Arc::new(Census {
            sessions: vec![
                session("session-placed", SessionLifecycle::Ready),
                session("session-new", SessionLifecycle::Ready),
                session("session-ended", SessionLifecycle::Exited),
                session("session-gone", SessionLifecycle::Ready),
            ],
            gone: vec!["session-gone"],
            chats: ListedChats {
                agents: vec![chat("agent-chat", Some("Plan the release"))],
                unread: None,
            },
            asked: Mutex::default(),
        });
        let state = Arc::new(LayoutState::default());
        state.set(layout);
        let catalog = LocalSessions {
            box_id: "this-laptop".into(),
            box_label: "Laptop".into(),
            layout: state,
            chats: census.clone(),
            local: census.clone(),
            remotes: Arc::new(OnlyChats(ListedChats::default())),
            unplaced: census.clone(),
            rows: None,
            live_states: false,
            recovery: Arc::new(crate::host::NoAgentRecovery),
            reads: None,
        }
        .catalog();
        (census, catalog)
    }

    /// The host is asked only about running rows no seat names, and the
    /// agents it names are listed under their own titles in the group the
    /// desktop gives an agent it has not opened.
    #[test]
    fn running_agents_nobody_placed_are_listed_in_the_unopened_group() {
        let seat = serde_json::json!({
            "desktop": "Workspace", "project": "dure", "title": "Placed", "order": 0,
        });
        let (census, catalog) = census_of(SidebarLayout {
            placements: [(
                "session-placed".to_string(),
                serde_json::from_value(seat).unwrap(),
            )]
            .into(),
            desktop_order: vec!["Workspace".into()],
            ..Default::default()
        });

        assert_eq!(
            *census.asked.lock().unwrap(),
            [(
                vec!["session-new".to_string()],
                vec!["agent-chat".to_string()]
            )],
            "an exited row and a seated one are not asked about"
        );
        // Every host takes a phone's alert grant (#660 S3).
        assert_eq!(
            catalog.push_registration,
            Some(dure_hub_protocol::push::PUSH_REGISTRATION_VERSION)
        );
        let layout = catalog
            .layout
            .expect("the screen's layout, with the new seats");
        assert_eq!(layout.desktop_order, ["Workspace", seats::UNOPENED_DESKTOP]);
        assert_eq!(
            layout.placements["session-new"].desktop,
            seats::UNOPENED_DESKTOP
        );
        assert_eq!(
            layout.placements["agent-chat"].desktop,
            seats::UNOPENED_DESKTOP
        );
        assert!(!layout.placements.contains_key("session-ended"));
        let title = |session_id: &str| {
            catalog
                .sessions
                .iter()
                .find(|entry| entry.session_id == session_id)
                .and_then(|entry| entry.display_title.clone())
        };
        assert_eq!(title("session-placed").as_deref(), Some("Placed"));
        assert_eq!(
            title("session-new").as_deref(),
            Some("Started while closed: session-new")
        );
        assert_eq!(title("session-ended"), None);
        let new = catalog
            .sessions
            .iter()
            .find(|entry| entry.session_id == "session-new")
            .unwrap();
        assert_eq!(
            new.presentation
                .as_ref()
                .and_then(|presentation| presentation.agent_id.as_deref()),
            Some("agent-of-session-new")
        );
        assert_eq!(
            catalog.chat_sessions[0].display_title.as_deref(),
            Some("Started while closed: agent-chat")
        );
    }

    /// With no layout a screen published, as on a full Host's own hub, which
    /// no screen attaches to (#2247), no layout is sent: a phone keeps the
    /// sidebar it remembers. Each running agent still has its name on its
    /// row, and says whose it is.
    #[test]
    fn with_no_published_layout_agents_are_named_on_their_rows_alone() {
        let (census, catalog) = census_of(SidebarLayout::default());
        assert_eq!(
            *census.asked.lock().unwrap(),
            [(
                vec!["session-placed".to_string(), "session-new".to_string()],
                vec!["agent-chat".to_string()]
            )],
            "an exited row is not asked about"
        );
        assert_eq!(catalog.layout, None);
        assert_eq!(catalog.sessions.len(), 4);
        let entry = |session_id: &str| {
            catalog
                .sessions
                .iter()
                .find(|entry| entry.session_id == session_id)
                .unwrap()
        };
        assert_eq!(
            entry("session-new").display_title.as_deref(),
            Some("Started while closed: session-new")
        );
        assert_eq!(
            entry("session-new")
                .presentation
                .as_ref()
                .and_then(|presentation| presentation.agent_id.as_deref()),
            Some("agent-of-session-new")
        );
        assert_eq!(entry("session-ended").display_title, None);
        assert_eq!(
            catalog.chat_sessions[0].display_title.as_deref(),
            Some("Started while closed: agent-chat")
        );
    }

    /// A session whose manifest still says ready though the box proves its
    /// Host and provider gone, as every one is after its computer restarts,
    /// goes to a phone ended, as the desktop shows it: it offers what an ended
    /// session offers, and no seat is looked for. One the box can't prove gone
    /// goes as its manifest says.
    #[test]
    fn a_running_session_whose_processes_are_proven_gone_goes_as_ended() {
        let (census, catalog) = census_of(SidebarLayout::default());
        let entry = |session_id: &str| {
            catalog
                .sessions
                .iter()
                .find(|entry| entry.session_id == session_id)
                .unwrap()
        };
        assert_eq!(entry("session-gone").lifecycle, "exited");
        assert_eq!(entry("session-new").lifecycle, "ready");
        let mut gone = entry("session-gone").clone();
        gone.session_id = "session-ended".into();
        assert_eq!(&gone, entry("session-ended"));
        assert!(
            census
                .asked
                .lock()
                .unwrap()
                .iter()
                .all(|(sessions, _)| !sessions.contains(&"session-gone".to_string())),
            "no seat is looked for an ended session"
        );
    }

    fn is_closed(outcome: &std::io::Result<usize>) -> bool {
        match outcome {
            Ok(0) => true,
            Ok(_) => false,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        }
    }

    fn network_test_guard() -> std::sync::MutexGuard<'static, ()> {
        HUB_TEST_NETWORK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    #[test]
    fn a_stopped_hub_says_so_rather_than_guessing() {
        let server = HubServer::default();

        let status = server.status();

        assert!(!status.running);
        assert_eq!(status.address, None);
        assert_eq!(status.port, None);
        assert_eq!(status.fingerprint, None);
    }

    #[test]
    fn starting_reports_the_address_the_os_actually_chose() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();

        // 포트 0 을 요청하면 OS 가 고른다. 화면은 요청한 값이 아니라 고른 값을
        // 보여줘야 한다 — 폰이 그 포트로 온다.
        let status = server
            .start("127.0.0.1", 0, &certificate, registry, empty_catalog())
            .expect("리스너가 선다");

        assert!(status.running);
        assert_eq!(status.address.as_deref(), Some("127.0.0.1"));
        assert!(status.port.unwrap() > 0);
        assert_eq!(status.fingerprint, Some(certificate.fingerprint()));

        server.stop();
        assert!(!server.status().running);
    }

    /// 껐다 켜는 것이 반복해서 되어야 한다. 스레드를 기다리지 않거나 직전에
    /// 소유했던 포트의 반환을 기다리지 않으면 다음 `start` 가 같은 포트에
    /// 바인딩하지 못하고, 사용자에게는 "껐다 켰더니 안 된다" 로 보인다.
    #[test]
    fn a_hub_can_be_restarted_on_the_same_port() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();

        let port = server
            .start(
                "127.0.0.1",
                0,
                &certificate,
                registry.clone(),
                empty_catalog(),
            )
            .unwrap()
            .port
            .unwrap();

        for attempt in 1..=32 {
            server.stop();

            let restarted = server
                .start(
                    "127.0.0.1",
                    port,
                    &certificate,
                    registry.clone(),
                    empty_catalog(),
                )
                .unwrap_or_else(|error| panic!("hub restart {attempt} failed: {error}"));
            assert_eq!(restarted.port, Some(port));
        }
        server.stop();
    }

    #[test]
    fn an_owned_restart_retries_the_bind_operation_itself() {
        let _network = network_test_guard();
        let mut attempts = 0;

        let socket = bind_listener_with_retry(
            "127.0.0.1",
            0,
            true,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(1),
            |address, port| {
                attempts += 1;
                if attempts < 3 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "injected transient conflict",
                    ))
                } else {
                    listener::bind(address, port)
                }
            },
        )
        .expect("직전 소유 포트의 일시 충돌은 bind 자체를 다시 시도한다");

        assert_eq!(attempts, 3);
        drop(socket);
    }

    #[test]
    fn bind_retry_is_bounded_and_requires_prior_ownership() {
        for (owned_restart, budget) in [
            (true, std::time::Duration::ZERO),
            (false, std::time::Duration::from_secs(1)),
        ] {
            let mut attempts = 0;
            let error = bind_listener_with_retry(
                "127.0.0.1",
                1,
                owned_restart,
                budget,
                std::time::Duration::ZERO,
                |_, _| {
                    attempts += 1;
                    Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "injected persistent conflict",
                    ))
                },
            )
            .expect_err("재시도 예산 또는 소유권이 없으면 충돌을 그대로 돌려준다");

            assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
            assert_eq!(attempts, 1);
        }
    }

    /// 끄기가 이미 붙어 있는 연결을 끊는다.
    ///
    /// 이 시험이 잡는 실패: `stop` 이 accept 루프만 세우고 연결 스레드는 그대로
    /// 두는 것. 그러면 기기 접근을 취소하고 허브를 껐다 켜도 이미 붙은 폰이 계속
    /// 서빙되고, 앱을 종료해야 끊긴다 — 사용자에게는 취소가 듣지 않는 것으로
    /// 보인다.
    ///
    /// TLS 를 하지 않고 TCP 로만 붙는다. 여기서 보는 것은 "붙어 있는 소켓이
    /// 끄기에 닫히는가" 이고, 그 답은 핸드셰이크를 마쳤는지와 무관하다.
    #[test]
    fn stopping_closes_a_connection_that_is_already_open() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();
        let port = server
            .start("127.0.0.1", 0, &certificate, registry, empty_catalog())
            .unwrap()
            .port
            .unwrap();

        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        // 등록될 때까지 *관측하며* 기다린다. 고정 시간으로 기다리면, 부하가 걸려
        // 아직 backlog 에 있을 때 이 시험이 조용히 통과한다 — `stop` 이 리스너를
        // 떨어뜨리면 macOS 가 backlog 를 RST 로 털고, 그 RST 는 "닫혔다" 로
        // 읽히기 때문이다. 그러면 시험은 고친 것을 검사하지 않는다.
        assert!(
            wait_until(|| registered_count(&server) == 1),
            "연결이 등록되지 않았다 — 이 뒤의 판정은 아무것도 증명하지 못한다"
        );

        server.stop();

        // 닫힌 소켓에서의 read 는 0(EOF) 이거나 오류다. 둘 다 "끊겼다" 이고,
        // 끊기지 않았다면 여기서 읽기 타임아웃까지 막힌다.
        peer.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0_u8; 1];
        let outcome = peer.read(&mut buffer);
        assert!(
            is_closed(&outcome),
            "끄기 뒤에도 연결이 살아 있다: {outcome:?}"
        );
    }

    /// 조건이 참이 될 때까지 짧게 기다린다. 참이면 `true`.
    ///
    /// 고정 `sleep` 대신 쓰는 이유: 기다림이 짧으면 시험이 흔들리고, 길면 매번
    /// 그만큼 느려진다. 관측할 수 있는 신호가 있으면 둘 다 피한다.
    fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        condition()
    }

    /// 지금 등록된 연결 수. 돌고 있지 않으면 0.
    fn registered_count(server: &HubServer) -> usize {
        let state = server
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state
            .running
            .as_ref()
            .map_or(0, |running| running.connections.len())
    }

    /// 마감이 *실제 루프를 지나* 집행된다.
    ///
    /// 등록부를 직접 만들어 보는 시험은 `close_expired` 가 옳게 도는지까지만
    /// 말한다. 이 시험은 그 위를 본다 — accept 루프가 그것을 부르는지, 그리고
    /// `register` 가 예산을 받는지. 둘 중 하나만 빠져도 조용한 상대가 슬롯을
    /// 무한히 잡는 상태로 돌아간다.
    #[test]
    fn the_accept_loop_closes_a_silent_peer_at_the_deadline() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();
        let port = server
            .start_with_budget(
                ("127.0.0.1", 0),
                &certificate,
                registry,
                HubServices::catalog_only(empty_catalog()),
                std::time::Duration::from_millis(50),
            )
            .unwrap()
            .port
            .unwrap();

        // 붙기만 하고 한 바이트도 보내지 않는다. TLS 핸드셰이크조차 시작하지
        // 않으므로 인증은 영영 일어나지 않는다.
        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        peer.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();

        let mut buffer = [0_u8; 1];
        let outcome = peer.read(&mut buffer);

        assert!(
            is_closed(&outcome),
            "마감이 지나도 조용한 상대가 슬롯을 쥐고 있다: {outcome:?}"
        );
        server.stop();
    }

    #[test]
    fn completing_tls_without_a_device_token_does_not_escape_the_deadline() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();
        let port = server
            .start_with_budget(
                ("127.0.0.1", 0),
                &certificate,
                registry,
                HubServices::catalog_only(empty_catalog()),
                std::time::Duration::from_millis(50),
            )
            .unwrap()
            .port
            .unwrap();

        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(rustls::pki_types::CertificateDer::from(
                certificate.der.clone(),
            ))
            .unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let connection = rustls::ClientConnection::new(
            Arc::new(config),
            rustls::pki_types::ServerName::try_from("hebbian-hub.local")
                .unwrap()
                .to_owned(),
        )
        .unwrap();
        let mut tls = rustls::StreamOwned::new(connection, socket);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).unwrap();
        }

        let mut byte = [0_u8; 1];
        assert!(is_closed(&tls.read(&mut byte)));
        server.stop();
    }

    /// 끄기가 시작된 뒤에 받아진 연결도 닫힌다.
    ///
    /// 이 시험이 잡는 실패: `close_all` 이 벡터를 훑은 *뒤에* 등록되는 연결.
    /// 그것은 이미 지나간 청소를 놓치고, 루프는 곧 멈추며, `Running` 이 버려져
    /// 등록부에 손을 뻗을 길이 사라진다 — 다음 `start` 는 새 등록부를 만든다.
    /// 그러면 앱을 종료해야 끊긴다.
    #[test]
    fn a_connection_registered_after_shutdown_began_is_refused() {
        let connections = Arc::new(LiveConnections::default());
        let listener = TcpListener::bind("127.0.0.1:0").expect("리스너");
        let port = listener.local_addr().unwrap().port();
        let _peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        let (accepted, _) = listener.accept().expect("받는다");

        connections.close_all();

        assert!(
            connections
                .register(&accepted, std::time::Duration::from_secs(30))
                .is_none(),
            "끄기가 시작된 뒤에도 등록을 받아들이면, 그 연결은 아무도 못 닫는다"
        );
    }

    /// 인증을 마치지 못한 연결은 마감에 닫힌다.
    ///
    /// 이 시험이 잡는 실패: 시간 제한이 `SO_RCVTIMEO` 뿐인 것. 그것은 read
    /// 하나마다 걸리므로, 천천히 흘려보내거나 아예 조용한 상대가 슬롯을 무한히
    /// 잡는다. 상한이 8 이라 그런 연결 여덟 개면 정작 폰이 못 붙는다.
    ///
    /// 마감을 짧게 바꿔 끼우지 않고 `PRE_AUTH_BUDGET` 를 그대로 쓰면 시험이 30 초
    /// 걸리므로, 등록부를 직접 만들어 그 부분만 본다.
    #[test]
    fn a_connection_that_never_authenticates_is_closed_at_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("리스너");
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(LiveConnections::default());

        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        let (accepted, _) = listener.accept().expect("받는다");
        let registered = connections
            .register(&accepted, std::time::Duration::from_millis(1))
            .expect("등록된다");

        // 인증을 알리지 않은 채 마감을 넘긴다.
        std::thread::sleep(std::time::Duration::from_millis(20));
        connections.close_expired();

        peer.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0_u8; 1];
        let outcome = peer.read(&mut buffer);
        assert!(
            is_closed(&outcome),
            "마감을 넘긴 연결이 살아 있다: {outcome:?}"
        );
        drop(registered);
    }

    /// 인증을 마친 연결은 마감이 지나도 닫히지 않는다.
    ///
    /// 반대편 성질. 붙은 뒤에 조용한 것은 정상이다 — 터미널은 사용자가 타이핑할
    /// 때만 말한다. 마감을 인증 뒤까지 적용하면 보고만 있는 폰이 끊긴다.
    #[test]
    fn an_authenticated_connection_outlives_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("리스너");
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(LiveConnections::default());

        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        let (accepted, _) = listener.accept().expect("받는다");
        let registration = connections
            .register(&accepted, std::time::Duration::from_millis(1))
            .expect("등록된다");
        assert!(registration.prove_phone("device-1"));

        std::thread::sleep(std::time::Duration::from_millis(20));
        connections.close_expired();

        // 살아 있어야 하므로 읽기는 타임아웃으로 끝나야 한다 — EOF 가 오면
        // 닫힌 것이다.
        peer.set_read_timeout(Some(std::time::Duration::from_millis(100)))
            .unwrap();
        let mut buffer = [0_u8; 1];
        let outcome = peer.read(&mut buffer);
        assert!(
            !is_closed(&outcome),
            "인증을 마친 연결이 마감에 닫혔다: {outcome:?}"
        );
    }

    /// The registry's own sweeper closes a connection that never
    /// authenticates, with no loop calling for it: the relay link's loop
    /// blocks on its control socket and would never ask. An authenticated
    /// connection stays.
    #[test]
    fn the_deadline_sweeper_closes_only_what_never_authenticated() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let connections = Arc::new(LiveConnections::default());
        connections.enforce_deadlines().unwrap();

        let mut silent = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_silent, _) = listener.accept().unwrap();
        let _silent = connections
            .register(&accepted_silent, std::time::Duration::from_millis(50))
            .unwrap();
        let mut paired = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_paired, _) = listener.accept().unwrap();
        let registration = connections
            .register(&accepted_paired, std::time::Duration::from_millis(300))
            .unwrap();
        assert!(registration.prove_phone("device-1"));

        silent
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut byte = [0_u8; 1];
        let outcome = silent.read(&mut byte);
        assert!(is_closed(&outcome), "the silent peer is open: {outcome:?}");

        std::thread::sleep(std::time::Duration::from_millis(400));
        paired
            .set_read_timeout(Some(std::time::Duration::from_millis(100)))
            .unwrap();
        let outcome = paired.read(&mut byte);
        assert!(
            !is_closed(&outcome),
            "the paired peer was closed: {outcome:?}"
        );

        // Closing the registry ends the sweeper with it.
        connections.close_all();
    }

    /// Strangers share a pool, and the oldest of them goes when it is full.
    /// Whoever proved something stays, and so does the newest.
    #[test]
    fn a_full_pool_lets_its_oldest_go_and_nobody_who_proved_who_they_are() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let connections = Arc::new(LiveConnections::default());
        let dial = || {
            let peer = std::net::TcpStream::connect(endpoint).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let registration = connections
                .register(&accepted, std::time::Duration::from_secs(60))
                .unwrap();
            (peer, registration)
        };
        let (mut phone, proved) = dial();
        assert!(proved.prove_phone("device-1"));
        let mut strangers: Vec<_> = (0..places::PHONES.unproved + 2).map(|_| dial()).collect();

        let ended = |peer: &mut std::net::TcpStream| {
            peer.set_read_timeout(Some(std::time::Duration::from_millis(200)))
                .unwrap();
            matches!(peer.read(&mut [0]), Ok(0))
        };
        assert!(!ended(&mut phone));
        let gone: Vec<_> = strangers.iter_mut().map(|(peer, _)| ended(peer)).collect();
        assert!(gone[0] && gone[1], "{gone:?}");
        assert!(!gone[2..].contains(&true), "{gone:?}");
        // One that was let go proves nothing any more.
        assert!(!strangers[0].1.prove_phone("device-2"));
    }

    /// The list is read again once a phone has its place: one that left it meanwhile
    /// keeps none.
    #[test]
    fn a_phone_removed_before_its_connection_has_a_place_gets_none() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        for label in ["removed", "stays"] {
            registry.register(label.into()).unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let connections = Arc::new(LiveConnections::default());
        let dial = || {
            let peer = std::net::TcpStream::connect(endpoint).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let registration = connections
                .register(&accepted, std::time::Duration::from_secs(60))
                .unwrap();
            (peer, registration)
        };
        // Both tokens are checked against the list as it is now.
        let checked = registry.snapshot().unwrap().devices;
        let ((_removed, of_removed), (_stays, of_stays)) = (dial(), dial());

        assert!(registry.revoke(&checked[0].device_id).unwrap().is_some());
        connections.close_device(&checked[0].device_id);

        assert!(!takes_a_phones_place(&of_removed, &registry, &checked[0]));
        assert!(takes_a_phones_place(&of_stays, &registry, &checked[1]));
    }

    /// The same over a real connection, which waits for its place while its phone is
    /// removed. A hub slower than that reads the list without it, and answers neither.
    #[test]
    fn a_phone_removed_while_it_connects_hears_nothing() {
        let hub = crate::test_hub::TestHub::start(|services| services);
        let mut phone = hub.connect();
        let connections = hub.connections();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while connections.len() == 0 {
            assert!(std::time::Instant::now() < until, "never accepted");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let places = connections.entries.lock().unwrap();
        let hello = hello::encode_phone_hello_for(hub.token(), HubRequest::Catalog).unwrap();
        // The hub answers the handshake, and then nothing while it waits.
        phone.write_all(&hello).unwrap();
        phone.flush().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        hub.remove_phone();
        drop(places);

        assert!(hello::read_ack(&mut phone).is_err(), "it was answered");
    }

    /// What a phone asked for is wanted while its connection is there: not once its
    /// phone is removed, nor by work that outlives the connection.
    #[test]
    fn what_was_asked_is_wanted_as_long_as_its_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let connections = Arc::new(LiveConnections::default());
        let dial = |device: &str| {
            let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let registration = connections
                .register(&accepted, std::time::Duration::from_secs(60))
                .unwrap();
            assert!(registration.prove_phone(device));
            (peer, registration)
        };
        let ((_one, removed), (_two, left)) = (dial("device-1"), dial("device-2"));
        let (of_removed, of_left) = (removed.permission(), left.permission());
        assert!(of_removed.holds() && of_left.holds());

        connections.close_device("device-1");
        assert!(!of_removed.holds());
        // It never counts again, also once its thread has gone.
        drop(removed);
        assert!(!of_removed.holds() && of_left.holds());
        drop(left);
        assert!(!of_left.holds());

        // Nor once the hub is turned off.
        let (_three, stays) = dial("device-3");
        let of_stays = stays.permission();
        assert!(of_stays.holds());
        connections.close_all();
        assert!(!of_stays.holds());
    }

    /// What a connection has open elsewhere is let go without the list's lock: the
    /// thread that ends it may be asking whether a connection is still there.
    #[test]
    fn a_connection_that_ends_lets_go_without_the_lists_lock() {
        struct AsksAsItGoes(PhonePermission, std::sync::mpsc::Sender<bool>);
        impl Drop for AsksAsItGoes {
            fn drop(&mut self) {
                let (asked, (answers, answer)) = (self.0.clone(), std::sync::mpsc::channel());
                std::thread::spawn(move || answers.send(asked.holds()));
                let answer = answer.recv_timeout(std::time::Duration::from_secs(5));
                self.1.send(answer.is_ok()).unwrap();
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let connections = Arc::new(LiveConnections::default());
        let dial = || {
            let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let minute = std::time::Duration::from_secs(60);
            (peer, connections.register(&accepted, minute).unwrap())
        };
        let ((_one, ends), (_two, other)) = (dial(), dial());
        let (answered, was_answered) = std::sync::mpsc::channel();
        let held = AsksAsItGoes(other.permission(), answered);
        ends.ends_with(move || {
            let _ = &held;
        });
        drop(ends);
        assert!(was_answered.recv().unwrap(), "it waited for the list");
    }

    /// A watch sleeps where its socket can't wake it. It is woken as its phone is
    /// removed and as the hub closes all connections, also when it begins to
    /// wait only then. Another phone's goes on.
    #[test]
    fn a_watch_is_woken_whenever_the_hub_ends_its_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let connections = Arc::new(LiveConnections::default());
        let dial = |device: &str| {
            let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let minute = std::time::Duration::from_secs(60);
            let registration = connections.register(&accepted, minute).unwrap();
            assert!(registration.prove_phone(device));
            (peer, registration)
        };
        let woken = || {
            let times = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&times);
            let wake: Ender = Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            });
            (times, wake)
        };
        let ((_one, removed), (_two, left)) = (dial("device-1"), dial("device-2"));
        let ((of_removed, wake), (of_left, wake_left)) = (woken(), woken());
        removed.wakes_with(wake);
        left.wakes_with(wake_left);

        connections.close_device("device-1");
        assert_eq!(of_removed.load(Ordering::SeqCst), 1);
        assert_eq!(of_left.load(Ordering::SeqCst), 0);
        let (again, wake) = woken();
        removed.wakes_with(wake);
        assert_eq!(again.load(Ordering::SeqCst), 1);

        let (_three, late) = dial("device-3");
        connections.close_all();
        assert_eq!(of_left.load(Ordering::SeqCst), 1);
        let (of_late, wake) = woken();
        late.wakes_with(wake);
        assert_eq!(of_late.load(Ordering::SeqCst), 1);
    }

    /// The connections of a team link, without the link.
    struct TeamLink {
        listener: TcpListener,
        connections: Arc<LiveConnections>,
    }

    const MINUTE: std::time::Duration = std::time::Duration::from_secs(60);

    impl TeamLink {
        fn new() -> Self {
            Self {
                listener: TcpListener::bind("127.0.0.1:0").unwrap(),
                connections: Arc::new(LiveConnections::new(places::TEAM)),
            }
        }

        /// Both ends of a connection, and the hub's hold on it.
        fn dial(
            &self,
        ) -> (
            std::net::TcpStream,
            std::net::TcpStream,
            ConnectionRegistration,
        ) {
            let address = self.listener.local_addr().unwrap();
            let peer = std::net::TcpStream::connect(address).unwrap();
            peer.set_read_timeout(Some(MINUTE / 2)).unwrap();
            let (accepted, _) = self.listener.accept().unwrap();
            let registration = self.connections.register(&accepted, MINUTE).unwrap();
            (peer, accepted, registration)
        }

        /// A watch of this device, with two organizations hosted, if it has a place.
        fn watch(&self, organization: &str, device: usize) -> Option<ConnectionRegistration> {
            let (_, _, registration) = self.dial();
            let holder = member(organization, device);
            registration
                .prove_watch(holder, 2, MINUTE)
                .then_some(registration)
        }
    }

    fn member(organization: &str, device: usize) -> Holder {
        let device = format!("mdev-{device}");
        Holder::team(places::TeamPlace::Member, organization, &device)
    }

    /// A gate may keep a watch waiting, and a client may ping on. Neither keeps what a
    /// removed device has open for longer than it takes to say why.
    #[test]
    fn nothing_prolongs_what_a_removed_device_has_open() {
        let link = TeamLink::new();
        link.connections.enforce_deadlines().unwrap();
        let mut open = [link.dial(), link.dial()];
        let [(_, _, watch), (_, _, call)] = &open;
        assert!(watch.prove_watch(member("org-1", 1), 1, MINUTE));
        assert!(call.prove_team(member("org-1", 1), 1, MINUTE));
        assert!(!watch.is_ending());

        let grace = std::time::Duration::from_secs(3);
        let removed = std::time::Instant::now();
        link.connections.end_team_device("org-1", "mdev-1", grace);
        assert!(watch.is_ending());
        for (_, accepted, held) in &open {
            held.allow(MINUTE);
            std::io::Write::write_all(&mut &*accepted, b"!").unwrap();
        }
        for (peer, _, _) in &mut open {
            let mut heard = Vec::new();
            peer.read_to_end(&mut heard).unwrap();
            assert_eq!(heard, b"!");
            assert!(removed.elapsed() >= grace);
        }
        link.connections.close_all();
    }

    /// The gate let its hello in and the removal came before it had a place.
    #[test]
    fn a_hello_from_before_the_removal_gets_no_more_than_the_last_words() {
        let link = TeamLink::new();
        link.connections.enforce_deadlines().unwrap();
        let mut late = [link.dial(), link.dial()];
        let others = [link.dial(), link.dial(), link.dial()];
        let grace = std::time::Duration::from_millis(200);
        link.connections.end_team_device("org-1", "mdev-1", grace);
        // Judging a hello may take longer than the last words.
        std::thread::sleep(grace * 2);

        let [(_, _, watch), (_, _, call)] = &late;
        assert!(watch.prove_watch(member("org-1", 1), 2, MINUTE));
        assert!(call.prove_team(member("org-1", 1), 2, MINUTE));
        assert!(watch.is_ending() && call.is_ending());
        for (peer, _, held) in &mut late {
            held.allow(MINUTE);
            assert!(matches!(peer.read(&mut [0]), Ok(0)), "it was not cut");
        }

        let removed = Holder::team(places::TeamPlace::Removed, "org-1", "mdev-1");
        let holders = [member("org-1", 2), member("org-2", 1), removed];
        for ((_, _, held), holder) in others.iter().zip(holders) {
            assert!(held.prove_team(holder.clone(), 2, MINUTE));
            assert!(!held.is_ending(), "{holder:?}");
        }
        // Nor does a later removal end who is there to be told of it.
        link.connections.end_team_device("org-1", "mdev-1", grace);
        assert!(!others[2].2.is_ending());
        link.connections.close_all();
    }

    /// Whoever watches again has the older one's place, and so has the next member
    /// when one is removed, while the thread of the one that ends is still there. That
    /// goes for a few. Otherwise some devices that come back again and again would use
    /// up the threads, and nobody else would be served.
    #[test]
    fn a_few_that_are_ending_give_their_places_up_and_no_more() {
        let link = TeamLink::new();
        let mut held: Vec<_> = (0..28)
            .filter_map(|device| link.watch("org-1", device))
            .collect();
        assert_eq!(held.len(), 28);
        assert!(link.watch("org-1", 99).is_none());

        for device in 0..places::LEAVING - 1 {
            held.push(link.watch("org-1", device).expect("the older one's place"));
        }
        link.connections.end_team_device("org-1", "mdev-10", MINUTE);
        held.push(link.watch("org-1", 99).expect("the removed one's place"));
        // With no more of them it has to wait, and what it waits for is ending.
        assert!(link.watch("org-1", 20).is_none());
        assert!(held[20].is_ending(), "a dead watch keeps its place");
        let threads = link.connections.entries.lock().unwrap().len();
        assert_eq!(threads, 28 + places::LEAVING);
        let elsewhere = link.watch("org-2", 1);
        assert!(
            elsewhere.is_some(),
            "another organization's place was taken"
        );

        // The first that ended has ended now.
        drop(held.remove(0));
        assert!(link.watch("org-1", 20).is_some());
    }

    /// The few are the members'. Whoever holds a link could use them up otherwise.
    #[test]
    fn whoever_stands_aside_keeps_the_place_until_the_connection_has_ended() {
        let link = TeamLink::new();
        let waiting = |device: usize| {
            let (_, _, registration) = link.dial();
            let place = places::TeamPlace::Waiting;
            let holder = Holder::team(place, "org-1", &format!("wait-{device}"));
            registration
                .prove_team(holder, 2, MINUTE)
                .then_some(registration)
        };
        let mut held: Vec<_> = (0..4).filter_map(waiting).collect();
        for device in 0..4 {
            let device = format!("wait-{device}");
            link.connections.end_team_device("org-1", &device, MINUTE);
        }
        assert!(held.len() == 4 && held.iter().all(ConnectionRegistration::is_ending));
        assert!(waiting(4).is_none());
        drop(held.remove(0));
        assert!(waiting(4).is_some());
    }

    /// A connection that made room for others while the gate judged it is gone. It
    /// must not take the device's good watch with it.
    #[test]
    fn a_watch_that_was_let_go_meanwhile_ends_no_older_one() {
        let link = TeamLink::new();
        let older = link.watch("org-1", 1).expect("a watch");
        let (_peer, _accepted, newer) = link.dial();
        let _strangers: Vec<_> = (0..places::TEAM.unproved).map(|_| link.dial()).collect();
        assert!(!newer.prove_watch(member("org-1", 1), 1, MINUTE));
        assert!(!older.is_ending());
    }

    #[test]
    fn revoking_one_device_closes_only_that_devices_connections() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let connections = Arc::new(LiveConnections::default());

        let mut peer_a = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_a, _) = listener.accept().unwrap();
        let registration_a = connections
            .register(&accepted_a, std::time::Duration::from_secs(30))
            .unwrap();
        assert!(registration_a.prove_phone("device-a"));

        let mut peer_b = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_b, _) = listener.accept().unwrap();
        let registration_b = connections
            .register(&accepted_b, std::time::Duration::from_secs(30))
            .unwrap();
        assert!(registration_b.prove_phone("device-b"));

        connections.close_device("device-a");

        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_millis(100)))
            .unwrap();
        let mut byte = [0_u8; 1];
        assert!(is_closed(&peer_a.read(&mut byte)));
        assert!(!is_closed(&peer_b.read(&mut byte)));
    }

    /// 두 리스너가 같은 인증서로 다른 포트를 듣고 있으면 페어링 QR 이 어느 쪽을
    /// 가리키는지 알 수 없다.
    #[test]
    fn starting_twice_replaces_rather_than_stacking() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let server = HubServer::default();

        let first = server
            .start(
                "127.0.0.1",
                0,
                &certificate,
                registry.clone(),
                empty_catalog(),
            )
            .unwrap();
        let second = server
            .start("127.0.0.1", 0, &certificate, registry, empty_catalog())
            .unwrap();

        assert_ne!(first.port, second.port);
        // 상태는 하나만 말한다.
        assert_eq!(server.status().port, second.port);
        server.stop();
    }

    #[test]
    fn a_port_already_taken_is_reported_rather_than_swallowed() {
        let _network = network_test_guard();
        let root = tempfile::tempdir().unwrap();
        let certificate = crate::identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let server = HubServer::default();

        let error = server
            .start("127.0.0.1", port, &certificate, registry, empty_catalog())
            .expect_err("이미 쓰는 포트는 실패해야 한다");

        assert!(error.contains(&port.to_string()), "{error}");
    }
}
