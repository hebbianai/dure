//! 사이드바가 만든 묶음을, 폰이 같은 모양으로 그릴 수 있게 들고 있는 자리.
//!
//! # 왜 이것이 hmux 에서 오지 않나
//!
//! 데스크탑("Workspace", "Onchain", "Artrooms")은 **사용자가 앱에서 만든 것**이다.
//! hmux 는 그런 것을 모르고, 알아서도 안 된다 — IDE 의 표현 상태는 `src/` 의 store
//! 에만 산다는 것이 이 저장소의 불변식이다(AGENTS.md). 그래서 카탈로그를 만드는
//! Rust 쪽에는 그 정보가 없었고, 폰은 세션을 상자 이름으로밖에 묶을 수 없었다.
//!
//! 그 구조는 웹뷰의 localStorage 안에 있으므로 Rust 가 읽을 방법도 없다. 그래서
//! **화면이 내려보낸다.** 그것이 이 모듈이다.
//!
//! 이것이 불변식을 어기지 않는 이유: 여기 실리는 값은 hmux 프로토콜이 아니라 **이
//! 앱의 허브 프로토콜**로 나간다. 그 프로토콜은 이미 `box_label` 같은 앱 수준의
//! 값을 나르고 있고, 폰은 hmux 의 클라이언트가 아니라 **이 앱의 클라이언트**다.
//!
//! # 왜 폰이 이것을 저장하는가
//!
//! 노트북이 꺼지면 허브에 닿을 수 없고, 그러면 이 구조도 못 받는다. 그런데 폰이
//! 붙을 수 있는 세션이 그때도 남아 있다 — SSH 로 등록한 서버의 세션은 노트북을
//! 거치지 않는다. 구조를 폰이 캐시해 두면 노트북이 꺼진 동안에도 목록이 사용자가
//! 만든 모양 그대로 서 있고, 닿지 못하는 줄만 비활성이 된다.
//!
//! # 분류가 없는 세션은 나가지 않는다
//!
//! 사이드바에 없는 세션은 이 표에도 없다. 폰은 그런 세션을 **그리지 않는다** —
//! 소유자 결정이다. 억지로 "분류 없음" 묶음을 만들면 사용자가 정리한 적 없는
//! 것들이 화면 아래에 쌓이고, 그건 사이드바를 정리한 사람이 보려던 화면이 아니다.

use super::host::{ChatAgents, ListedChats};
use dure_hub_protocol::agent_chat::HubChatSession;
use dure_hub_protocol::catalog::{
    CatalogLayout, HubBox, MOST_BOXES, SessionPlacement as WirePlacement, SessionPresentation,
    readable_boxes,
};
use dure_hub_protocol::offer::HostMachine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

/// 사이드바 한 줄이 속한 자리.
///
/// 세션 id 로 키를 잡는다. 그 값이 허브 카탈로그와 폰의 SSH 인구조사 **양쪽에서
/// 같은 세션을 가리키는 유일한 값**이라, 폰이 두 목록을 이어 붙일 수 있는 근거가
/// 된다.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SessionPlacement {
    /// 사용자가 만든 최상위 묶음의 이름. 사이드바의 "Workspace" 같은 것.
    pub desktop: String,
    /// 그 안의 저장소/프로젝트 이름. 사이드바의 "agent-ide" 같은 것.
    pub project: String,
    pub title: String,
    /// 화면에서의 순서. 사이드바가 보이는 순서 그대로 폰에 서게 한다.
    pub order: u32,
    /// 이 세션이 올라앉은 git 브랜치. 프론트가 모르면 실어 보내지 않는다.
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub presentation: Option<dure_hub_protocol::catalog::SessionPresentation>,
}

/// A remote box the sidebar shows: the id a phone keeps its rows under, the
/// name it lists it by, and how the screen reaches it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RemoteHost {
    pub id: String,
    pub name: String,
    /// None wherever the screen is not: the layout a hub the backend hosts is
    /// told names each box by its id and name only, and the hub asks the
    /// screen to reach it
    /// ([`Attachment::publish_layout`](crate::screen_link::screen::Attachment::publish_layout)).
    /// What such a hub may know of it is beside the layout
    /// ([`BoxAccess`](crate::box_access::BoxAccess)).
    /// Without a screen it can still name the box as out of reach
    /// ([`SidebarLayout::kept`]).
    #[serde(flatten)]
    pub ssh: Option<SshAccess>,
}

/// How the screen reaches a remote box over SSH. The secret itself stays in
/// the screen's keychain; `secret_id` only names it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SshAccess {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: String,
    pub secret_id: Option<String>,
    pub key_path: Option<String>,
    /// The SSH config alias whose route reaches the Host, when it came from one.
    pub ssh_config_alias: Option<String>,
    /// The known_hosts name of the machine it led to when the Host was saved.
    pub known_hosts_name: Option<String>,
    /// How the alias reached that machine then, as an opaque digest.
    #[serde(default)]
    pub route_digest: Option<String>,
}

/// A chat-owned agent the sidebar shows (#562).
///
/// The screen names the agents its sidebar shows here. A hub hosted by the
/// backend takes only those on other backends from it, and its own from its
/// records ([`super::host::ChatAgents`]). An agent's seat in `placements` is
/// keyed by `agent_id`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ChatAgent {
    pub agent_id: String,
    /// The backend profile the agent's conversation lives on. The phone never
    /// names it; the hub routes the phone's requests by it.
    pub backend_profile_id: String,
    pub provider_id: String,
    /// The name its backend records, for an agent with no seat. The screen
    /// sends none: each agent it lists has a seat, whose title is drawn.
    #[serde(default, skip)]
    pub name: Option<String>,
    /// That it rests, by its backend's records (#3928). The screen says it in
    /// the agent's seat instead.
    #[serde(default, skip)]
    pub rest: Option<crate::watched_rows::Rest>,
    /// That somebody stopped it, by its backend's records, while nobody knows
    /// how its last turn in a cloud ended (#4607): a phone reads its
    /// conversation, and nothing is sent to it.
    #[serde(default, skip)]
    pub ended: bool,
    /// The remote box the agent runs on, by its id in `remote_hosts`, as the
    /// screen places it: where its project is (#2247). None on this
    /// computer, from a backend's own records, and from an older screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<String>,
}

/// 화면이 내려보낸 배치 전체.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct SidebarLayout {
    /// 세션 id → 그 세션이 사이드바에서 앉아 있는 자리.
    pub placements: HashMap<String, SessionPlacement>,
    /// 데스크탑이 사이드바에 선 순서. 이름만으로는 순서를 알 수 없다.
    pub desktop_order: Vec<String>,
    #[serde(default)]
    pub remote_hosts: Vec<RemoteHost>,
    /// The sidebar's chat-owned agents. Absent from an older screen.
    #[serde(default)]
    pub chat_agents: Vec<ChatAgent>,
    /// The servers with a backend, for the app alone ([`Self::name_boxes`]): the
    /// hub hears their accounts instead.
    #[serde(default, skip_serializing)]
    pub servers: Vec<ServerBox>,
    /// The account of each server the app proved one for (#2247), also of one
    /// the hub reads no sessions of. Bounded as a catalog's boxes are. It goes
    /// with the app's run, so a hub keeps none without a screen. Absent from an
    /// older screen, and an older hub ignores it.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "readable_boxes"
    )]
    pub box_accounts: Vec<HubBox>,
}

/// A server with a backend, as the screen lists it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ServerBox {
    /// Its registered Host.
    pub box_id: String,
    /// The profile that reaches its backend.
    pub backend_profile_id: String,
    /// The display name the desktop app gives this SSH host (#2690).
    #[serde(default)]
    pub name: Option<String>,
}

impl SidebarLayout {
    /// Names the account of each server by `proved`: what the app's connection to
    /// a backend profile logged in as, and the one host key that machine proved.
    /// A server without a proof is named none.
    pub fn name_boxes(&mut self, proved: &BTreeMap<String, HostMachine>) {
        self.box_accounts = self
            .servers
            .iter()
            .filter_map(|server| {
                let account = proved.get(&server.backend_profile_id)?;
                let mut named = HubBox::checked(server.box_id.clone(), account.clone())?;
                if let Some(name) = server.name.as_deref() {
                    named = named.with_label(name);
                }
                Some(named)
            })
            .take(MOST_BOXES)
            .collect();
    }

    /// Overlay UI observations without changing the catalog's runtime identity.
    pub fn present(&self, entry: &mut dure_hub_protocol::catalog::HubCatalogEntry) {
        if let Some(seat) = self.placements.get(&entry.session_id) {
            entry.display_title = Some(seat.title.clone());
            entry.presentation = seat.presentation.clone();
        }
    }

    /// 카탈로그에 실을 모양으로.
    ///
    /// 화면이 아직 아무것도 안 보냈으면 `None` 이다. **비어 있는 표와 다른
    /// 사실이고**, 폰이 그 둘을 같은 빈 화면으로 그리면 사용자는 자기가 정리한
    /// 것이 사라졌다고 읽는다.
    #[must_use]
    pub fn to_catalog_layout(&self) -> Option<CatalogLayout> {
        if !self.is_published() {
            return None;
        }
        Some(CatalogLayout {
            placements: self
                .placements
                .iter()
                .map(|(session, seat)| {
                    (
                        session.clone(),
                        WirePlacement {
                            desktop: seat.desktop.clone(),
                            project: seat.project.clone(),
                            order: seat.order,
                            branch: seat.branch.clone(),
                        },
                    )
                })
                .collect(),
            desktop_order: self.desktop_order.clone(),
        })
    }

    /// Whether a screen published this layout. One with no group and no
    /// seat is the one a hub starts with.
    #[must_use]
    pub fn is_published(&self) -> bool {
        !(self.placements.is_empty() && self.desktop_order.is_empty())
    }

    /// The title the sidebar shows for the Agent `agent_id`: the name a person
    /// knows it by on this computer, which may be one they gave it there
    /// (#3088). Of two seats that name it, the first by key, so every read
    /// names it the same. None where no seat names it, or its title is blank.
    #[must_use]
    pub fn agent_title(&self, agent_id: &str) -> Option<&str> {
        self.placements
            .iter()
            .filter(|(_, seat)| {
                seat.presentation
                    .as_ref()
                    .and_then(|presentation| presentation.agent_id.as_deref())
                    == Some(agent_id)
            })
            .min_by_key(|(key, _)| key.as_str())
            .map(|(_, seat)| seat.title.trim())
            .filter(|title| !title.is_empty())
    }

    /// The Agents its seats name.
    #[must_use]
    pub fn agent_ids(&self) -> Vec<String> {
        self.placements
            .values()
            .filter_map(|seat| seat.presentation.as_ref()?.agent_id.clone())
            .collect()
    }

    /// Titles the seats of the Agents in `given` by the names somebody gave
    /// them. The other seats keep their titles.
    pub fn name_agents(&mut self, given: &std::collections::HashMap<String, String>) {
        for seat in self.placements.values_mut() {
            let agent_id = seat
                .presentation
                .as_ref()
                .and_then(|presentation| presentation.agent_id.as_ref());
            if let Some(name) = agent_id.and_then(|agent_id| given.get(agent_id)) {
                seat.title.clone_from(name);
            }
        }
    }

    /// What a hub keeps of this layout once its screen is gone (#1246):
    /// every seat and the group order, each seat with only the presentation
    /// that holds without a screen ([`kept_presentation`]), each remote box
    /// by its id and name, and each chat agent by its ids, so a phone hears
    /// that a box or an agent only the screen reaches is out of reach rather
    /// than seeing it vanish. How to reach a box is never part of it: phones'
    /// catalogs are made of this.
    #[must_use]
    pub fn kept(&self) -> Self {
        Self {
            placements: self
                .placements
                .iter()
                .map(|(key, seat)| {
                    (
                        key.clone(),
                        SessionPlacement {
                            desktop: seat.desktop.clone(),
                            project: seat.project.clone(),
                            title: seat.title.clone(),
                            order: seat.order,
                            branch: seat.branch.clone(),
                            presentation: seat.presentation.as_ref().map(kept_presentation),
                        },
                    )
                })
                .collect(),
            desktop_order: self.desktop_order.clone(),
            remote_hosts: self
                .remote_hosts
                .iter()
                .map(|host| RemoteHost {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    ssh: None,
                })
                .collect(),
            chat_agents: self.chat_agents.clone(),
            servers: Vec::new(),
            box_accounts: Vec::new(),
        }
    }

    fn placed_chat_agents(&self) -> impl Iterator<Item = &ChatAgent> {
        self.chat_agents
            .iter()
            .filter(|agent| self.placements.contains_key(&agent.agent_id))
    }

    /// The chat-owned `agents` as the phone lists them on this box, each
    /// drawn by its seat if it has one.
    #[must_use]
    pub fn chat_sessions(
        &self,
        agents: Vec<ChatAgent>,
        box_id: &str,
        box_label: &str,
    ) -> Vec<HubChatSession> {
        agents
            .into_iter()
            .map(|agent| {
                let seat = self.placements.get(&agent.agent_id);
                let mut presentation = seat.and_then(|seat| seat.presentation.clone());
                if let Some(rest) = agent.rest {
                    rest.present(presentation.get_or_insert_with(SessionPresentation::default));
                }
                if agent.ended {
                    present_ended(presentation.get_or_insert_with(SessionPresentation::default));
                }
                HubChatSession {
                    display_title: seat.map(|seat| seat.title.clone()).or(agent.name),
                    presentation,
                    agent_id: agent.agent_id,
                    provider_id: agent.provider_id,
                    box_id: box_id.to_string(),
                    box_label: box_label.to_string(),
                    // `server.rs` serves `AgentChatWatchV1` for every agent
                    // it lists.
                    watch: true,
                    // Only this computer's own backend keeps the agent's read
                    // marks; the hub offers them only if it raises them
                    // (`agent_read::offer`).
                    mark_read: agent.backend_profile_id == crate::host::LOCAL_PROFILE,
                    runs_on: agent.runs_on,
                }
            })
            .collect()
    }
}

/// 지금 배치. Tauri 상태로 관리된다.
///
/// 디스크에 쓰지 않는다. 진실은 화면의 store 에 있고 그쪽이 이미 영속화한다 —
/// 여기서 한 벌 더 저장하면 두 파일이 갈리는 날이 오고, 그때 어느 쪽이 맞는지
/// 아무도 모른다. 앱이 다시 뜨면 화면이 다시 내려보낸다.
///
/// A host that outlives its screen keeps [`SidebarLayout::kept`] on its own
/// disk instead, since no screen will send it again until the app opens.
#[derive(Default)]
pub struct LayoutState {
    layout: Mutex<Current>,
}

#[derive(Default)]
struct Current {
    layout: SidebarLayout,
    /// The attached screen published it: its rows are the screen's, whole.
    /// A kept layout, or one set where no screen takes rows over, is not.
    published: bool,
    /// How many layouts a screen published here, ever.
    publishes: u64,
    /// The time the screen last published for each row its last layout
    /// dated, kept after it leaves: what the person last saw of the row.
    dated: std::collections::HashMap<String, u64>,
}

/// The rows the attached screen holds at one moment: those its published
/// layout seats. Each is the screen's, whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenRows {
    seated: std::collections::HashSet<String>,
    /// The time the screen last published for each row, kept after it left.
    dated: std::collections::HashMap<String, u64>,
    /// How many layouts a screen had published by then.
    publishes: u64,
}

impl ScreenRows {
    /// The time the screen last published for the row of `session_id`,
    /// whether it holds the row now or held it before.
    #[must_use]
    pub fn dated(&self, session_id: &str) -> Option<u64> {
        self.dated.get(session_id).copied()
    }

    /// How many layouts a screen had published here by then.
    #[must_use]
    pub fn publishes(&self) -> u64 {
        self.publishes
    }

    /// Whether a screen is attached and seats any row.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.seated.is_empty()
    }

    #[must_use]
    pub fn holds(&self, session_id: &str) -> bool {
        self.seated.contains(session_id)
    }
}

/// Whether the screen holds one row, and how many layouts a screen published
/// so far: a reader that sees that count move knows a screen may have held
/// the row in between, though it holds none now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenHold {
    pub holds: bool,
    pub publishes: u64,
    /// The time the screen last published for the row, while it holds it
    /// or after it left.
    pub activity_at: Option<u64>,
}

impl LayoutState {
    pub fn set(&self, layout: SidebarLayout) {
        if let Ok(mut current) = self.layout.lock() {
            current.layout = layout;
            current.published = false;
        }
    }

    /// The attached screen published `layout`: from now on, until a kept
    /// layout is [`set`](Self::set) again, the rows it seats are its own.
    pub fn publish(&self, layout: SidebarLayout) {
        if let Ok(mut current) = self.layout.lock() {
            current.dated = layout
                .placements
                .iter()
                .filter_map(|(key, seat)| {
                    let at = seat.presentation.as_ref()?.activity_at?;
                    Some((key.clone(), at))
                })
                .collect();
            current.layout = layout;
            current.published = true;
            current.publishes += 1;
        }
    }

    /// How the screen stands on the row of `session_id` now.
    #[must_use]
    pub fn screen_hold(&self, session_id: &str) -> ScreenHold {
        self.layout
            .lock()
            .map(|current| {
                let seat = current
                    .layout
                    .placements
                    .get(session_id)
                    .filter(|_| current.published);
                ScreenHold {
                    holds: seat.is_some(),
                    publishes: current.publishes,
                    activity_at: current.dated.get(session_id).copied(),
                }
            })
            .unwrap_or(ScreenHold {
                holds: false,
                publishes: 0,
                activity_at: None,
            })
    }

    /// The layout, with the rows the screen holds in it, read at once: a
    /// catalog presents and serves by the same moment.
    #[must_use]
    pub fn get_with_screen(&self) -> (SidebarLayout, ScreenRows) {
        self.layout
            .lock()
            .map(|current| {
                let seated = if current.published {
                    current.layout.placements.keys().cloned().collect()
                } else {
                    std::collections::HashSet::new()
                };
                (
                    current.layout.clone(),
                    ScreenRows {
                        seated,
                        dated: current.dated.clone(),
                        publishes: current.publishes,
                    },
                )
            })
            .unwrap_or_default()
    }

    #[must_use]
    pub fn get(&self) -> SidebarLayout {
        self.layout
            .lock()
            .map(|current| current.layout.clone())
            .unwrap_or_default()
    }

    /// The profile that reaches the backend of the server `box_id`, as the app
    /// that published the layout lists it. Nowhere else does a layout know.
    #[must_use]
    pub fn backend_of(&self, box_id: &str) -> Option<String> {
        let current = self.layout.lock().ok()?;
        let servers = current.layout.servers.iter();
        let server = servers.into_iter().find(|server| server.box_id == box_id)?;
        Some(server.backend_profile_id.clone())
    }

    /// What the Agent `agent_id` is called, where somebody gave it the name
    /// `given`: the title of its seat ([`SidebarLayout::agent_title`]) while a
    /// screen is attached, which hears of a name at once. A seat a screen left
    /// is as old as that screen, so `given` goes before it.
    #[must_use]
    pub fn agent_title(&self, agent_id: &str, given: Option<String>) -> Option<String> {
        let Ok(current) = self.layout.lock() else {
            return given;
        };
        let seat = || current.layout.agent_title(agent_id).map(str::to_owned);
        if current.published {
            seat().or(given)
        } else {
            given.or_else(seat)
        }
    }

    #[must_use]
    pub fn remote_host(&self, box_id: &str) -> Option<RemoteHost> {
        self.layout.lock().ok().and_then(|current| {
            current
                .layout
                .remote_hosts
                .iter()
                .find(|host| host.id == box_id)
                .cloned()
        })
    }
}

/// What the row of a [`ChatAgent::ended`] agent says: that it ended, with its
/// turn unconfirmed. Its backend's records are newer than a screen that has
/// not heard yet, so nothing that screen says of a running agent, or asks the
/// person for one, stands beside it.
fn present_ended(shown: &mut SessionPresentation) {
    shown.display_state = Some("exited".to_owned());
    shown.cloud_turn_unconfirmed = Some(true);
    shown.approval = None;
    shown.question = None;
    shown.continues_at_ms = None;
    shown.recovery_fault = None;
    shown.limit_resets_at_ms = None;
    shown.go_on_with_model = None;
    shown.model_change_waits = None;
    shown.go_on_untold = None;
    shown.resting_since_ms = None;
    shown.working_since_ms = None;
    shown.compacting_since_ms = None;
    shown.quiet_since_ms = None;
    shown.progress_unconfirmed = None;
    shown.program_report = None;
    shown.heavy_turn_wait = None;
    shown.waits_for_lead = None;
    shown.held_reason = None;
    shown.held_account = None;
    shown.signed_out = None;
    shown.turn_failure = None;
    shown.at_limit = None;
    shown.switching_account = None;
    shown.terminal_dialog = None;
    shown.resume_choice = None;
    shown.remember_resume = None;
    shown.held_prompts = None;
}

/// The part of a row's presentation that holds with no screen to observe it:
/// what the row is, where it sits and who manages it. The time a confirmed
/// turn was quiet from stays true without a screen: the phone checks it against
/// the newest message or, without a conversation, the rest and activity it lists.
/// Live observations are dropped, so no row says "working" from memory and the
/// phone offers no switch or setting that nobody can carry out. Every field
/// is named, so a new one has to be put on one side.
fn kept_presentation(presentation: &SessionPresentation) -> SessionPresentation {
    let SessionPresentation {
        pinned,
        pin_order,
        project_id,
        project_name,
        cwd,
        kind,
        host_id,
        host_label,
        provider,
        notifications_muted,
        title_given,
        agent_id,
        manager_agent_id,
        manager_session_id,
        settled_at_ms,
        stopped_at_ms,
        activity_at: _,
        display_state: _,
        detail: _,
        detail_source: _,
        git: _,
        account: _,
        provider_move: _,
        approval: _,
        question: _,
        agent_settings: _,
        continues_at_ms: _,
        turn_failure: _,
        recovery_fault: _,
        limit_resets_at_ms: _,
        go_on_with_model: _,
        model_change_waits: _,
        go_on_untold: _,
        resting_since_ms: _,
        // The turn may finish while the screen is gone. Never keep its clock or report.
        working_since_ms: _,
        compacting_since_ms: _,
        quiet_since_ms: _,
        progress_unconfirmed: _,
        program_report: _,
        heavy_turn_wait: _,
        cloud_turn_unconfirmed: _,
        waits_for_lead: _,
        held_reason: _,
        held_account: _,
        recovery_pinned: _,
        follow_pull_request: _,
        pull_request: _,
        signed_out: _,
        at_limit: _,
        switching_account: _,
        terminal_dialog: _,
        resume_choice: _,
        remember_resume: _,
        held_prompts: _,
        read: _,
        removable: _,
        unfinished: _,
    } = presentation.clone();
    SessionPresentation {
        pinned,
        pin_order,
        project_id,
        project_name,
        cwd,
        kind,
        host_id,
        host_label,
        provider,
        notifications_muted,
        title_given,
        agent_id,
        manager_agent_id,
        manager_session_id,
        settled_at_ms,
        stopped_at_ms,
        ..SessionPresentation::default()
    }
}

/// The chat-owned agents the sidebar shows. Only placed agents are listed,
/// like sessions: the phone draws no row the sidebar does not show.
impl ChatAgents for LayoutState {
    fn list(&self, layout: &SidebarLayout, _within: Duration) -> ListedChats {
        ListedChats {
            agents: layout.placed_chat_agents().cloned().collect(),
            unread: None,
        }
    }

    fn find(&self, agent_id: &str, _within: Duration) -> Result<Option<ChatAgent>, String> {
        Ok(self
            .get()
            .placed_chat_agents()
            .find(|agent| agent.agent_id == agent_id)
            .cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_observations_do_not_change_the_persisted_layout_projection() {
        let state = LayoutState::default();
        let mut seat = placement("Dure", "repo", 0);
        let mut layout = SidebarLayout {
            placements: HashMap::from([("session".into(), seat.clone())]),
            desktop_order: vec!["Dure".into()],
            ..Default::default()
        };
        state.set(layout.clone());
        let before = state.get().to_catalog_layout();
        seat.presentation = Some(dure_hub_protocol::catalog::SessionPresentation {
            activity_at: Some(1_700_000_000_000),
            pull_request: Some(dure_hub_protocol::catalog::SessionPullRequest {
                number: 42,
                url: "https://example.org/pull/42".into(),
                state: "open".into(),
                checks_failed: true,
            }),
            ..Default::default()
        });
        layout.placements.insert("session".into(), seat);
        state.set(layout);
        assert_eq!(state.get().to_catalog_layout(), before);
        assert!(state.get().placements["session"].presentation.is_some());
    }

    /// A remote box reads with how the screen reaches it, in the shape the
    /// screen sends, and writes back the same; one kept by name alone reads
    /// with none.
    #[test]
    fn a_remote_box_reads_with_how_the_screen_reaches_it() {
        let sent = serde_json::json!({
            "id": "box-1", "name": "Box", "host": "box.example", "port": 2222,
            "user": "me", "auth": "key", "secret_id": null, "key_path": "/keys/box",
            "ssh_config_alias": "box", "known_hosts_name": "box-trust",
            "route_digest": "route.files",
        });
        let host: RemoteHost = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(
            host.ssh,
            Some(SshAccess {
                host: "box.example".into(),
                port: 2222,
                user: "me".into(),
                auth: "key".into(),
                secret_id: None,
                key_path: Some("/keys/box".into()),
                ssh_config_alias: Some("box".into()),
                known_hosts_name: Some("box-trust".into()),
                route_digest: Some("route.files".into()),
            })
        );
        assert_eq!(serde_json::to_value(&host).unwrap(), sent);

        let named: RemoteHost =
            serde_json::from_value(serde_json::json!({ "id": "box-1", "name": "Box" })).unwrap();
        assert_eq!(named.ssh, None);
    }

    #[test]
    fn only_a_live_row_keeps_the_quiet_time() {
        let mut shown: SessionPresentation =
            serde_json::from_str(r#"{"quietSinceMs":42}"#).unwrap();
        assert_eq!(serde_json::to_value(&shown).unwrap()["quietSinceMs"], 42);
        assert!(
            serde_json::to_value(kept_presentation(&shown))
                .unwrap()
                .get("quietSinceMs")
                .is_none()
        );
        present_ended(&mut shown);
        assert!(
            serde_json::to_value(shown)
                .unwrap()
                .get("quietSinceMs")
                .is_none()
        );
    }

    #[test]
    fn the_settled_message_time_survives_the_screen_closing() {
        let time = 1_700_000_000_123_u64;
        let live = serde_json::from_value(serde_json::json!({
            "settledAtMs": time, "displayState": "waiting", "activityAt": time + 1
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(kept_presentation(&live)).unwrap(),
            serde_json::json!({"settledAtMs": time})
        );
    }

    /// What a hub keeps once its screen is gone: every seat where it was,
    /// of each row's presentation only what holds without a screen, and
    /// each remote box by its name alone.
    #[test]
    fn a_kept_layout_keeps_the_seats_and_drops_what_the_screen_observes_live() {
        let live: dure_hub_protocol::catalog::SessionPresentation =
            serde_json::from_value(serde_json::json!({
                "pinned": true, "pinOrder": 0, "activityAt": 1_700_000_000_000_u64, "displayState": "working",
                "projectId": "project-1", "projectName": "dure", "cwd": "/work/dure",
                "kind": "agent", "hostId": "box-1", "hostLabel": "Box", "provider": "claude",
                "detail": "Running the tests", "detailSource": "activity",
                "git": { "ahead": 1, "behind": 0, "committed": 2, "worktree": 3 },
                "account": { "label": "Work" },
                "approval": {
                    "attentionId": "a-1",
                    "request": { "toolName": "Bash", "choices": ["approve", "deny"] },
                },
                "question": {
                    "attentionId": "a-2",
                    "request": { "questions": [{ "question": "Which?", "options": [{ "label": "A" }] }] },
                },
                "notificationsMuted": true, "agentSettings": ["mute_notifications"],
                "titleGiven": true, "agentId": "agent-1", "managerAgentId": "agent-lead", "continuesAtMs": 9,
                "workingSinceMs": 42, "compactingSinceMs": 84, "progressUnconfirmed": true, "programReport": "Running tests",
                "cloudTurnUnconfirmed": true,
                "restingSinceMs": 9, "heldReason": "pinned", "heldAccount": "Work", "recoveryPinned": true, "followPullRequest": true,
                "signedOut": true, "atLimit": true, "switchingAccount": true, "terminalDialog": true,
                "heldPrompts": 2,
                "goOnWithModel": { "group": "Claude", "stop": "turn-4", "model": "neon", "name": "Neon" },
                "modelChangeWaits": { "group": "Claude", "name": "Neon", "after": "work", "told": true },
                "goOnUntold": true,
            }))
            .expect("every field reads");
        let shown = serde_json::to_value(&live).unwrap();
        assert_eq!(shown["workingSinceMs"], 42);
        assert_eq!(shown["compactingSinceMs"], 84);
        assert_eq!(shown["progressUnconfirmed"], true);
        assert_eq!(shown["programReport"], "Running tests");
        let mut seat = placement("Dure", "repo", 2);
        seat.branch = Some("main".into());
        seat.presentation = Some(live);
        let layout = SidebarLayout {
            placements: HashMap::from([("session".into(), seat.clone())]),
            desktop_order: vec!["Dure".into()],
            remote_hosts: vec![RemoteHost {
                id: "box-1".into(),
                name: "Box".into(),
                ssh: Some(SshAccess {
                    host: "box.example".into(),
                    port: 22,
                    user: "me".into(),
                    auth: "key".into(),
                    secret_id: Some("secret-1".into()),
                    key_path: Some("/keys/box".into()),
                    ssh_config_alias: Some("box".into()),
                    known_hosts_name: Some("box-trust".into()),
                    route_digest: None,
                }),
            }],
            chat_agents: vec![ChatAgent {
                runs_on: None,
                agent_id: "agent-2".into(),
                backend_profile_id: "remote".into(),
                provider_id: "codex".into(),
                name: None,
                rest: None,
                ended: false,
            }],
            servers: vec![server("box-1", "build")],
            box_accounts: vec![HubBox::checked("box-1".into(), machine("me")).unwrap()],
        };

        let kept = layout.kept();

        // The proof was the app's, and the app is gone.
        assert_eq!((kept.servers.len(), kept.box_accounts.len()), (0, 0));

        assert_eq!(kept.to_catalog_layout(), layout.to_catalog_layout());
        assert_eq!(kept.placements["session"].title, seat.title);
        assert_eq!(
            serde_json::to_value(&kept.remote_hosts).unwrap(),
            serde_json::json!([{ "id": "box-1", "name": "Box" }]),
            "a remote box is kept by its name, not how the screen reaches it"
        );
        assert_eq!(kept.chat_agents, layout.chat_agents);
        assert_eq!(
            kept.placements["session"].presentation,
            Some(
                serde_json::from_value(serde_json::json!({
                    "pinned": true, "pinOrder": 0, "projectId": "project-1", "projectName": "dure",
                    "cwd": "/work/dure", "kind": "agent", "hostId": "box-1",
                    "hostLabel": "Box", "provider": "claude", "notificationsMuted": true,
                    "titleGiven": true, "agentId": "agent-1", "managerAgentId": "agent-lead",
                }))
                .unwrap()
            )
        );
        assert_eq!(kept.kept(), kept, "keeping twice keeps the same");
    }

    fn server(box_id: &str, backend_profile_id: &str) -> ServerBox {
        ServerBox {
            box_id: box_id.into(),
            backend_profile_id: backend_profile_id.into(),
            name: None,
        }
    }

    fn machine(user: &str) -> HostMachine {
        HostMachine {
            user: user.into(),
            host_key_fingerprints: vec![dure_hub_protocol::fingerprint::of_der(user.as_bytes())],
        }
    }

    /// A server without a proof, or with one no phone can tell a machine by, is
    /// named none, and so is a profile that is no server's of the sidebar.
    #[test]
    fn a_server_is_named_by_the_account_its_profile_proved() {
        let mut layout = SidebarLayout {
            servers: vec![
                server("box-1", "build"),
                server("box-2", "away"),
                server("box-3", "odd"),
            ],
            ..Default::default()
        };
        let nobody = HostMachine {
            user: String::new(),
            ..machine("me")
        };
        let mut proved = BTreeMap::from([
            ("build".to_string(), machine("me")),
            ("odd".to_string(), nobody),
            ("unlisted".to_string(), machine("else")),
        ]);
        layout.name_boxes(&proved);
        let named = HubBox::checked("box-1".into(), machine("me")).unwrap();
        assert_eq!(layout.box_accounts, [named]);

        // A proof that ended takes the name with it.
        proved.remove("build");
        layout.name_boxes(&proved);
        assert_eq!(layout.box_accounts, []);

        // A server's display name crosses onto its HubBox (#2690).
        let mut named_server = server("box-1", "build");
        named_server.name = Some("Build Box".into());
        layout.servers = vec![named_server];
        layout.name_boxes(&BTreeMap::from([("build".to_string(), machine("me"))]));
        assert_eq!(
            layout.box_accounts,
            [HubBox::checked("box-1".into(), machine("me"))
                .unwrap()
                .with_label("Build Box")]
        );
    }

    /// The hub hears the accounts and not the profiles they came from. A screen
    /// from before says nothing of either, and an entry that can't be read takes
    /// only itself away.
    #[test]
    fn the_accounts_cross_to_the_hub_without_the_profiles() {
        let mut layout = SidebarLayout {
            servers: vec![server("box-1", "build")],
            ..Default::default()
        };
        let before = serde_json::to_value(&layout).unwrap();
        assert!(before.get("servers").is_none() && before.get("box_accounts").is_none());
        let read: SidebarLayout = serde_json::from_value(before).unwrap();
        assert_eq!(read.box_accounts, []);

        layout.name_boxes(&BTreeMap::from([("build".to_string(), machine("me"))]));
        let mut told = serde_json::to_value(&layout).unwrap();
        assert!(told.get("servers").is_none());
        let accounts = told["box_accounts"].as_array_mut().unwrap();
        accounts.insert(0, serde_json::json!({ "box_id": "box-0" }));
        let read: SidebarLayout = serde_json::from_value(told).unwrap();
        assert_eq!(read.box_accounts, layout.box_accounts);
    }

    fn placement(desktop: &str, project: &str, order: u32) -> SessionPlacement {
        SessionPlacement {
            desktop: desktop.to_string(),
            project: project.to_string(),
            title: "mobile".to_string(),
            order,
            branch: None,
            presentation: None,
        }
    }

    #[test]
    fn a_session_the_sidebar_placed_is_found_by_id() {
        let state = LayoutState::default();
        state.set(SidebarLayout {
            placements: HashMap::from([(
                "s-1".to_string(),
                placement("Workspace", "agent-ide", 0),
            )]),
            desktop_order: vec!["Workspace".to_string()],
            ..Default::default()
        });
        assert_eq!(
            state.get().placements.get("s-1"),
            Some(&placement("Workspace", "agent-ide", 0))
        );
    }

    /// An Agent is named by the title of the seat that names it, the first by
    /// key of two; a blank title, a seat of another Agent and a row that is
    /// no Agent name none.
    #[test]
    fn an_agent_is_named_by_the_title_of_its_seat() {
        let seat = |title: &str, agent_id: Option<&str>| SessionPlacement {
            title: title.to_string(),
            presentation: Some(SessionPresentation {
                agent_id: agent_id.map(str::to_string),
                ..SessionPresentation::default()
            }),
            ..placement("Workspace", "dure", 0)
        };
        let state = LayoutState::default();
        state.set(SidebarLayout {
            placements: HashMap::from([
                ("s-2".to_string(), seat("Older pane", Some("agent-1"))),
                ("s-1".to_string(), seat(" Login fix ", Some("agent-1"))),
                ("s-3".to_string(), seat("   ", Some("agent-blank"))),
                ("s-4".to_string(), seat("Shell", None)),
            ]),
            desktop_order: vec!["Workspace".to_string()],
            ..Default::default()
        });
        assert_eq!(
            state.agent_title("agent-1", None).as_deref(),
            Some("Login fix")
        );
        for unnamed in ["agent-blank", "agent-elsewhere", ""] {
            assert_eq!(state.agent_title(unnamed, None), None, "{unnamed}");
        }

        // A name given since the screen left; and one an attached screen
        // shows before its backend holds it.
        let given = || Some("Phone messages".to_string());
        assert_eq!(state.agent_title("agent-1", given()), given());
        assert_eq!(state.agent_title("agent-elsewhere", given()), given());
        state.publish(state.get());
        assert_eq!(
            state.agent_title("agent-1", given()).as_deref(),
            Some("Login fix")
        );
        assert_eq!(state.agent_title("agent-elsewhere", given()), given());
    }

    /// A chat-owned agent reaches the catalog with its seat's title, and only
    /// while the sidebar places it.
    #[test]
    fn placed_chat_agents_are_listed_and_found() {
        let state = LayoutState::default();
        let chat = |agent_id: &str| ChatAgent {
            runs_on: None,
            agent_id: agent_id.to_string(),
            backend_profile_id: "local".to_string(),
            provider_id: "claude".to_string(),
            name: None,
            rest: None,
            ended: false,
        };
        let mut seat = placement("Workspace", "dure", 0);
        seat.presentation = Some(SessionPresentation {
            settled_at_ms: Some(5),
            stopped_at_ms: Some(6),
            ..SessionPresentation::default()
        });
        state.set(SidebarLayout {
            placements: HashMap::from([("agent-1".to_string(), seat)]),
            desktop_order: vec!["Workspace".to_string()],
            chat_agents: vec![chat("agent-1"), chat("agent-unplaced")],
            ..Default::default()
        });
        let layout = state.get();
        let agents = state.list(&layout, Duration::ZERO).agents;
        let listed = layout.chat_sessions(agents, "this-laptop", "Laptop");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].agent_id, "agent-1");
        assert_eq!(listed[0].display_title.as_deref(), Some("mobile"));
        assert_eq!(listed[0].box_id, "this-laptop");
        assert!(listed[0].watch, "this desktop answers the chat's watch");
        // One that rests ended, or failed, for a phone that knows no more
        // (#3928).
        for (after_failure, at_limit, state) in [
            (false, false, "exited"),
            (true, false, "error"),
            (true, true, "error"),
        ] {
            let mut resting = chat("agent-1");
            resting.rest = Some(crate::watched_rows::Rest {
                since_ms: 7,
                after_failure,
                at_limit,
            });
            let listed = layout.chat_sessions(vec![resting], "this-laptop", "Laptop");
            let shown = listed[0].presentation.as_ref().unwrap();
            assert_eq!(shown.display_state.as_deref(), Some(state));
            assert_eq!(shown.at_limit, (after_failure && at_limit).then_some(true));
            assert_eq!(shown.resting_since_ms, Some(7));
            assert_eq!(shown.settled_at_ms, (!after_failure).then_some(5));
            assert_eq!(shown.stopped_at_ms, (!after_failure).then_some(6));
        }
        assert_eq!(
            state.find("agent-1", Duration::ZERO),
            Ok(Some(chat("agent-1")))
        );
        assert_eq!(state.find("agent-unplaced", Duration::ZERO), Ok(None));
        assert_eq!(state.find("agent-unknown", Duration::ZERO), Ok(None));
    }

    /// A chat agent the screen places on a remote box is listed as running
    /// there, read from what the screen published, so a phone takes it as
    /// that box's account's (#2247).
    #[test]
    fn a_chat_agent_on_a_remote_box_says_where_it_runs() {
        let layout: SidebarLayout = serde_json::from_value(serde_json::json!({
            "placements": {
                "agent-1": { "desktop": "Workspace", "project": "api", "title": "On build", "order": 0 },
            },
            "desktop_order": ["Workspace"],
            "chat_agents": [{
                "agent_id": "agent-1", "backend_profile_id": "build-backend",
                "provider_id": "claude", "runs_on": "build",
            }],
        }))
        .unwrap();
        let listed = layout.chat_sessions(layout.chat_agents.clone(), "this-laptop", "Laptop");
        assert_eq!(listed[0].runs_on.as_deref(), Some("build"));
        assert_eq!(listed[0].box_id, "this-laptop");
        // What a hub keeps once the screen leaves still says it.
        assert_eq!(
            layout.kept().chat_agents[0].runs_on.as_deref(),
            Some("build")
        );
    }

    /// The screen names a row's Agent and its manager in the presentation it
    /// sends; the hub puts them on the session's catalog entry unchanged, and
    /// a seat without them stays without them.
    #[test]
    fn a_rows_agent_and_manager_reach_its_catalog_entry() {
        let layout: SidebarLayout = serde_json::from_value(serde_json::json!({
            "placements": {
                "session-worker": {
                    "desktop": "Workspace", "project": "dure", "title": "Worker", "order": 0,
                    "presentation": { "agentId": "agent-worker", "managerAgentId": "agent-lead" },
                },
                "session-plain": {
                    "desktop": "Workspace", "project": "dure", "title": "Shell", "order": 1,
                    "presentation": { "kind": "term" },
                },
            },
            "desktop_order": ["Workspace"],
        }))
        .expect("reads");
        let entry = |session_id: &str| {
            let mut entry: dure_hub_protocol::catalog::HubCatalogEntry =
                serde_json::from_value(serde_json::json!({
                    "session_id": session_id, "session_name": null, "workspace_id": "ws",
                    "session_class": "managed", "lifecycle": "ready", "provider_id": "claude",
                    "runner_principal": "me", "runner_instance": "r", "channel_epoch": "1",
                    "host_instance_id": "h", "terminal_epoch": "t", "capabilities": [],
                    "box_id": "this-laptop", "box_label": "Laptop",
                }))
                .expect("entry");
            layout.present(&mut entry);
            entry.presentation.expect("presented")
        };
        let worker = entry("session-worker");
        assert_eq!(worker.agent_id.as_deref(), Some("agent-worker"));
        assert_eq!(worker.manager_agent_id.as_deref(), Some("agent-lead"));
        let plain = entry("session-plain");
        assert_eq!((plain.agent_id, plain.manager_agent_id), (None, None));
    }

    /// An older screen sends no chat agents; its layout still reads.
    #[test]
    fn a_layout_without_chat_agents_still_reads() {
        let layout: SidebarLayout =
            serde_json::from_value(serde_json::json!({"placements": {}, "desktop_order": []}))
                .expect("reads");
        assert!(layout.chat_agents.is_empty());
    }

    /// 사이드바에 없는 세션은 자리가 없다. 폰은 그것을 그리지 않는다 — 억지로
    /// 어딘가에 넣으면 정리한 적 없는 것들이 화면 아래에 쌓인다.
    #[test]
    fn a_session_the_sidebar_never_placed_has_no_seat() {
        let state = LayoutState::default();
        state.set(SidebarLayout::default());
        assert_eq!(state.get().placements.get("s-unknown"), None);
    }

    /// A phone names a server by the id of a Host the person added. Nothing else
    /// it sends leads to one, so it never chooses what `ssh` is run with.
    #[test]
    fn only_the_id_of_an_added_host_names_a_server() {
        let state = LayoutState::default();
        let layout = serde_json::json!({
            "placements": {}, "desktop_order": [],
            "remote_hosts": [{
                "id": "box-1", "name": "Box", "host": "box.example", "port": 22,
                "user": "me", "auth": "auto", "ssh_config_alias": "box-alias",
            }],
        });
        state.set(serde_json::from_value(layout).unwrap());
        assert_eq!(state.remote_host("box-1").unwrap().name, "Box");
        for named in ["", "Box", "box.example", "box-alias", "me@box.example"] {
            assert_eq!(state.remote_host(named), None, "{named:?}");
        }
        for option in ["-box-1", "-oProxyCommand=x"] {
            assert_eq!(state.remote_host(option), None, "{option:?}");
        }
    }

    /// 화면이 다시 내려보내면 통째로 갈린다. 합치지 않는 이유: 사이드바에서 지운
    /// 세션이 합치기 때문에 폰에 남으면, 지운 사람이 그것을 다시 지울 방법이 없다.
    #[test]
    fn a_new_layout_replaces_the_old_one_entirely() {
        let state = LayoutState::default();
        state.set(SidebarLayout {
            placements: HashMap::from([(
                "s-1".to_string(),
                placement("Workspace", "agent-ide", 0),
            )]),
            desktop_order: vec!["Workspace".to_string()],
            ..Default::default()
        });
        state.set(SidebarLayout {
            placements: HashMap::from([("s-2".to_string(), placement("Onchain", "Gate1", 0))]),
            desktop_order: vec!["Onchain".to_string()],
            ..Default::default()
        });
        assert_eq!(state.get().placements.get("s-1"), None);
        assert_eq!(state.get().desktop_order, vec!["Onchain".to_string()]);
    }
}
