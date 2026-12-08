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
use super::catalog::{self, HUB_CATALOG_VERSION, HubCatalog, HubCatalogEntry, UnreachableBox};
use super::conversation;
use super::devices::DeviceRegistry;
use super::file_diff;
use super::git_status;
use super::host::{ChatAgents, LocalBox, RemoteBoxes, RemoteGateway, UnplacedAgents};
use super::identity::HubCertificate;
use super::layout::{ChatAgent, SidebarLayout};
use super::listener;
use super::seats::{self, SessionKey};
use super::session_account;
use super::start_agent;
use super::terminal_width::TerminalWidths;
use hmux_client::{SessionDescriptor, SessionLifecycle};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// 동시에 받는 연결의 상한.
///
/// 폰 몇 대를 상정한 값이지 성능 손잡이가 아니다. 넘는 연결은 받자마자 닫히므로
/// 이 값이 낮아서 생기는 최악은 사람이 다시 누르는 것이다.
const MAX_CONNECTIONS: usize = 8;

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
const CONNECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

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
    pub files: Option<&'a super::session_file::SessionFileSink>,
    /// The side that reads and switches a session's provider account.
    pub accounts: Option<&'a session_account::SessionAccountSink>,
    /// The side that changes a setting of the desktop's Agent.
    pub agent_settings: Option<&'a agent_setting::AgentSettingSink>,
    /// The side that reads an agent's conversation and types a prompt into it.
    pub conversations: Option<&'a dyn conversation::ConversationSink>,
    /// The side that reads and drives a chat-owned agent's conversation.
    pub agent_chats: Option<&'a dyn super::agent_chat::AgentChatSink>,
    pub terminal_widths: Option<&'a Arc<TerminalWidths>>,
    /// The home a phone browses and launches agents in. None opens no folder.
    pub home: Option<&'a std::path::Path>,
    /// Where a phone's push subscription is registered. None: this computer
    /// has no push service.
    pub push: Option<&'a super::push::PushService>,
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
}

#[derive(Clone)]
pub struct HubServices {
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
    pub(crate) files: Option<Arc<super::session_file::SessionFileSink>>,
    /// The side that reads and switches a session's provider account.
    pub(crate) accounts: Option<Arc<session_account::SessionAccountSink>>,
    /// The side that changes a setting of the desktop's Agent.
    pub(crate) agent_settings: Option<Arc<agent_setting::AgentSettingSink>>,
    /// The side that reads an agent's conversation and types a prompt into it.
    pub(crate) conversations: Option<Arc<dyn conversation::ConversationSink>>,
    /// The side that reads and drives a chat-owned agent's conversation.
    pub(crate) agent_chats: Option<Arc<dyn super::agent_chat::AgentChatSink>>,
    pub(crate) terminal_widths: Option<Arc<TerminalWidths>>,
    /// The home a phone browses and launches agents in.
    pub(crate) home: Option<PathBuf>,
    /// Where a phone's push subscription is registered.
    pub(crate) push: Option<Arc<super::push::PushService>>,
}

impl HubServices {
    pub fn observing_terminal_widths(mut self, widths: Arc<TerminalWidths>) -> Self {
        self.terminal_widths = Some(widths);
        self
    }

    pub fn receiving_files(mut self, files: Arc<super::session_file::SessionFileSink>) -> Self {
        self.files = Some(files);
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
            files: None,
            accounts: None,
            agent_settings: None,
            conversations: None,
            agent_chats: None,
            terminal_widths: None,
            home: None,
            push: None,
        }
    }

    pub fn with_gateway(source: Arc<dyn CatalogSource>, gateway: GatewayProcess) -> Self {
        Self {
            gateway: Some(gateway),
            ..Self::catalog_only(source)
        }
    }

    /// What one connection reaches, borrowed for as long as it is served.
    pub(super) fn served(&self) -> ServedHub<'_> {
        ServedHub {
            source: self.source.as_ref(),
            gateway: self.gateway.as_ref(),
            statuses: self.statuses.as_deref(),
            launches: self.launches.as_deref(),
            launch: self.launch.as_deref(),
            diffs: self.diffs.as_deref(),
            files: self.files.as_deref(),
            accounts: self.accounts.as_deref(),
            agent_settings: self.agent_settings.as_deref(),
            conversations: self.conversations.as_deref(),
            agent_chats: self.agent_chats.as_deref(),
            terminal_widths: self.terminal_widths.as_ref(),
            home: self.home.as_deref(),
            push: self.push.as_deref(),
        }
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
    /// source control, patches, launches, accounts, settings and staged
    /// files. `offer` is the launch offer that screen published. A kind no
    /// screen answers is answered by the hub itself, at once
    /// (`screen_link::hub::ScreenSink`).
    #[must_use]
    pub fn asking_screen(
        self,
        link: &Arc<super::screen_link::hub::HubLink>,
        offer: Arc<start_agent::LaunchOfferState>,
    ) -> Self {
        use super::screen_link::hub::ScreenSink;
        let link = || Arc::clone(link);
        self.reporting_status(Arc::new(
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
        .receiving_files(Arc::new(ScreenSink::<
            dure_hub_protocol::session_file::SessionFileResult,
        >::new(link())))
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
///    받아 슬롯을 무한히 잡는다. 상한이 8 이므로 그런 연결 여덟 개면 정작 폰이
///    못 붙고, 화면은 "켜져 있습니다" 라고 말한다.
#[derive(Default)]
pub(super) struct LiveConnections {
    entries: Mutex<Vec<LiveConnection>>,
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
}

struct LiveConnection {
    id: usize,
    /// `shutdown` 만 부르는 복제본. 읽고 쓰는 것은 연결 스레드가 가진 쪽이다.
    handle: std::net::TcpStream,
    /// 이 시각까지 인증을 마치지 못하면 닫는다.
    deadline: std::time::Instant,
    /// 인증을 마쳤다. 마감은 여기까지만 적용된다 — 붙은 뒤에는 조용한 것이
    /// 정상이고(터미널은 사용자가 타이핑할 때만 말한다), 그때부터 시간으로
    /// 끊으면 보고만 있는 폰이 끊긴다.
    authenticated: Arc<AtomicBool>,
    device_id: Arc<Mutex<Option<String>>>,
}

struct ConnectionRegistration {
    id: usize,
    authenticated: Arc<AtomicBool>,
    device_id: Arc<Mutex<Option<String>>>,
}

impl LiveConnections {
    /// 등록하고, 연결 스레드가 인증을 알릴 깃발과 지울 때 쓸 id 를 돌려준다.
    ///
    /// `try_clone` 이 실패하면 등록하지 않고 `None` 을 돌려준다. 그 연결은
    /// 끄기로도 마감으로도 닫히지 않으므로, 호출자는 서빙하지 않고 버려야 한다 —
    /// 닫을 수 없는 연결을 받아 두는 것은 상한만 먹고 아무도 못 끊는 슬롯을
    /// 만드는 일이다.
    fn register(
        &self,
        stream: &std::net::TcpStream,
        budget: std::time::Duration,
    ) -> Option<ConnectionRegistration> {
        let handle = stream.try_clone().ok()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let authenticated = Arc::new(AtomicBool::new(false));
        let device_id = Arc::new(Mutex::new(None));
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        // 잠금 *안에서* 본다. 밖에서 보면 `close_all` 이 그 사이에 지나갈 수 있고,
        // 그것이 막으려는 경합 그 자체다.
        entries.push(LiveConnection {
            id,
            handle,
            deadline: std::time::Instant::now() + budget,
            authenticated: Arc::clone(&authenticated),
            device_id: Arc::clone(&device_id),
        });
        self.changed.notify_all();
        Some(ConnectionRegistration {
            id,
            authenticated,
            device_id,
        })
    }

    /// 지금 등록된 연결 수. 시험이 "받아졌다" 를 고정 시간 대신 이것으로 기다린다.
    ///
    /// 제품 경로에는 세는 쪽이 없다 — 상한은 `live` 카운터가 지키고, 이 등록부는
    /// 닫기 위한 것이다. 그래서 시험 전용으로 못박는다.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    pub(super) fn forget(&self, id: usize) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.retain(|entry| entry.id != id);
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
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // 잠금을 쥔 채로 세운다. 그래야 이 뒤에 도착한 `register` 는 잠금을
        // 기다렸다가 깃발을 보고 물러난다.
        self.closed.store(true, Ordering::Release);
        for entry in entries.iter() {
            let _ = entry.handle.shutdown(std::net::Shutdown::Both);
        }
        self.changed.notify_all();
    }

    pub(super) fn close_device(&self, device_id: &str) {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for entry in entries.iter() {
            let matches = entry
                .device_id
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_deref()
                == Some(device_id);
            if matches {
                let _ = entry.handle.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

/// Close each connection in `entries` that is past its deadline without
/// having authenticated, and answer when the next pending one expires.
fn close_expired_in(
    entries: &[LiveConnection],
    now: std::time::Instant,
) -> Option<std::time::Instant> {
    let mut next = None::<std::time::Instant>;
    for entry in entries {
        if entry.authenticated.load(Ordering::Acquire) {
            continue;
        }
        if now < entry.deadline {
            next = Some(next.map_or(entry.deadline, |next| next.min(entry.deadline)));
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
    ) -> Result<RemoteGateway, String> {
        Err("this hub reaches no remote box".to_string())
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
}

/// How long a list waits for the chat agents' records.
const CHAT_LIST_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a list waits for the host to name the agents no seat names.
const UNPLACED_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

impl LocalSessions {
    /// Seat this box's running agents that `layout` does not (`seats.rs`).
    /// A layout no screen published stays unpublished: the phone keeps the
    /// one it remembers rather than a layout of these seats alone.
    fn seat_unplaced(
        &self,
        layout: &mut SidebarLayout,
        sessions: &[SessionDescriptor],
        chats: &[ChatAgent],
    ) {
        if !layout.is_published() {
            return;
        }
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
            return;
        }
        seats::seat(
            layout,
            self.unplaced.find(&sessions, &chats, UNPLACED_BUDGET),
        );
    }
}

impl CatalogSource for LocalSessions {
    fn catalog(&self) -> HubCatalog {
        let mut layout = self.layout.get();
        // Chat-owned agents live on the backend, not in Hmux: a census that
        // fails does not take their rows away.
        let chats = self.chats.list(&layout, CHAT_LIST_BUDGET);
        let remote_hosts = layout.remote_hosts.clone();
        std::thread::scope(|scope| {
            let remote = remote_hosts
                .iter()
                .map(|host| (host, scope.spawn(move || self.remotes.catalog(host))))
                .collect::<Vec<_>>();
            let census = self.local.census(std::time::Duration::from_millis(1_500));
            self.seat_unplaced(
                &mut layout,
                census.as_deref().unwrap_or_default(),
                &chats.agents,
            );
            let mut catalog = HubCatalog {
                chat_sessions: layout.chat_sessions(chats.agents, &self.box_id, &self.box_label),
                hub_catalog_version: HUB_CATALOG_VERSION,
                layout: layout.to_catalog_layout(),
                push_registration: None,
                sessions: Vec::new(),
                unreachable: Vec::new(),
            };
            match census {
                Ok(sessions) => {
                    catalog.sessions = sessions
                        .iter()
                        .map(|descriptor| {
                            let mut entry =
                                catalog::entry_from(descriptor, &self.box_id, &self.box_label);
                            layout.present(&mut entry);
                            entry
                        })
                        .collect::<Vec<HubCatalogEntry>>()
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
            for (host, task) in remote {
                match task.join() {
                    Ok(Ok(mut rows)) => {
                        rows.iter_mut().for_each(|row| layout.present(row));
                        catalog.sessions.extend(rows);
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
    ) -> Result<RemoteGateway, String> {
        self.remotes.gateway(host, writable)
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
                if live.load(Ordering::Acquire) >= MAX_CONNECTIONS {
                    drop(stream);
                    continue;
                }
                // 닫을 손잡이를 못 얻으면 서빙하지 않는다. 그런 연결은 끄기로도
                // 마감으로도 닫히지 않아서, 받아 두면 아무도 못 끊는 슬롯이 된다.
                let Some(registration) = connections.register(&stream, pre_auth_budget) else {
                    drop(stream);
                    continue;
                };
                live.fetch_add(1, Ordering::AcqRel);
                let config = config.clone();
                let registry = registry.clone();
                let services = services.clone();
                let live = live.clone();
                let connections = Arc::clone(&connections);
                std::thread::spawn(move || {
                    serve_one(
                        stream,
                        config,
                        registry.as_ref(),
                        services.served(),
                        &registration.authenticated,
                        Some(registration.device_id.as_ref()),
                    );
                    connections.forget(registration.id);
                    live.fetch_sub(1, Ordering::AcqRel);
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

/// Serve one phone on a connection this hub already holds, closing it unless
/// it authenticates within `pre_auth_budget` of now: the budget counts from
/// here, not from the phone's first byte.
pub(super) fn serve_tracked_paired_connection(
    stream: std::net::TcpStream,
    config: Arc<rustls::ServerConfig>,
    registry: &DeviceRegistry,
    hub: ServedHub<'_>,
    connections: &Arc<LiveConnections>,
    pre_auth_budget: std::time::Duration,
) {
    let Some(registration) = connections.register(&stream, pre_auth_budget) else {
        return;
    };
    serve_one(
        stream,
        config,
        registry,
        hub,
        &registration.authenticated,
        Some(registration.device_id.as_ref()),
    );
    connections.forget(registration.id);
}

fn serve_one(
    stream: std::net::TcpStream,
    config: Arc<rustls::ServerConfig>,
    registry: &DeviceRegistry,
    hub: ServedHub<'_>,
    authenticated: &AtomicBool,
    device_id: Option<&Mutex<Option<String>>>,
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

    // 연결마다 목록을 다시 읽는다. 켤 때 찍은 스냅샷을 들고 있으면 취소가 앱을
    // 다시 켤 때까지 반영되지 않는다 — `devices` 모듈 주석 참조.
    let devices = match registry.load() {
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

    let Ok(mut tls) = listener::accept_tls(stream, config) else {
        return;
    };
    let hello = match listener::read_hello(&mut tls, &devices) {
        Ok(hello) => hello,
        // 이유를 돌려주지 않는다 — 붙어 보는 것만으로 어떤 기기가 등록돼 있는지
        // 알 수 있게 되는 것을 막는다(`listener` 모듈 주석).
        Err(_) => return,
    };
    if let Some(slot) = device_id {
        *slot.lock().unwrap_or_else(|error| error.into_inner()) =
            Some(hello.device.device_id.clone());
    }
    // 마감에서 벗어나는 지점. 여기까지 왔다는 것은 등록된 기기가 토큰을
    // 증명했다는 뜻이고, 그 뒤로 조용한 것은 정상이다 — 터미널은 사용자가
    // 타이핑할 때만 말한다.
    authenticated.store(true, Ordering::Release);
    if listener::write_ack(&mut tls, hello.device).is_err() {
        return;
    }

    super::dispatch::serve(tls, registry, hello.device, hello.request, &hub);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::ListedChats;
    use crate::layout::{ChatAgent, LayoutState, SidebarLayout};
    use std::io::Read as _;

    static HUB_TEST_NETWORK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct FixedCatalog(HubCatalog);

    impl CatalogSource for FixedCatalog {
        fn catalog(&self) -> HubCatalog {
            self.0.clone()
        }
    }

    fn empty_catalog() -> Arc<dyn CatalogSource> {
        Arc::new(FixedCatalog(HubCatalog {
            chat_sessions: Vec::new(),
            hub_catalog_version: HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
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

    fn chat(agent_id: &str, name: Option<&str>) -> ChatAgent {
        ChatAgent {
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
            remotes: Arc::new(crate::host::NoRemoteBoxes),
            unplaced: Arc::new(crate::host::NoUnplacedAgents),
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
            ],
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
            remotes: Arc::new(crate::host::NoRemoteBoxes),
            unplaced: census.clone(),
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

    /// With no layout a screen published, the host is not asked and no
    /// layout is sent: a phone keeps the sidebar it remembers.
    #[test]
    fn with_no_published_layout_the_host_is_not_asked() {
        let (census, catalog) = census_of(SidebarLayout::default());
        assert!(census.asked.lock().unwrap().is_empty());
        assert_eq!(catalog.layout, None);
        assert_eq!(catalog.sessions.len(), 3);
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
        let connections = LiveConnections::default();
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
        let connections = LiveConnections::default();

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
        let connections = LiveConnections::default();

        let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).expect("붙는다");
        let (accepted, _) = listener.accept().expect("받는다");
        let registration = connections
            .register(&accepted, std::time::Duration::from_millis(1))
            .expect("등록된다");
        registration.authenticated.store(true, Ordering::Release);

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
        registration.authenticated.store(true, Ordering::Release);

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

    #[test]
    fn revoking_one_device_closes_only_that_devices_connections() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let connections = LiveConnections::default();

        let mut peer_a = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_a, _) = listener.accept().unwrap();
        let registration_a = connections
            .register(&accepted_a, std::time::Duration::from_secs(30))
            .unwrap();
        *registration_a.device_id.lock().unwrap() = Some("device-a".to_string());

        let mut peer_b = std::net::TcpStream::connect(endpoint).unwrap();
        let (accepted_b, _) = listener.accept().unwrap();
        let registration_b = connections
            .register(&accepted_b, std::time::Duration::from_secs(30))
            .unwrap();
        *registration_b.device_id.lock().unwrap() = Some("device-b".to_string());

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
