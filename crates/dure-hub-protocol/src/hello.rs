//! 폰이 붙자마자 주고받는 것.
//!
//! 이 문서는 **TLS 안에서** 흐른다. 핸드셰이크 전에 보내면 평문이고, 폰이 지문
//! 고정을 끝내기 전에 자격증명을 넘기는 것이 된다. 그 순서를 강제하는 것은
//! 리스너(`src-tauri`)와 클라이언트(`mobile/src-tauri`) 각각이고, 이 모듈은
//! 두 쪽이 같은 바이트를 뜻하게만 한다.

use crate::catalog_changes::{Mark, Request as ListRequest};
use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::time::Duration;

/// 이 빌드가 말하는 판.
pub const HUB_HELLO_VERSION: u16 = 2;

/// The newest phone feature this build serves as a hub and shows as a phone.
///
/// A hub states it in every acknowledgement
/// ([`HubHelloAck::newest_phone_feature`]). A phone built with a lower number
/// tells the person that this computer has features its version can't show,
/// and that updating Dure from the store would show them.
///
/// Raise it in the change that sets the phone's version for a release that
/// shows something new the hub serves: a request, a catalog field or a
/// session flag. Raising it with the release rather than with the feature
/// keeps older phones quiet until a version that shows it is on its way to
/// the store; until then they just don't draw what they don't know.
///
/// It is one number rather than a capability or a catalog version, so it
/// takes no slot, and an older phone keeps reading every list. The hub's
/// per-feature flags still decide what a phone may ask.
///
/// 1. The number itself.
/// 2. Phone 0.1.13: notice rows, inbox wakes and tool runs in Chat, an ended
///    agent's last conversation, a server's exit summary, and background
///    work timed on the computer's clock.
/// 3. Phone 0.2.0: Work as the home with search, starting a conversation
///    (New), pictures and files both ways, Sent, Read and Answered, answers
///    from a notification, an agent still working, servers and their agents,
///    the question card, where an agent's password, key or code is given, a
///    reached usage limit, and a computer that has been quiet for days.
/// 4. Phone 0.2.2: a terminal agent's question with its options, the answer
///    about trusting a folder, removing an agent, giving an agent a password
///    once and for how long, a command's message from a server, an agent that
///    rests, a message that waits for its session to run again, and quotes in
///    Chat.
/// 5. Phone 0.2.3: why an agent stopped and when it goes on, going on now or
///    with another model, a file change as a diff before it is allowed,
///    resuming an agent that ended, a failed start with its reason,
///    cancelling a waiting account switch, a reply to one message in Work,
///    and when a Claude sign-in ends.
/// 6. Phone 0.2.4: a fresh start with a handover from an agent's chat, how
///    full its context is, following its pull request and opening it, why a
///    turn failed with what to do about it, a deleted message in its place,
///    earlier messages found from the Work list, and a task that goes to the
///    cloud with the question about the changes it made.
pub const NEWEST_PHONE_FEATURE: u16 = 6;

/// How long a paired phone waits on its socket for the hub's next bytes
/// before it tells the person the computer is not answering.
///
/// The hub answers every request inside this wait, so a computer that is
/// slow to answer still says why (`src-tauri/src/hub/roundtrip.rs`). Phones
/// in the field wait exactly this long: lowering it here shortens no
/// installed phone's wait, and raising it would let the hub outwait them.
pub const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(20);

/// 폰이 보내는 것.
#[derive(Clone, Serialize, Deserialize)]
pub struct HubHello {
    /// 이 형식의 판. 모르는 판은 거부한다.
    pub hub_hello_version: u16,
    /// 기기 토큰. 페어링 때 받은 값.
    pub token: String,
    /// 이 연결이 원하는 일. 목록 요청은 필드를 생략하므로 목록이 기본이다.
    #[serde(default, skip_serializing_if = "HubRequest::is_catalog")]
    pub request: HubRequest,
    /// The hub may tell this phone that it was removed (#1413).
    ///
    /// The telling is a TLS `close_notify` before any acknowledgement, for a
    /// device token the hub removed. (A refused one-time code gets one too,
    /// whatever this says: `redemption.rs`.) The phone app sets this field. When opening a
    /// computer gets that answer, it drops what that computer gave it and
    /// keeps what other computers granted (#1418). Phones released before this
    /// field (0.1.9 and earlier) drop every paired server on that close, and
    /// other clients set nothing: neither gets the notice, and both hear what
    /// an unreachable computer says. Older hubs ignore the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removal_notice: bool,
    /// This phone app says which Hosts it holds ([`HubRequest::HeldHostsV1`]),
    /// also without alerts (#2247). The phone app sets this field. Phones
    /// released before it (0.1.13 and earlier) say nothing of Hosts, and a
    /// computer tells by it that they can't from a phone that hasn't yet.
    ///
    /// It chooses what the computer says about a phone on a Host, and nothing
    /// else: no phone is known, let in or left out by it. Older hubs ignore
    /// the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tells_held_hosts: bool,
    /// Only these phones need their server list with the catalog.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sends_server_key: bool,
    /// This phone reads structured failed-turn reasons on catalog rows.
    /// Absent on older phones, ignored by older hubs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_turn_failures: bool,
    /// This phone reads no capability names on a list's rows, so they come
    /// with an empty [`HubCatalogEntry::capabilities`](crate::catalog::HubCatalogEntry):
    /// about half of each row's bytes, every 2 seconds while Work is open
    /// (#5590). What a row offers is in its own flags. Older phones pass the
    /// names on and get them; older hubs ignore this and send them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_no_capabilities: bool,
    /// Work can apply changes to a list it holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub list_changes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
    /// This app shows and acknowledges per-file changes on Chat cards.
    /// Absent on older phones, ignored by older hubs. Sent on the read and
    /// the answer so both choose the same presentation independently.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_chat_diffs: bool,
    /// Only a phone that displays conversation usage asks for the longer tail.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_chat_context: bool,
    /// This app draws where a cloud agent left its changes
    /// ([`crate::agent_chat::AgentChatItem::CloudChanges`]). Without it the
    /// row stays out of the timeline: an older phone reads no answer behind a
    /// row it doesn't know, so its alert that the turn is done would lose it.
    /// Sent with a chat timeline request; older hubs ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_cloud_changes: bool,
    /// This app says of a message in a Chat that its sender deleted it
    /// ([`crate::agent_chat::AgentChatItem::MessageDeleted`]). Without it the
    /// row stays out of the timeline, for the same reason: an older phone
    /// reads no answer behind a row it doesn't know. Sent with a chat
    /// timeline request; older hubs ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shows_deleted_messages: bool,
    /// This app answers a Chat's request from its alert, so a timeline tells
    /// it which conversation the request is in. Absent on older phones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answers_chat_alerts: bool,
    /// Reads load changes and understands a held terminal prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_load_v1: bool,
}

/// Words typed on a notification travel as a string, never in diagnostics.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AlertText<T = String>(pub T);

impl<T> From<T> for AlertText<T> {
    fn from(text: T) -> Self {
        Self(text)
    }
}

impl<T> std::fmt::Debug for AlertText<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HubRequest {
    AgentContextV1 {
        box_id: String,
        agent_id: String,
        request: crate::agent_context::ContextRequest,
    },
    /// Replaces this authenticated device's subscription. None disables push.
    UpdatePushSubscriptionV1 {
        subscription: Option<crate::push::PushSubscription>,
    },
    /// Replaces this authenticated device's subscription together with the
    /// phone's grant for this computer (#660). None disables push.
    ///
    /// Answered with a [`crate::push::PushRegistrationResult`]. The phone
    /// sends it only to a computer whose catalog carries `push_registration`;
    /// a desktop that predates it reads it as [`Self::Unsupported`].
    UpdatePushSubscriptionV2 {
        registration: Option<crate::push::PushRegistration>,
    },
    /// A version-closed operation: old hubs cannot reinterpret a file as another write.
    ///
    /// A file pasted into a session's terminal, named by the session alone,
    /// as one frame of its name and base64 bytes (`session_file::read_file`)
    /// after the greeting. Every phone up to 0.1.12 sends it, for a picture
    /// from the clipboard. The computer takes it as it takes
    /// [`Self::StageSessionFileV2`]'s picture, at the session's current
    /// terminal, and answers without a refusal code
    /// (`session_file::SessionFileResult::for_v1`).
    StageSessionFileV1 {
        session_id: String,
    },
    /// A picture pasted into a session's terminal (#1779), for the computer
    /// that lists the session to save and hand to it itself. It names the
    /// session as [`Self::AgentPromptV2`] does, at the terminal the phone is
    /// attached to, and announces the picture by its type and length; the
    /// picture follows the greeting as one raw byte frame
    /// (`prompt_image::write_image`), checked as a prompt's pictures are.
    ///
    /// The computer saves it privately and routes it to the session's
    /// process for that terminal, so an SSH hop in the terminal gets its own
    /// copy, and answers the path the session's program reads it by, which the
    /// phone types as a paste into the terminal. Answered with a
    /// `session_file::SessionFileResult`, as [`Self::StageSessionFileV1`] is.
    ///
    /// The phone sends it only where the catalog entry carries
    /// `paste_images`. A desktop that predates it reads it as
    /// [`Self::Unsupported`] and closes after the greeting, having saved
    /// nothing.
    StageSessionFileV2 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace.
        workspace_id: String,
        session_id: String,
        /// The terminal the phone is attached to (the attachment's
        /// `terminal_epoch`). Another process is refused.
        expected_terminal_epoch: String,
        image: crate::prompt_image::PromptImageHeader,
    },
    #[default]
    Catalog,
    Attach {
        writable: bool,
        box_id: String,
        /// Request one outcome frame if the acknowledgement promises it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        attach_outcome: bool,
    },
    /// 폰이 세션 하나의 변경 파일을 묻는다.
    ///
    /// 카탈로그에 얹지 않고 물어보는 이유는 `git_status.rs` 머리말에 있다 —
    /// 이 값은 저장할 때마다 움직이고, 미는 길에 얹으면 아무도 폰을 보고 있지
    /// 않아도 IPC 가 계속 흐른다.
    GitStatus {
        /// 카탈로그가 준 hmux 세션 id. 폰이 지어낸 값이면 노트북이 못 찾는다.
        session_id: String,
        /// 화면이 지금 보고 있는 것. 없으면 변경 파일이다.
        ///
        /// 탭마다 따로 묻는다. 한 번에 다 읽으면 사용자가 열지도 않은 탭 때문에
        /// 매번 커밋 목록까지 읽게 되고, PR 은 네트워크 왕복이라 그 비용이
        /// 화면을 여는 것 자체에 붙는다.
        #[serde(default)]
        want: GitStatusWant,
    },
    /// 폰이 파일 **하나**의 패치 본문을 묻는다.
    ///
    /// 변경 목록과 따로 묻는 이유는 `file_diff.rs` 머리말에 있다 — 본문은
    /// 프레임 한도에 들지 않고, 목록을 여는 것만으로 아무도 안 열어 본 파일의
    /// 본문까지 건너간다.
    FileDiff {
        session_id: String,
        /// 목록이 이미 준 경로 하나.
        ///
        /// 이 저장소에서 폰의 값이 `git` 의 argv 에 닿는 첫 자리다. 그것을
        /// 안전하게 만드는 것은 문자열 검사가 아니라 출처다 — 답하는 쪽이 먼저
        /// 자기 목록을 읽고, 그 목록에 없는 경로는 거절한다.
        path: String,
        /// 이 커밋 안에서의 변경. 없으면 기준 ref 이후의 아직 안 올린 변경이다.
        ///
        /// 커밋 목록이 준 짧은 sha 를 그대로 돌려보낸다. 받는 쪽은 16진수인지
        /// 확인한 뒤에야 argv 로 만든다 — 16진수는 플래그도 경로도 될 수 없다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// 폰이 이 브랜치에 리뷰를 열어 달라고 한다.
    ///
    /// 읽기와 한 요청에 섞지 않는다. 이것은 바깥으로 나가는 **쓰기**이고,
    /// 읽기와 같은 모양을 쓰면 언젠가 읽기의 재시도가 리뷰를 하나 더 만든다.
    CreatePullRequest {
        session_id: String,
        title: String,
        body: String,
        #[serde(default)]
        draft: bool,
    },
    /// 폰이 커밋 하나가 무엇을 했는지 묻는다.
    ///
    /// 목록의 `want` 로 두지 않는 이유는 `GitStatus` 문서에 적혀 있다 — 그
    /// 요청의 모양이 "리비전을 이름 짓지 않는다" 는 약속이고, 변경 탭이 아직
    /// 그 약속에 기대고 있다. 그래서 리비전을 싣는 질문은 자기 갈래를 갖는다.
    ///
    /// `commit` 은 커밋 목록이 내놓은 짧은 sha 다. 받는 쪽이 16진수인지 확인한
    /// 뒤에야 argv 가 된다 — 16진수는 플래그도 경로도 범위도 될 수 없다.
    CommitDetail {
        session_id: String,
        commit: String,
    },
    /// 폰이 이 리뷰의 리뷰어를 바꿔 달라고 한다.
    ///
    /// # 왜 `SourceControlWrite` 가 아닌가
    ///
    /// 저 갈래는 **저장소**를 바꾼다 — 커밋, 되돌리기, 브랜치. 리뷰어는 코드
    /// 호스트의 것이고, 성공했을 때 화면이 해야 하는 일도 다르다: 저장소를
    /// 바꾸면 고른 파일 목록이 의미를 잃지만, 리뷰어를 바꾸는 것은 그 선택에
    /// 아무 영향이 없다. 한 갈래에 넣으면 그 차이가 사라진다.
    ///
    /// # 왜 집합이 아니라 더할 사람과 뺄 사람인가
    ///
    /// 호스트의 명령 자체가 더하기와 빼기다. 원하는 집합을 보내면 받는 쪽이
    /// 지금 요청된 사람들을 다시 읽어 차이를 계산해야 하고, 그 사이에 누가 팀을
    /// 하나 붙였다면 이 화면이 그것을 지운다. 델타는 사용자가 화면에서 실제로
    /// 한 일 그대로이고, 목록에 없던 것에는 손대지 않는다.
    SetReviewers {
        session_id: String,
        /// 이 누름의 이름. 끊긴 답 뒤의 재시도가 같은 부탁인 줄 알게 한다.
        action_id: String,
        /// 어느 리뷰인지. 숫자라 플래그가 될 수 없고, 이 노트북이 방금 읽은
        /// 리뷰의 번호다.
        number: u64,
        /// 호스트의 로그인들. 받는 쪽이 모양을 확인한 뒤에야 argv 가 된다.
        add: Vec<String>,
        remove: Vec<String>,
    },
    /// 폰이 저장소를 **바꿔** 달라고 한다.
    ///
    /// # 왜 읽기와 다른 갈래인가
    ///
    /// `CreatePullRequest` 와 같은 이유다 — 읽기와 같은 모양을 쓰면 언젠가
    /// 읽기의 재시도가 커밋을 하나 더 만든다. 그리고 이쪽은 되돌릴 수 없는
    /// 것까지 담는다.
    ///
    /// # 왜 닫힌 갈래 하나인가
    ///
    /// 네 가지 일이 전부 "이 세션의 저장소를 이렇게 바꿔라" 이고, 노트북 쪽에서
    /// 같은 자리(어느 워크트리인지 아는 화면)가 처리한다. 갈래를 넷으로 나누면
    /// 그 배달과 대기 규칙이 네 곳에 생기고, 넷 다 틀렸을 때 조용한 규칙이다.
    ///
    /// 여기 **없는** 것이 요점의 절반이다: push 도, merge 도, rebase 도, reset
    /// 도, 강제 옵션도 없다. 다른 사람의 작업에 닿거나 되돌릴 수 없는 것들이라
    /// 폰의 한 번 누름이 일으킬 일이 아니다.
    SourceControlWrite {
        session_id: String,
        /// 이 **누름**의 이름. `StartAgent` 의 `action_id` 와 같은 값이고 같은
        /// 이유로 있다 — 답이 오는 길이 끊겨 폰이 다시 물었을 때, 노트북이 같은
        /// 누름인 줄 알아야 커밋이 둘 생기지 않는다.
        action_id: String,
        action: SourceControlAction,
    },
    /// 폰이 "새 에이전트" 폼을 열었다. 무엇을 고를 수 있는지 묻는다.
    ///
    /// 목록에 얹지 않고 물어보게 한 이유는 `launch_offer.rs` 머리말에 있다 —
    /// 이 값으로 할 수 있는 일은 켜져 있는 노트북에게 부탁하는 것뿐이라, 꺼진
    /// 노트북의 폴더 목록은 누를 수 없는 화면 하나로만 남는다.
    LaunchOffer,
    /// Note-only New, with a bounded request after acknowledgement.
    AgentSpawnOfferV1,
    AgentSpawnStartV1,
    AgentSpawnStatusV1,
    /// Waiting starts in Work's queue (`agent_spawn.queue.v1`), with a bounded
    /// closed request after acknowledgement. Older hubs read these as
    /// [`Self::Unsupported`]; newer phones send them only when the catalog
    /// advertises `agent_spawn.queue.v1` inside `agent_spawn.capabilities`.
    AgentSpawnQueueListV1,
    AgentSpawnQueueGetV1,
    AgentSpawnQueueStartNowV1,
    AgentSpawnQueueReorderV1,
    AgentSpawnQueueRemoveV1,
    AgentSpawnQueueUndoV1,
    /// Read one folder and its immediate child directories on the hub.
    BrowseFolder {
        /// Absence starts at the home directory.
        #[serde(default)]
        path: Option<String>,
    },
    /// Create one immediate child of the current folder.
    CreateFolder {
        parent: String,
        name: String,
    },
    /// 폰이 에이전트를 하나 띄워 달라고 한다.
    StartAgent {
        /// 어느 자리에. `launch_offer` 가 준 값을 그대로 돌려보낸다.
        ///
        /// 폰이 스페이스와 폴더를 따로 들고 조합하지 않는 이유는 위
        /// `Answer` 와 같다 — 폰이 지어낸 이름은 아무 자리에도 닿지 않고, 그
        /// 실패는 "아무 일도 일어나지 않음" 으로만 나타난다.
        target_id: String,
        /// 어느 에이전트로. 역시 `launch_offer` 가 준 id 다.
        kind_id: String,
        /// 이 **누름**의 이름. 위 둘과 달리 폰이 짓는다.
        ///
        /// 규칙을 어기는 것이 아니다. 위 규칙이 막는 것은 폰이 *노트북이 가진
        /// 것*의 이름을 지어내는 일이고, 누름은 폰에서 일어난 사건이라 폰
        /// 말고는 이름 지을 쪽이 없다. 이 값이 필요한 이유는 재시도다: 답이
        /// 오는 길이 끊겨 폰이 다시 물었을 때, 노트북이 같은 누름인 줄 알아야
        /// 에이전트가 둘 뜨지 않는다.
        action_id: String,
        /// 새 worktree 에서 시작할 것인가.
        ///
        /// 기본이 참인 이유: 그것이 화면의 기본값이고, 이 값을 말하지 않는 폰은
        /// 그 화면을 아직 모르는 폰이다. 거짓을 기본으로 두면 그런 폰이 사람의
        /// 체크아웃 안에서 에이전트를 돌리게 되는데, 그건 조용한 쪽이 아니라
        /// 위험한 쪽이다.
        #[serde(default = "worktree_by_default")]
        use_worktree: bool,
        /// 그 worktree 의 브랜치. 없으면 노트북이 에이전트 이름에서 짓는다.
        ///
        /// 폰이 정하게 두는 것이 `target_id` 규칙과 어긋나지 않는 이유: 이것은
        /// 노트북이 **가진** 것의 이름이 아니라 앞으로 만들 것의 이름이고,
        /// 만들 것의 이름을 짓는 쪽은 그것을 주문한 사람이다.
        #[serde(default)]
        branch: Option<String>,
    },
    /// Start an agent in a local folder just selected outside the offer.
    ///
    /// This is not an optional `StartAgent` field: an old hub would ignore the
    /// field and start in the old registered folder, while an unknown variant
    /// is safely refused.
    StartAgentInFolder {
        /// An existing seat used only to identify the space.
        target_id: String,
        folder_path: String,
        kind_id: String,
        action_id: String,
        #[serde(default = "worktree_by_default")]
        use_worktree: bool,
        #[serde(default)]
        branch: Option<String>,
    },
    /// Read one session's provider account and the accounts it could move
    /// to, with the usage the desktop's account selector shows.
    ///
    /// Asked when the sheet opens rather than pushed in the catalog: usage is
    /// read on demand on the desktop too, and pushing it would poll for a
    /// screen nobody is looking at. See `session_account.rs`.
    SessionAccountsV1 {
        session_id: String,
    },
    /// Move one session to another account, keeping its conversation.
    ///
    /// A distinct variant rather than a field on the read, for the reason
    /// `CreatePullRequest` gives: a retried read must never become a write.
    SwitchSessionAccountV1 {
        session_id: String,
        /// This press's name, like `StartAgent.action_id`: a retry after a
        /// lost answer reaches the same switch instead of starting another.
        action_id: String,
        /// The id a `SessionAccountsV1` answer listed. Absent selects the
        /// provider's default account.
        #[serde(default)]
        account_id: Option<String>,
        /// The person confirmed the restart. Absent or false is refused by
        /// the hub, the way `dure runs switch-account` only previews without
        /// `--confirm-restart`.
        #[serde(default)]
        confirm_restart: bool,
        /// Present when the person confirmed moving an agent to an account
        /// outside its project's allowed accounts (#4643 Step B). Names the
        /// agent, project, and set the person read; requires the phone to be
        /// allowed to answer (`may_answer.rs`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm_outside_project: Option<crate::session_account::OutsideProjectConfirm>,
    },
    /// Read where one session's agent can go on with another provider (#2857),
    /// and what keeps it from that. Sent only for a row whose presentation has
    /// `provider_move`, as are the two below. See `provider_move.rs`.
    ProviderMovesV1 {
        session_id: String,
    },
    /// Let the agent go on with another provider when its turn ends, or now
    /// if it is at rest.
    ///
    /// Not a field of `SwitchSessionAccountV1`: an older hub would ignore it
    /// and restart the agent on a login of the provider it has.
    MoveToProviderV1 {
        session_id: String,
        /// This press's name: a retry reaches the same move, also once the
        /// session it named is gone.
        action_id: String,
        /// What the person saw. An agent that is elsewhere by now stays there.
        agent_id: String,
        from_provider: String,
        to_provider: String,
        /// A login the answer listed. Absent is the provider's default one.
        #[serde(default)]
        account_id: Option<String>,
    },
    /// Take back exactly this waiting move, whoever asked for it.
    CancelProviderMoveV1 {
        session_id: String,
        action_id: String,
        agent_id: String,
        change_id: String,
    },
    /// Resume the exact conversation offered on this ended terminal row.
    ResumeSessionV1 {
        #[serde(flatten)]
        target: crate::session_resume::ResumeSession,
    },
    /// Read the newest messages of one agent session's provider conversation.
    ///
    /// Asked when the chat opens and polled while it is open, not pushed in
    /// the catalog: reading a transcript scans a provider file, and pushing it
    /// would do that for a screen nobody is looking at. See `conversation.rs`.
    ///
    /// Answered with a `conversation::HubConversationTranscriptResult`. A
    /// desktop that predates this request reads it as [`Self::Unsupported`]
    /// and closes after the greeting.
    ConversationTranscriptV1 {
        /// The catalog entry's box, as `Attach` names it. Only the box this
        /// desktop serves itself answers with a transcript; a remote box is
        /// refused `remote_unsupported`.
        box_id: String,
        /// The catalog entry's workspace. A session id alone can be visible
        /// from more than one discovery root; the pair names one session.
        workspace_id: String,
        /// The catalog entry's Hmux session id.
        session_id: String,
        /// How many of the newest entries to return. Absent asks for
        /// `conversation::MAX_TRANSCRIPT_ENTRIES`, a larger value reads as
        /// that maximum, and zero returns only the cursor and final response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The cursor a previous answer returned. When nothing it names has
        /// moved, the answer is `unchanged` and the transcript is not read;
        /// while the agent works, a cursor with a transcript position is
        /// answered with what was appended since (`conversation.rs`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<crate::conversation::ConversationCursor>,
        /// Whether a person is viewing this conversation on the phone screen,
        /// with the app in front and the phone unlocked (#5012). Absent on
        /// older phones, which keep today's rule (counting the read as seen).
        /// `Some(false)` marks a background read (such as fetching alert
        /// words) so it does not quiet answer alerts. Older hubs ignore this
        /// field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person_views: Option<bool>,
    },
    /// Read the bytes of one image a transcript answer's entry named
    /// (`conversation::ConversationImage`), while the chat shows it.
    ///
    /// Its own request, not part of the transcript: the transcript is read on
    /// every poll, and carrying the pictures would send them all each time.
    /// Answered with a `conversation::HubConversationImageResult`. The phone
    /// asks only for an image an answer named, which a desktop that predates
    /// this request never does.
    ConversationImageV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
        /// The conversation of the answer that named the image. Another
        /// conversation is refused `identity_changed`: a record's place means
        /// nothing in another transcript.
        expected_conversation_id: String,
        /// The image's `record` and `index`, as the entry named them.
        record: u64,
        index: u32,
    },
    /// The bytes of one picture a person attached to a message as a file
    /// (`conversation::ConversationAttachment`), while the chat shows it.
    ///
    /// Answered like `ConversationImageV1`, with a
    /// `conversation::HubConversationImageResult`. The phone names a
    /// reference line of a message of the person's, never a path: the
    /// computer reads the line's path and opens it only inside its own chat
    /// attachments. The phone asks only for a picture an answer named, which
    /// a computer that predates this request never does.
    ConversationAttachmentV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
        /// The conversation of the answer that named the picture. Another
        /// conversation is refused `identity_changed`; a message of it read
        /// moments before may still be answered from what the computer
        /// kept, which is that conversation's own.
        expected_conversation_id: String,
        /// The picture's `record` and `index`, as the entry named them.
        record: u64,
        index: u32,
    },
    /// Type one prompt into an agent that is waiting for input.
    ///
    /// A distinct variant rather than a field on the read, for the reason
    /// `CreatePullRequest` gives: a retried read must never become a write.
    ///
    /// The desktop writes nothing unless the Hmux Host itself admits the
    /// prompt — the agent idle, no attention raised, the expected process and
    /// conversation — and then writes the text and its submit in one record,
    /// so it never merges with someone's unsubmitted terminal input. Answered
    /// with a `conversation::HubAgentPromptResult`; a desktop that predates
    /// this request reads it as [`Self::Unsupported`] and closes after the
    /// greeting, having written nothing.
    ///
    /// The text rides in the greeting, so it is bounded by
    /// `conversation::MAX_AGENT_PROMPT_BYTES`: send what
    /// `conversation::normalize_agent_prompt` returns, which names the limit
    /// when it refuses. The hub applies the same normalization. A longer prompt needs a data
    /// frame after the greeting, like `StageSessionFileV1` — milestone 2.
    AgentPromptV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
        text: String,
        /// The provider process the person was looking at — the catalog
        /// entry's or the last transcript cursor's `terminal_epoch`. Another
        /// process is refused `identity_changed`.
        expected_terminal_epoch: String,
        /// The conversation the person was looking at, from the last
        /// transcript answer. Another conversation is refused
        /// `identity_changed`. Absent accepts whatever conversation the agent
        /// is on now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_conversation_id: Option<String>,
    },

    /// Like an ordinary text prompt, but only at rest and once per phone
    /// and notice. An older hub must never ignore these constraints.
    AgentAlertPromptV1 {
        box_id: String,
        workspace_id: String,
        session_id: String,
        text: AlertText,
        expected_terminal_epoch: String,
        notice: String,
    },
    /// [`Self::AgentPromptV1`] with pictures (#1749): its fields, and one
    /// header per picture. The pictures follow the greeting as raw byte
    /// frames, one per header in order (`prompt_image::write_image`); the text may
    /// be empty beside them (`prompt_image::normalize_text_beside_images`).
    ///
    /// The desktop saves the pictures where the session's program reads them
    /// and writes the prompt with a reference to each, as a paste into its
    /// composer does; the Host admits it as it admits `AgentPromptV1`. A
    /// prompt that is not written leaves no picture behind. Answered with a
    /// `conversation::HubAgentPromptResult`.
    ///
    /// The phone sends it only where the catalog entry carries
    /// `prompt_images`. A desktop that predates it reads it as
    /// [`Self::Unsupported`] and closes after the greeting, having written
    /// nothing.
    AgentPromptV2 {
        box_id: String,
        workspace_id: String,
        session_id: String,
        text: String,
        expected_terminal_epoch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_conversation_id: Option<String>,
        images: Vec<crate::prompt_image::PromptImageHeader>,
    },
    /// List the agent's subagents, workflows, background shells and monitors
    /// for the chat's line above the composer: what runs, then what ended
    /// since the earliest of it started.
    ///
    /// Its own request, not part of the transcript: the transcript answers
    /// `unchanged` while no turn moves, and background work moves without
    /// turns. Asked only while the chat is open. Answered with a
    /// `background_work::HubAgentBackgroundWorkResult`. A desktop that
    /// predates it reads it as [`Self::Unsupported`]; the phone asks only
    /// where the catalog entry carries `background_work`.
    AgentBackgroundWorkV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
    },
    /// Be told while the chat is shown and the agent works when its provider
    /// transcript grows (`conversation.rs`, "Being told of a change").
    ///
    /// The connection stays open: the desktop writes one
    /// `conversation::HubConversationWatchEvent` frame per signal until the
    /// transcript's follow ends or the phone closes the stream. The phone
    /// sends it only where the catalog entry carries `conversation_watch`; a
    /// desktop that predates it reads it as [`Self::Unsupported`] and never
    /// offers it.
    ConversationWatchV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
    },
    /// Read a chat-owned agent's timeline (`agent_chat.rs`): the newest page,
    /// or the page before `before`.
    ///
    /// Asked while the chat is open, like `ConversationTranscriptV1`. Answered
    /// with an `agent_chat::HubAgentChatTimelineResult`. A desktop that
    /// predates it reads it as [`Self::Unsupported`]; the phone asks only
    /// about an agent the catalog listed in `chat_sessions`, which such a
    /// desktop never does.
    AgentChatTimelineV1 {
        /// The `chat_sessions` entry's box.
        box_id: String,
        /// The `chat_sessions` entry's agent.
        agent_id: String,
        /// An item's `sequence`: read the items before it. Absent reads the
        /// newest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        /// How many rows to read. Absent or larger asks for
        /// `agent_chat::MAX_AGENT_CHAT_ITEMS`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// Whether a person is viewing this Chat (or its conversation in Work)
        /// on the phone screen, with the app in front and the phone unlocked
        /// (#5012). Absent on older phones, which keep today's rule (counting
        /// the newest-page read as seen). `Some(false)` marks a background
        /// read (Home, an alert's words, or a hidden/locked phone) so it does
        /// not quiet answer alerts. Older hubs ignore this field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person_views: Option<bool>,
    },
    /// Details asks for counts without opening or marking the Chat read.
    /// Older hubs acknowledge an unsupported request and close.
    AgentChatContextV1 {
        box_id: String,
        agent_id: String,
    },
    /// Send one message, the way the desktop's composer does: it starts a
    /// turn when none is running, steers the running turn, or waits behind
    /// it when the provider cannot be steered.
    ///
    /// A write, so a variant of its own (`CreatePullRequest`). The text rides
    /// in the greeting and is bounded like `AgentPromptV1`'s: send what
    /// `conversation::normalize_agent_prompt` returns. Answered with an
    /// `agent_chat::HubAgentChatActionResult`.
    AgentChatSendV1 {
        box_id: String,
        agent_id: String,
        /// This press's name, like `StartAgent.action_id`. The desktop derives
        /// the message's ids from it, so a retry after a lost answer finds the
        /// message it already sent instead of sending a second one.
        action_id: String,
        text: String,
    },

    /// AgentChatSendV1 with a required conversation fence. An older hub
    /// treats this kind as unsupported instead of ignoring the fence.
    AgentChatAlertSendV1 {
        box_id: String,
        agent_id: String,
        action_id: String,
        interaction_session_id: String,
        text: AlertText,
    },
    /// Interrupt the running turn the timeline showed.
    AgentChatInterruptV1 {
        box_id: String,
        agent_id: String,
        action_id: String,
        /// The timeline's `turn`. Another turn is refused `turn_changed`.
        turn_id: String,
    },
    /// Answer one pending permission or question request.
    AgentChatAnswerV1 {
        box_id: String,
        agent_id: String,
        action_id: String,
        /// The timeline's pending `request_id`.
        request_id: String,
        answer: crate::agent_chat::AgentChatAnswer,
    },
    /// A separate request for alert answers.
    AgentChatAlertAnswerV1 {
        box_id: String,
        agent_id: String,
        action_id: String,
        interaction_session_id: String,
        request_id: String,
        answer: crate::agent_chat::AgentChatAnswer,
    },
    /// Be told while the chat is open when the agent's conversation changes
    /// (`agent_chat.rs`, "Being told of a change").
    ///
    /// The connection stays open: the desktop writes one
    /// `agent_chat::HubAgentChatWatchEvent` frame per signal until its
    /// subscription ends or the phone closes the stream. The phone sends it
    /// only where the `chat_sessions` entry carries `watch`; a desktop that
    /// predates it reads it as [`Self::Unsupported`] and never offers it.
    AgentChatWatchV1 {
        /// The `chat_sessions` entry's box.
        box_id: String,
        /// The `chat_sessions` entry's agent.
        agent_id: String,
    },
    /// Answer the agent's pending approval with one of the choices it
    /// offers, as the chat card shows them.
    ///
    /// The Host writes the provider's keys only while that exact approval is
    /// pending and no one has typed into the terminal since it was raised;
    /// otherwise nothing is written and the answer is refused
    /// `attention_changed`. Answered with a
    /// `conversation::HubAgentPromptResult`. A desktop that predates it reads
    /// it as [`Self::Unsupported`]; the phone sends it only where the catalog
    /// entry carries `approval_answer`.
    AgentApprovalAnswerV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
        /// The provider process the person was looking at.
        expected_terminal_epoch: String,
        /// The Host's identity of the approval the card shows.
        attention_id: String,
        /// `approve`, `approve_always` or `deny`, as the approval offers it.
        choice: String,
        /// What the card said beside its Allow; none with a deny. An Allow
        /// without it, from an alert or from a phone that predates it, is
        /// taken only for a whole request. A computer that predates it ignores
        /// it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<crate::allow::AllowShown>,
    },
    /// Answer the agent's pending question by picking one of its options, as
    /// the chat card shows them (#2011).
    ///
    /// The option goes by its label, never by a key: the Host finds it in the
    /// question it holds under `attention_id`, and types that option's key
    /// only while exactly that question is pending, takes one option, stands
    /// whole and untouched on the terminal, and no one has typed since it was
    /// raised. Otherwise nothing is written and the answer is refused
    /// `attention_changed`. Answered with a
    /// `conversation::HubAgentPromptResult`. Only this hub's own paired phones
    /// may send it, and only where the catalog entry carries
    /// `question_answer`. A desktop that predates it reads it as
    /// [`Self::Unsupported`].
    AgentQuestionAnswerV1 {
        /// The catalog entry's box, as `Attach` names it.
        box_id: String,
        /// The catalog entry's workspace, as for `ConversationTranscriptV1`.
        workspace_id: String,
        session_id: String,
        /// The provider process the person was looking at.
        expected_terminal_epoch: String,
        /// The Host's identity of the question the card shows.
        attention_id: String,
        /// The question's text, as the card shows it.
        question: String,
        /// The picked option's label, as the card shows it.
        option: String,
    },
    /// Accept or decline a server key that waits on the person
    /// (`ssh_key_ask.rs`). Only this hub's own paired phones may send it, and
    /// only where the catalog says `ssh_key_answer`. Answered with an
    /// `ssh_key_ask::HubSshKeyAnswerResult`. A desktop that predates it reads
    /// it as [`Self::Unsupported`].
    SshKeyAnswerV1 {
        #[serde(flatten)]
        answer: crate::ssh_key_ask::SshKeyAnswer,
    },
    /// Trust the folder an agent waits to start in, or end that start
    /// (`folder_question.rs`). Only this hub's own paired phones may send it,
    /// and only where the catalog says `folder_answer`. Answered with a
    /// `folder_question::HubFolderAnswerResult`. A desktop that predates it
    /// reads it as [`Self::Unsupported`].
    FolderAnswerV1 {
        #[serde(flatten)]
        answer: crate::folder_question::FolderAnswer,
    },
    /// Change one setting of the desktop's Agent, such as muting its
    /// notifications (`agent_setting.rs`).
    ///
    /// A write, so a variant of its own (`CreatePullRequest`). Answered with
    /// an `agent_setting::HubAgentSettingResult`. The phone sends it only
    /// with a kind the row's `presentation.agent_settings` lists, or with the
    /// model its `presentation.go_on_with_model` offers; a desktop
    /// that predates it lists none and reads it as [`Self::Unsupported`].
    SetAgentSettingV1 {
        /// The row's `presentation.agent_id`: the desktop's Agent, not the
        /// Hmux session, so the setting survives the agent's next session.
        agent_id: String,
        setting: crate::agent_setting::AgentSetting,
    },
    /// Stop and remove one Agent on this computer while preserving its
    /// workspace and conversation history (`agent_remove.rs`).
    ///
    /// A write, so a variant of its own. Answered with an
    /// `agent_remove::HubAgentRemoveResult`. The phone sends it only for rows
    /// where `presentation.removable` is true, and for a conversation whose
    /// agent's start failed (`personal::FailedStart`), whose time the
    /// `action_id` then carries (`agent_remove::RemovePress`). An older
    /// computer sets neither and reads this request as [`Self::Unsupported`].
    RemoveAgentV1 {
        agent_id: String,
        /// Per-press idempotency key so retries converge on the same removal.
        action_id: String,
    },
    /// The person read the results of one of the hub's own agents on the
    /// phone: its read mark in the turn count `terminal_epoch` rises to
    /// `read_through` on the agent's backend (`agent_read.rs`, #2056).
    ///
    /// A write, so a variant of its own. Answered with an
    /// `agent_read::HubAgentReadResult`. The phone sends it only for a row
    /// whose `mark_read` the hub set; a hub that predates it sets none and
    /// reads it as [`Self::Unsupported`].
    MarkAgentReadV1 {
        /// The row's agent: `presentation.agent_id`, or a chat row's own.
        agent_id: String,
        /// The count the row's `presentation.read` names.
        terminal_epoch: String,
        read_through: u64,
    },
    /// An agent that waits to go on by itself after a passing fault goes on
    /// now, or stays stopped (`fault_choice.rs`, #4529).
    ///
    /// A write, so a variant of its own, admitted from the phones that may
    /// send the agent a prompt. Answered with a
    /// `fault_choice::HubFaultChoiceResult`. The phone sends it only for a row
    /// whose `presentation.recovery_fault` names the attempt; a hub that
    /// predates it names none and reads it as [`Self::Unsupported`].
    SettleFaultV1 {
        /// The row's `presentation.recovery_fault.attempt_id`.
        attempt_id: String,
        /// It goes on as soon as its provider answers. Otherwise it stays
        /// stopped after this fault.
        go_on: bool,
    },
    /// Dismisses an unfinished-agent notice for its current episode on this
    /// box's backend ("It's fine", `agent_unfinished.rs`, #4859).
    ///
    /// A write, admitted from phones that may send the agent a prompt.
    /// Answered with `agent_unfinished::HubDismissUnfinishedResult`. The phone
    /// sends it only for a row whose `presentation.unfinished.dismissable` is
    /// true; an older hub never sets it and reads this as [`Self::Unsupported`].
    DismissUnfinishedV1 {
        /// The row's agent id.
        agent_id: String,
        /// The row's `presentation.unfinished.episode`.
        episode: String,
    },
    /// The Hosts this phone reaches by itself, through the phone hub each of
    /// them runs (`held_hosts.rs`, #2247): all of them, in place of the last
    /// list. None is an empty list. The phone names each Host it is paired with
    /// that the catalog named a box for, whether or not it takes alerts there.
    ///
    /// The computer then leaves out an alert such a Host says this phone has
    /// from it already. Answered with a `held_hosts::HubHeldHostsResult`. The
    /// phone sends it only where the catalog says `held_hosts`; a computer
    /// that predates it reads it as [`Self::Unsupported`].
    HeldHostsV1 {
        /// One this computer cannot read is left out of the list.
        #[serde(deserialize_with = "crate::frame::readable_entries")]
        hosts: Vec<crate::held_hosts::HeldHost>,
        /// The boxes the catalog named that are none of the phone's Hosts. Of a
        /// box in neither list the phone says nothing, as it may not know it.
        /// A computer that predates this ignores it.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::frame::readable_entries"
        )]
        not_held: Vec<String>,
    },
    /// Redeem a one-time pairing code (`offer::OfferGrant::Secret`): register
    /// this phone, and get the device token it greets with from then on.
    ///
    /// The one request whose `token` is the code's secret. The two never stand
    /// in for each other: a secret opens nothing but this request, and a
    /// device token redeems nothing. Answered, after the acknowledgement that
    /// names the new device, with the document `redemption::read` reads. A
    /// code that is unknown, expired or already redeemed by another phone gets
    /// no document and a clean close (`redemption.rs`).
    ///
    /// Sent only for a code in `offer::PAIRING_SCHEME_V4` or
    /// `offer::PAIRING_SCHEME_V5`, which a hub that predates this request
    /// never draws.
    RedeemOfferV1 {
        /// A retry after a lost answer repeats it and gets the same device and
        /// token (`redemption.rs`, "One use means one phone").
        redemption_id: crate::redemption::RedemptionId,
        /// What the person calls this phone: how the computer lists it. Text
        /// from a phone the hub does not know yet.
        device_label: String,
        /// This phone's device at the computer that drew the code
        /// (`offer::HostPairing::drawn_by`), for a full Host's own hub. A hub
        /// that predates it ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_as: Option<crate::redemption::KnownAs>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::server_key::optional"
        )]
        public_key: Option<crate::server_key::ServerKey>,
    },
    /// Answer a request from this phone's computer. An unreadable key gets saved=false.
    ServerKeyV1 {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::server_key::optional"
        )]
        public_key: Option<crate::server_key::ServerKey>,
    },
    /// Ask one question of a team organization this hub hosts (`team.rs`).
    ///
    /// The question is a document of the team contract, in a frame after the
    /// acknowledgement: the greeting is too small for one. A hub that predates
    /// the team kinds reads each of them as [`Self::Unsupported`].
    TeamQueryV1 {
        organization_id: String,
    },
    /// Change something in a team organization. A kind of its own, for the
    /// reason `CreatePullRequest` gives: a retried read must never become a
    /// write.
    TeamCommandV1 {
        organization_id: String,
        /// This command's name, chosen by the sender. A retry after a lost
        /// answer carries the same one and changes nothing twice.
        client_id: String,
    },
    /// Be sent an organization's events. The connection stays open.
    TeamWatchV1 {
        organization_id: String,
    },
    /// Join an organization. The one team kind an invite may ask for: the
    /// other three are a member device's, also while its join waits for the
    /// owner.
    TeamJoinV1 {
        organization_id: String,
    },
    /// Only on a fresh paired connection. Wait for the local holder's
    /// ready frame before sending one padded request (see [`crate::secret`]).
    SecretV1,
    /// Read what this computer's agents said to the person (`personal.rs`,
    /// #2824): one `PersonalQuery` follows the acknowledgement, and one
    /// `HubPersonalAnswer` answers it.
    ///
    /// The phone sends the three personal kinds only where the catalog says
    /// `personal`. A hub that predates them reads each as
    /// [`Self::Unsupported`].
    PersonalQueryV1 {
        box_id: String,
    },
    /// Answer an agent, or mark what it said as read: one `PersonalCommand`
    /// follows the acknowledgement. A kind of its own, for the reason
    /// `CreatePullRequest` gives: a retried read must never become a write.
    PersonalCommandV1 {
        box_id: String,
    },
    /// Be told when something is said. The connection stays open, with one
    /// `HubPersonalWatchEvent` per signal and no text.
    PersonalWatchV1 {
        box_id: String,
    },
    /// Read the text of a notice (`dure notify`) a `message` alert named, by
    /// its id. Answered with one `notice::HubNoticeAnswer` frame: the text,
    /// or `gone` for a notice this computer no longer keeps or never had.
    ///
    /// A computer that predates it, or keeps no notices, reads it as
    /// [`Self::Unsupported`] and closes the connection.
    NoticeV1 {
        notice: String,
    },
    /// 이 노트북이 모르는 요청.
    ///
    /// # 왜 갈래가 하나 더 있는가
    ///
    /// Without it, a newer phone asking an older laptop a new question sends a
    /// document that laptop reads as **broken**, and the laptop ends the
    /// connection without a byte. The phone can only say that it could not
    /// connect (a refusal is the hub's `close_notify`, only for a token it
    /// removed), when that laptop just does not know the question yet.
    ///
    /// `serde(other)` 는 태그가 붙은 갈래에만 쓸 수 있고 자리를 갖지 못하므로,
    /// 무엇을 물었는지는 여기 남지 않는다. 그래도 된다 — 노트북이 할 수 있는
    /// 말은 어차피 "모른다" 하나다.
    #[serde(other)]
    Unsupported,
}

/// 폰이 부탁할 수 있는 저장소 변경, 전부.
///
/// 닫힌 갈래다. 문자열로 두면 노트북 쪽 어딘가에서 그 글자를 서브커맨드로
/// 옮기는 표가 생기고, 그 표에 한 줄을 더하는 것이 이 목록을 늘리는 것보다
/// 쉬워진다 — 그 쉬움이 바로 이 모양이 막으려는 것이다.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceControlAction {
    /// 고른 파일들만 커밋한다.
    Commit {
        /// 목록이 준 경로들. 받는 쪽이 자기 목록과 맞춰 보고, 하나라도 없으면
        /// 전부 거절한다.
        paths: Vec<String>,
        /// 사람이 쓴 메시지. 받는 쪽은 이것을 argv 가 아니라 stdin 으로 넘긴다.
        message: String,
    },
    /// 고른 파일들의 변경을 버린다. **되돌릴 수 없다** — 화면이 확인을 받은
    /// 뒤에만 보낸다.
    Discard { paths: Vec<String> },
    /// 이미 있는 브랜치로 갈아탄다.
    Checkout { branch: String },
    /// 지금 자리에서 브랜치를 새로 만들고 갈아탄다.
    CreateBranch { name: String },
    /// 지금 브랜치를 업스트림으로 올린다.
    ///
    /// 자리를 갖지 않는 이유: 무엇을 올릴지는 세션이 서 있는 워크트리가 이미
    /// 말한다. 브랜치 이름을 여기 실으면 폰이 고른 이름과 그 워크트리가 실제로
    /// 올라탄 브랜치가 갈릴 수 있고, 그 갈림은 남의 브랜치를 올리는 것으로만
    /// 드러난다.
    Push,
}

/// 판을 모르는 폰이 보내지 않은 `use_worktree` 의 기본값.
fn worktree_by_default() -> bool {
    true
}

/// 소스 컨트롤 화면의 어느 탭이 물었나.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitStatusWant {
    /// 바뀐 파일들. 화면을 열면 처음 보이는 것이라 기본값이다.
    #[default]
    Changes,
    /// 기준 브랜치 이후의 커밋들.
    Commits,
    /// 이 브랜치에 열린 리뷰.
    PullRequest,
    /// 리뷰를 부탁할 만한 사람들. 리뷰어 시트가 열릴 때만 묻는다.
    ///
    /// 브랜치와 같은 이유로 목록에 얹지 않는다 — 이 값은 호스트에 네트워크로
    /// 물어야 하고, PR 탭을 여는 것만으로 그 왕복이 붙어서는 안 된다.
    Reviewers,
    /// 이 저장소의 브랜치들. 전환 시트가 열릴 때만 묻는다.
    ///
    /// 목록과 달리 이 값은 체크아웃할 때만 움직인다. 그래서 화면을 여는 것에는
    /// 얹지 않고, 시트를 여는 그 순간에만 읽는다.
    Branches,
}

impl HubRequest {
    fn is_catalog(&self) -> bool {
        matches!(self, Self::Catalog)
    }
}

/// 토큰을 찍지 않는다.
///
/// `#[derive(Debug)]` 였다면 이 구조체를 로그에 넣는 순간 기기 토큰이 함께
/// 나간다 — 그 값을 가진 쪽은 이 폰인 척할 수 있다. `HubCertificate` 가 개인키에
/// 대해 같은 것을 하는 이유와 같다.
impl std::fmt::Debug for HubHello {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HubHello")
            .field("hub_hello_version", &self.hub_hello_version)
            .field("token", &"<가려짐>")
            .field("request", &self.request)
            .field("removal_notice", &self.removal_notice)
            .field("tells_held_hosts", &self.tells_held_hosts)
            .field("sends_server_key", &self.sends_server_key)
            .field("shows_turn_failures", &self.shows_turn_failures)
            .field("reads_no_capabilities", &self.reads_no_capabilities)
            .field("list_changes", &self.list_changes)
            .field("shows_chat_diffs", &self.shows_chat_diffs)
            .field("shows_chat_context", &self.shows_chat_context)
            .field("shows_cloud_changes", &self.shows_cloud_changes)
            .field("shows_deleted_messages", &self.shows_deleted_messages)
            .field("answers_chat_alerts", &self.answers_chat_alerts)
            .finish()
    }
}

/// 허브가 돌려주는 것. 받아들였을 때만 보낸다.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubHelloAck {
    pub hub_hello_version: u16,
    /// 붙은 기기의 id. 폰이 자기가 누구로 인식됐는지 확인할 수 있게.
    pub device_id: String,
    pub device_label: String,
    /// The hub build's [`NEWEST_PHONE_FEATURE`]. A hub that predates it sends
    /// nothing, read as 0; a phone that predates it ignores it.
    #[serde(default)]
    pub newest_phone_feature: u16,
    /// One Attach outcome comes before any Hmux traffic, or the computer closes
    /// without one: then the phone learns no reason.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach_outcome: bool,
    /// Only echoed by a hub serving context actions for this phone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_load_v1: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HelloError {
    Frame(FrameError),
    /// 상대가 이 빌드가 모르는 판을 말한다.
    UnsupportedVersion {
        found: u16,
    },
}

impl std::fmt::Display for HelloError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(error) => write!(formatter, "{error}"),
            Self::UnsupportedVersion { found } => write!(
                formatter,
                "이 빌드가 말하지 않는 판입니다: {found} (이 빌드는 {HUB_HELLO_VERSION})"
            ),
        }
    }
}

impl std::error::Error for HelloError {}

impl From<FrameError> for HelloError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

/// 폰 쪽: 인사 하나를 프레임으로.
pub fn encode_hello(token: &str) -> Result<Vec<u8>, FrameError> {
    encode_hello_for(token, HubRequest::Catalog)
}

pub fn encode_hello_for(token: &str, request: HubRequest) -> Result<Vec<u8>, FrameError> {
    encode_greeting(token, request, false, false, ListRequest::Whole)
}

/// The phone app's greeting: [`encode_hello_for`] that also asks for the
/// removal notice ([`HubHello::removal_notice`]) and says that the app tells
/// which Hosts it holds ([`HubHello::tells_held_hosts`]) and, for a chat
/// timeline or answer, that it shows diffs ([`HubHello::shows_chat_diffs`])
/// and, for a timeline, that it shows a cloud agent's changes
/// ([`HubHello::shows_cloud_changes`]), says which messages were deleted
/// ([`HubHello::shows_deleted_messages`]) and answers alerts ([`HubHello::answers_chat_alerts`]).
pub fn encode_phone_hello_for(token: &str, request: HubRequest) -> Result<Vec<u8>, FrameError> {
    encode_greeting(token, request, true, false, ListRequest::Whole)
}

/// A composer able to tell the person that a terminal prompt waits.
/// Other writers (including an alert reply) still need a refusal.
///
/// # Errors
/// Returns a framing error for an oversized greeting.
pub fn encode_phone_hello_with_hold(
    token: &str,
    request: HubRequest,
) -> Result<Vec<u8>, FrameError> {
    encode_greeting(token, request, true, true, ListRequest::Whole)
}

/// Only Work opts into changes. Its first read has no mark.
pub fn encode_list_changes(token: &str, mark: Option<&Mark>) -> Result<Vec<u8>, FrameError> {
    encode_greeting(
        token,
        HubRequest::Catalog,
        true,
        false,
        ListRequest::Changes(mark),
    )
}

fn encode_greeting(
    token: &str,
    request: HubRequest,
    from_the_phone_app: bool,
    keep_during_handover: bool,
    list: ListRequest<'_>,
) -> Result<Vec<u8>, FrameError> {
    frame::encode(
        &HubHello {
            hub_hello_version: HUB_HELLO_VERSION,
            shows_turn_failures: from_the_phone_app && request.is_catalog(),
            reads_no_capabilities: from_the_phone_app && request.is_catalog(),
            list_changes: matches!(list, ListRequest::Changes(_)),
            mark: match list {
                ListRequest::Changes(mark) => mark.cloned(),
                ListRequest::Whole => None,
            },
            shows_chat_context: from_the_phone_app
                && matches!(request, HubRequest::AgentChatTimelineV1 { .. }),
            agent_load_v1: (keep_during_handover
                && matches!(request, HubRequest::AgentPromptV1 { .. }))
                || from_the_phone_app
                    && matches!(
                        request,
                        HubRequest::AgentContextV1 { .. }
                            | HubRequest::AgentChatWatchV1 { .. }
                            | HubRequest::ConversationWatchV1 { .. }
                    ),
            shows_chat_diffs: from_the_phone_app
                && matches!(
                    request,
                    HubRequest::AgentChatTimelineV1 { .. }
                        | HubRequest::AgentChatAnswerV1 { .. }
                        | HubRequest::AgentChatAlertAnswerV1 { .. }
                ),
            shows_cloud_changes: from_the_phone_app
                && matches!(request, HubRequest::AgentChatTimelineV1 { .. }),
            shows_deleted_messages: from_the_phone_app
                && matches!(request, HubRequest::AgentChatTimelineV1 { .. }),
            answers_chat_alerts: from_the_phone_app
                && matches!(request, HubRequest::AgentChatTimelineV1 { .. }),
            token: token.to_string(),
            request,
            removal_notice: from_the_phone_app,
            tells_held_hosts: from_the_phone_app,
            sends_server_key: from_the_phone_app,
        },
        MAX_HELLO_BYTES,
    )
}

/// 허브 쪽: 인사를 읽는다. **토큰을 검사하지는 않는다** — 그 판단은 등록된
/// 기기 목록을 아는 쪽의 것이고, 이 크레이트는 그 목록을 모른다.
pub fn read_hello<R: Read>(reader: &mut R) -> Result<HubHello, HelloError> {
    read_versioned(reader)
}

/// 판만 먼저 읽는 조각.
///
/// 이름 없는 필드는 무시된다(serde 기본값). 그래서 이 구조체는 **어떤 판의
/// 문서에서도** 판 번호를 꺼낼 수 있고, 그것이 요점이다 — 엄격한 역직렬화가
/// 먼저 오면 필드가 바뀐 판은 "JSON 이 아닙니다" 로 떨어지고, 판 번호를 둔
/// 이유가 사라진다.
#[derive(Deserialize)]
struct VersionProbe {
    hub_hello_version: u16,
}

/// Reads one document of the greeting: a frame no larger than a greeting, in
/// the version this build speaks.
pub(crate) fn read_versioned<T: serde::de::DeserializeOwned, R: Read>(
    reader: &mut R,
) -> Result<T, HelloError> {
    let payload = frame::read_bytes(reader, MAX_HELLO_BYTES)?;
    let probe: VersionProbe = serde_json::from_slice(&payload)
        .map_err(|_| HelloError::Frame(FrameError::Malformed("Missing version")))?;
    if probe.hub_hello_version != HUB_HELLO_VERSION {
        return Err(HelloError::UnsupportedVersion {
            found: probe.hub_hello_version,
        });
    }
    serde_json::from_slice(&payload)
        .map_err(|_| HelloError::Frame(FrameError::Malformed("Could not read the greeting")))
}

/// 허브 쪽: 받아들였다고 답한다.
pub fn encode_ack(device_id: &str, device_label: &str) -> Result<Vec<u8>, FrameError> {
    encode_ack_for(device_id, device_label, false)
}

pub fn encode_ack_for(
    device_id: &str,
    device_label: &str,
    attach_outcome: bool,
) -> Result<Vec<u8>, FrameError> {
    encode_ack_with_load(device_id, device_label, attach_outcome, false)
}

pub fn encode_ack_with_load(
    device_id: &str,
    device_label: &str,
    attach_outcome: bool,
    agent_load_v1: bool,
) -> Result<Vec<u8>, FrameError> {
    frame::encode(
        &HubHelloAck {
            agent_load_v1,
            attach_outcome,
            hub_hello_version: HUB_HELLO_VERSION,
            device_id: device_id.to_string(),
            device_label: device_label.to_string(),
            newest_phone_feature: NEWEST_PHONE_FEATURE,
        },
        MAX_HELLO_BYTES,
    )
}

/// 폰 쪽: 답을 읽는다.
pub fn read_ack<R: Read>(reader: &mut R) -> Result<HubHelloAck, HelloError> {
    read_versioned(reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_resume_names_the_ended_session_and_one_press() {
        let wire = serde_json::json!({"kind":"resume_session_v1","box_id":"b","workspace_id":"w",
            "session_id":"s","terminal_epoch":"t","agent_id":"a","action_id":"press"});
        let request: HubRequest = serde_json::from_value(wire.clone()).unwrap();
        let framed = encode_hello_for("token", request).unwrap();
        assert_eq!(
            serde_json::to_value(read_hello(&mut framed.as_slice()).unwrap().request).unwrap(),
            wire
        );
    }

    #[test]
    fn answer_reply_cannot_become_an_unfenced_write_after_a_downgrade() {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Older {
            AgentChatSendV1 {},
            AgentPromptV1 {},
            #[serde(other)]
            Unsupported,
        }
        for request in [
            serde_json::json!({"kind":"agent_chat_alert_send_v1", "box_id":"local","agent_id":"agent",
                "interaction_session_id":"i","action_id":"p","text":"hello"}),
            serde_json::json!({"kind":"agent_alert_prompt_v1","box_id":"local","workspace_id":"w","session_id":"s",
                "notice":"t.0123456789abcdef0123456789abcdef","expected_terminal_epoch":"e","text":"hello"}),
        ] {
            let new: HubRequest = serde_json::from_value(request.clone()).unwrap();
            assert!(!format!("{new:?}").contains("hello"));
            assert_eq!(serde_json::to_value(&new).unwrap(), request);
            assert!(matches!(
                serde_json::from_value::<Older>(request).unwrap(),
                Older::Unsupported
            ));
        }
    }

    #[test]
    fn only_the_phones_catalog_greeting_asks_for_turn_failures_and_no_capabilities() {
        let phone = encode_phone_hello_for("token", HubRequest::Catalog).unwrap();
        let old = encode_hello_for("token", HubRequest::Catalog).unwrap();
        let other = encode_phone_hello_for("token", HubRequest::LaunchOffer).unwrap();
        for (frame, expected) in [(phone, Some(true)), (old, None), (other, None)] {
            let hello = read_hello(&mut frame.as_slice()).unwrap();
            let wire = serde_json::to_value(hello).unwrap();
            for field in ["shows_turn_failures", "reads_no_capabilities"] {
                assert_eq!(
                    wire.get(field).and_then(serde_json::Value::as_bool),
                    expected,
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn chat_diffs_and_context_are_opted_in_by_the_phone_greeting_only() {
        for request in agent_chat_requests() {
            let expected = matches!(
                request,
                HubRequest::AgentChatTimelineV1 { .. }
                    | HubRequest::AgentChatAnswerV1 { .. }
                    | HubRequest::AgentChatAlertAnswerV1 { .. }
            );
            let timeline = matches!(request, HubRequest::AgentChatTimelineV1 { .. });
            let phone = encode_phone_hello_for("token", request.clone()).unwrap();
            let old = encode_hello_for("token", request).unwrap();
            for (frame, enabled) in [(old, false), (phone, expected)] {
                let hello = read_hello(&mut frame.as_slice()).unwrap();
                assert_eq!(hello.shows_chat_diffs, enabled);
                let wire = serde_json::to_value(hello).unwrap();
                assert_eq!(
                    wire.get("shows_chat_diffs")
                        .and_then(serde_json::Value::as_bool),
                    enabled.then_some(true)
                );
                assert_eq!(
                    wire.get("shows_chat_context")
                        .and_then(serde_json::Value::as_bool),
                    (enabled && timeline).then_some(true)
                );
            }
        }
    }

    #[test]
    fn only_a_phone_that_reads_a_timeline_says_which_rows_it_draws() {
        for request in agent_chat_requests() {
            let reads = matches!(request, HubRequest::AgentChatTimelineV1 { .. });
            let phone = encode_phone_hello_for("token", request.clone()).unwrap();
            let old = encode_hello_for("token", request).unwrap();
            for (frame, says) in [(old, false), (phone, reads)] {
                let hello = read_hello(&mut frame.as_slice()).unwrap();
                assert_eq!(hello.shows_cloud_changes, says);
                assert_eq!(hello.shows_deleted_messages, says);
                let wire = serde_json::to_value(hello).unwrap();
                assert_eq!(wire.get("shows_cloud_changes").is_some(), says);
                assert_eq!(wire.get("shows_deleted_messages").is_some(), says);
            }
        }
    }

    #[test]
    fn only_the_phones_timeline_greeting_says_it_answers_chat_alerts() {
        for request in agent_chat_requests() {
            let reads = matches!(request, HubRequest::AgentChatTimelineV1 { .. });
            let phone = encode_phone_hello_for("token", request.clone()).unwrap();
            let old = encode_hello_for("token", request).unwrap();
            for (frame, enabled) in [(old, false), (phone, reads)] {
                let hello = read_hello(&mut frame.as_slice()).unwrap();
                assert_eq!(hello.answers_chat_alerts, enabled);
                let wire = serde_json::to_value(hello).unwrap();
                assert_eq!(wire.get("answers_chat_alerts").is_some(), enabled);
            }
        }
    }

    #[test]
    fn hello_round_trips_between_the_two_halves() {
        let framed = encode_hello("token-1").expect("encodes");
        let hello = read_hello(&mut framed.as_slice()).expect("reads");
        assert_eq!(hello.token, "token-1");
        assert_eq!(hello.hub_hello_version, HUB_HELLO_VERSION);
        assert_eq!(hello.request, HubRequest::Catalog);
        assert!(!hello.removal_notice);
    }

    /// Only the phone app asks for removal notices, tells which Hosts it holds
    /// and offers its public key for servers.
    #[test]
    fn only_the_phone_greeting_says_what_the_phone_app_does() {
        let phone = encode_phone_hello_for("token-1", HubRequest::LaunchOffer).expect("encodes");
        let hello = read_hello(&mut phone.as_slice()).expect("reads");
        assert!(hello.removal_notice && hello.tells_held_hosts);
        assert!(hello.sends_server_key);
        for greeting in [
            encode_phone_hello_with_hold("token-1", HubRequest::Catalog),
            encode_list_changes("token-1", None),
        ] {
            assert!(
                read_hello(&mut greeting.unwrap().as_slice())
                    .unwrap()
                    .sends_server_key
            );
        }
        assert_eq!(hello.request, HubRequest::LaunchOffer);

        let other = encode_hello_for("token-1", HubRequest::LaunchOffer).expect("encodes");
        let document: serde_json::Value =
            frame::read(&mut other.as_slice(), MAX_HELLO_BYTES).expect("a frame");
        assert!(document.get("removal_notice").is_none(), "{document}");
        assert!(document.get("tells_held_hosts").is_none(), "{document}");
        assert!(document.get("sends_server_key").is_none());
    }

    /// A greeting from before a field reads as one that did not set it, and a
    /// field this build does not know is skipped. An older hub reads the
    /// phone's greeting that way.
    #[test]
    fn what_the_phone_app_says_of_itself_is_optional_both_ways() {
        let older_phone: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "token": "token-1",
        }))
        .expect("reads");
        assert!(!older_phone.removal_notice && !older_phone.tells_held_hosts);

        let newer_phone: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "token": "token-1",
            "removal_notice": true,
            "a_later_field": 1,
        }))
        .expect("reads");
        // As phone 0.1.13 greets.
        assert!(newer_phone.removal_notice && !newer_phone.tells_held_hosts);
    }

    #[test]
    fn attach_request_round_trips_without_changing_the_auth_boundary() {
        let request = HubRequest::Attach {
            attach_outcome: false,
            writable: true,
            box_id: "gate1".to_string(),
        };
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        let hello = read_hello(&mut framed.as_slice()).expect("reads");
        assert_eq!(hello.token, "token-1");
        assert_eq!(hello.request, request);
    }

    #[test]
    fn a_browsed_folder_launch_is_not_an_old_launch_with_ignored_fields() {
        let request = HubRequest::StartAgentInFolder {
            target_id: "space old-folder".to_string(),
            folder_path: "/Users/me/new-folder".to_string(),
            kind_id: "claude".to_string(),
            action_id: "press-1".to_string(),
            use_worktree: true,
            branch: Some("agent/new-folder".to_string()),
        };
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        let hello = read_hello(&mut framed.as_slice()).expect("reads");

        assert_eq!(hello.request, request);
    }

    #[test]
    fn account_requests_round_trip_and_stay_distinct() {
        let read = HubRequest::SessionAccountsV1 {
            session_id: "session-1".to_string(),
        };
        let switch = HubRequest::SwitchSessionAccountV1 {
            session_id: "session-1".to_string(),
            action_id: "press-1".to_string(),
            account_id: Some("account-spare".to_string()),
            confirm_restart: true,
            confirm_outside_project: None,
        };
        for request in [read, switch] {
            let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    /// A switch that does not say the restart was confirmed is not a
    /// confirmed switch. Absence must read as false, not fail the greeting
    /// (which the phone would show as a revoked pairing).
    #[test]
    fn an_account_switch_without_confirmation_reads_as_unconfirmed() {
        let hello: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "token": "t",
            "request": { "kind": "switch_session_account_v1", "session_id": "s", "action_id": "a" },
        }))
        .expect("reads");
        assert_eq!(
            hello.request,
            HubRequest::SwitchSessionAccountV1 {
                session_id: "s".to_string(),
                action_id: "a".to_string(),
                account_id: None,
                confirm_restart: false,
                confirm_outside_project: None,
            }
        );

        let confirmed = HubRequest::SwitchSessionAccountV1 {
            session_id: "s".to_string(),
            action_id: "a2".to_string(),
            account_id: Some("acct-spare".to_string()),
            confirm_restart: true,
            confirm_outside_project: Some(crate::session_account::OutsideProjectConfirm {
                agent_id: "agent-1".to_string(),
                project_id: "project-1".to_string(),
                project_name: "Client Portal".to_string(),
                set_tag: "v1:abc".to_string(),
            }),
        };
        let framed = encode_hello_for("t", confirmed.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            confirmed
        );
    }

    #[test]
    fn an_agent_setting_round_trips_with_its_kind() {
        let request = HubRequest::SetAgentSettingV1 {
            agent_id: "agent-1".to_string(),
            setting: crate::agent_setting::AgentSetting::NotificationsMuted { muted: true },
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "set_agent_setting_v1",
                "agent_id": "agent-1",
                "setting": { "kind": "notifications_muted", "muted": true },
            })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    /// The attempt and the choice, and nothing else.
    #[test]
    fn a_choice_after_a_fault_names_only_its_attempt() {
        let request = HubRequest::SettleFaultV1 {
            attempt_id: "attempt-1".to_string(),
            go_on: true,
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "settle_fault_v1",
                "attempt_id": "attempt-1",
                "go_on": true,
            })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    #[test]
    fn dismissing_an_unfinished_notice_round_trips() {
        let request = HubRequest::DismissUnfinishedV1 {
            agent_id: "agent-1".to_string(),
            episode: "rest:term:ep1:1".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "dismiss_unfinished_v1",
                "agent_id": "agent-1",
                "episode": "rest:term:ep1:1",
            })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    #[test]
    fn a_read_mark_round_trips_with_its_count_and_turn() {
        let request = HubRequest::MarkAgentReadV1 {
            agent_id: "agent-1".to_string(),
            terminal_epoch: "terminal-1".to_string(),
            read_through: 3,
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "mark_agent_read_v1",
                "agent_id": "agent-1",
                "terminal_epoch": "terminal-1",
                "read_through": 3,
            })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    #[test]
    fn held_hosts_round_trip_and_what_a_newer_phone_adds_costs_no_other_host() {
        let request = HubRequest::HeldHostsV1 {
            hosts: vec![crate::held_hosts::HeldHost {
                box_id: "ssh:build-box".to_string(),
                device_id: "device_0123456789abcdef".to_string(),
            }],
            not_held: vec!["ssh:gpu-box".to_string()],
        };
        let mut written = serde_json::to_value(&request).expect("to value");
        assert_eq!(
            written,
            serde_json::json!({
                "kind": "held_hosts_v1",
                "hosts": [{
                    "box_id": "ssh:build-box",
                    "device_id": "device_0123456789abcdef",
                }],
                "not_held": ["ssh:gpu-box"],
            })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
        written["hosts"][0]["since"] = serde_json::json!(7);
        written["note"] = serde_json::json!("newer");
        // A Host of a shape this build does not know is left out, alone.
        let newer = serde_json::json!({ "box_id": "ssh:other", "account": { "user": "dev" } });
        written["hosts"].as_array_mut().unwrap().push(newer);
        assert_eq!(
            serde_json::from_value::<HubRequest>(written.clone()).expect("reads"),
            request
        );
        // A phone that says nothing of the others, and lists of another shape.
        let nothing = HubRequest::HeldHostsV1 {
            hosts: Vec::new(),
            not_held: Vec::new(),
        };
        let plain = serde_json::json!({ "kind": "held_hosts_v1", "hosts": [] });
        assert_eq!(serde_json::to_value(&nothing).expect("to value"), plain);
        written["hosts"] = serde_json::json!("all");
        written["not_held"] = serde_json::json!("none");
        for read in [plain, written] {
            let read = serde_json::from_value::<HubRequest>(read).expect("reads");
            assert_eq!(read, nothing);
        }
    }

    fn conversation_cursor() -> crate::conversation::ConversationCursor {
        crate::conversation::ConversationCursor {
            terminal_epoch: "terminal-1".to_string(),
            conversation_id: "conversation-1".to_string(),
            turn_completed_count: 2,
            turn_open: true,
            runtime_revision: 9,
            transcript: Some(crate::conversation::TranscriptPosition {
                offset: 4096,
                file: "file-1".to_string(),
            }),
        }
    }

    #[test]
    fn conversation_requests_round_trip_and_stay_distinct() {
        let read = HubRequest::ConversationTranscriptV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            limit: Some(50),
            after: Some(conversation_cursor()),
            person_views: Some(true),
        };
        let prompt = HubRequest::AgentPromptV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            text: "Run the tests again\nand report".to_string(),
            expected_terminal_epoch: "terminal-1".to_string(),
            expected_conversation_id: Some("conversation-1".to_string()),
        };
        let answer = HubRequest::AgentApprovalAnswerV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            expected_terminal_epoch: "terminal-1".to_string(),
            attention_id: "attention-7".to_string(),
            choice: "approve".to_string(),
            shown: Some(crate::allow::AllowShown {
                scope: crate::allow::ALLOW_ONCE.to_string(),
                partial: true,
                rule: None,
                files: false,
                diffs: false,
            }),
        };
        let watch = HubRequest::ConversationWatchV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
        };
        let pick = HubRequest::AgentQuestionAnswerV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            expected_terminal_epoch: "terminal-1".to_string(),
            attention_id: "attention-8".to_string(),
            question: "Which database?".to_string(),
            option: "SQLite".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&pick).expect("to value")["kind"],
            "agent_question_answer_v1"
        );
        assert_eq!(
            serde_json::to_value(&answer).expect("to value")["kind"],
            "agent_approval_answer_v1"
        );
        assert_eq!(
            serde_json::to_value(&watch).expect("to value")["kind"],
            "conversation_watch_v1"
        );
        for request in [read, prompt, answer, pick, watch] {
            let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    /// The names the phone writes on the wire.
    #[test]
    fn conversation_requests_use_their_wire_names() {
        let value = serde_json::to_value(HubRequest::ConversationTranscriptV1 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
            limit: None,
            after: None,
            person_views: None,
        })
        .expect("to value");
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "conversation_transcript_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
            })
        );
        let value = serde_json::to_value(HubRequest::AgentPromptV1 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
            text: "t".to_string(),
            expected_terminal_epoch: "e".to_string(),
            expected_conversation_id: None,
        })
        .expect("to value");
        assert_eq!(value["kind"], "agent_prompt_v1");
        assert!(value.get("expected_conversation_id").is_none());
    }

    /// The image read carries only the session, the conversation it expects
    /// and the image's place, and the longest ids still fit the greeting.
    #[test]
    fn the_image_request_round_trips_within_the_greeting() {
        let request = HubRequest::ConversationImageV1 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
            expected_conversation_id: "c".to_string(),
            record: 81_920,
            index: 2,
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "conversation_image_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
                "expected_conversation_id": "c",
                "record": 81_920,
                "index": 2,
            })
        );
        let id = "i".repeat(256);
        let longest = HubRequest::ConversationImageV1 {
            box_id: id.clone(),
            workspace_id: id.clone(),
            session_id: id.clone(),
            expected_conversation_id: id,
            record: u64::MAX,
            index: u32::MAX,
        };
        for request in [request, longest] {
            let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    /// A pasted picture names its session, the terminal the phone is
    /// attached to and the picture's type and length, never a path or a
    /// name; the longest ids still fit the greeting, and a desktop that
    /// predates it reads it as `Unsupported`, beside the staged file it knows.
    #[test]
    fn a_pasted_picture_round_trips_within_the_greeting() {
        use crate::prompt_image::{
            MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGE_BYTES, PromptImageHeader,
        };
        let request = HubRequest::StageSessionFileV2 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
            expected_terminal_epoch: "t".to_string(),
            image: PromptImageHeader {
                media_type: "image/png".to_string(),
                bytes: 48_213,
            },
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "stage_session_file_v2",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
                "expected_terminal_epoch": "t",
                "image": { "media_type": "image/png", "bytes": 48_213 },
            })
        );
        let id = "i".repeat(256);
        let longest = HubRequest::StageSessionFileV2 {
            box_id: id.clone(),
            workspace_id: id.clone(),
            session_id: id.clone(),
            expected_terminal_epoch: id,
            image: PromptImageHeader {
                media_type: "\"".repeat(MAX_MEDIA_TYPE_BYTES),
                bytes: MAX_PROMPT_IMAGE_BYTES,
            },
        };
        let token = "t".repeat(43);
        for request in [request.clone(), longest] {
            let framed = encode_phone_hello_for(&token, request.clone()).expect("fits");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }

        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum EarlierHubRequest {
            StageSessionFileV1 {
                session_id: String,
            },
            #[serde(other)]
            Unsupported,
        }
        #[derive(Deserialize)]
        struct EarlierHello {
            request: EarlierHubRequest,
        }
        let framed = encode_hello_for("token-1", request).expect("encodes");
        let payload = frame::read_bytes(&mut framed.as_slice(), MAX_HELLO_BYTES).expect("frame");
        let earlier: EarlierHello = serde_json::from_slice(&payload).expect("still reads");
        assert_eq!(earlier.request, EarlierHubRequest::Unsupported);
    }

    /// The attachment read carries only the session, the conversation it
    /// expects and the picture's place, never a path, and the longest ids
    /// still fit the greeting.
    #[test]
    fn the_attachment_request_round_trips_within_the_greeting() {
        let request = HubRequest::ConversationAttachmentV1 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
            expected_conversation_id: "c".to_string(),
            record: 81_920,
            index: 1,
        };
        assert_eq!(
            serde_json::to_value(&request).expect("to value"),
            serde_json::json!({
                "kind": "conversation_attachment_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
                "expected_conversation_id": "c",
                "record": 81_920,
                "index": 1,
            })
        );
        let id = "i".repeat(256);
        let longest = HubRequest::ConversationAttachmentV1 {
            box_id: id.clone(),
            workspace_id: id.clone(),
            session_id: id.clone(),
            expected_conversation_id: id,
            record: u64::MAX,
            index: u32::MAX,
        };
        for request in [request, longest] {
            let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    #[test]
    fn background_work_request_round_trips_and_uses_its_wire_name() {
        let request = HubRequest::AgentBackgroundWorkV1 {
            box_id: "b".to_string(),
            workspace_id: "w".to_string(),
            session_id: "s".to_string(),
        };
        let value = serde_json::to_value(&request).expect("to value");
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "agent_background_work_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
            })
        );
        let back: HubRequest = serde_json::from_value(value).expect("reads back");
        assert_eq!(back, request);
    }

    #[test]
    fn agent_chat_context_is_not_a_timeline_even_for_an_earlier_hub() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum EarlierRequest {
            AgentChatTimelineV1,
            #[serde(other)]
            Unsupported,
        }
        let wire = serde_json::json!({
            "kind": "agent_chat_context_v1", "box_id": "box", "agent_id": "ada"
        });
        let request: HubRequest = serde_json::from_value(wire.clone()).unwrap();
        let frame = encode_phone_hello_for("token", request.clone()).unwrap();
        let hello = read_hello(&mut frame.as_slice()).unwrap();
        assert_eq!(hello.request, request);
        let sent = serde_json::to_value(hello.request).unwrap();
        assert_eq!(sent, wire);
        assert_eq!(
            serde_json::from_value::<EarlierRequest>(sent).unwrap(),
            EarlierRequest::Unsupported
        );
    }

    #[test]
    fn a_separate_request_for_alert_answers() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum EarlierHubRequest {
            AgentChatAnswerV1 {
                box_id: String,
                agent_id: String,
                action_id: String,
                request_id: String,
                answer: crate::agent_chat::AgentChatAnswer,
            },
            #[serde(other)]
            Unsupported,
        }
        #[derive(Deserialize)]
        struct EarlierHello {
            request: EarlierHubRequest,
        }
        let wire = serde_json::json!({
            "kind":"agent_chat_alert_answer_v1", "box_id":"b", "agent_id":"a", "action_id":"press",
            "request_id":"p", "interaction_session_id":"chat-1",
            "answer":{"kind":"permission","allow":false}
        });
        let request: HubRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        let framed = encode_phone_hello_for("token-1", request).unwrap();
        let payload = frame::read_bytes(&mut framed.as_slice(), MAX_HELLO_BYTES).unwrap();
        let earlier: EarlierHello = serde_json::from_slice(&payload).unwrap();
        assert_eq!(earlier.request, EarlierHubRequest::Unsupported);

        let mut card = wire;
        card.as_object_mut()
            .unwrap()
            .remove("interaction_session_id");
        assert!(serde_json::from_value::<HubRequest>(card.clone()).is_err());
        card["kind"] = "agent_chat_answer_v1".into();
        let request: HubRequest = serde_json::from_value(card.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), card);
        assert!(matches!(
            serde_json::from_value::<EarlierHubRequest>(card).unwrap(),
            EarlierHubRequest::AgentChatAnswerV1 { .. }
        ));
    }

    fn agent_chat_requests() -> Vec<HubRequest> {
        vec![
            HubRequest::AgentChatTimelineV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                before: Some(41),
                limit: Some(50),
                person_views: Some(false),
            },
            HubRequest::AgentChatSendV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                action_id: "send-1".to_string(),
                text: "Run the tests\nand report".to_string(),
            },
            HubRequest::AgentChatInterruptV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                action_id: "stop-1".to_string(),
                turn_id: "turn-1".to_string(),
            },
            HubRequest::AgentChatAnswerV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                action_id: "answer-1".to_string(),
                request_id: "request-1".to_string(),
                answer: crate::agent_chat::AgentChatAnswer::Permission {
                    allow: true,
                    shown: Some(crate::allow::AllowShown {
                        scope: "once".to_string(),
                        partial: false,
                        rule: None,
                        files: false,
                        diffs: false,
                    }),
                },
            },
            HubRequest::AgentChatAnswerV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                action_id: "answer-2".to_string(),
                request_id: "request-2".to_string(),
                answer: crate::agent_chat::AgentChatAnswer::Question {
                    answers: [("db".to_string(), "SQLite".to_string())].into(),
                },
            },
            HubRequest::AgentChatAlertAnswerV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
                action_id: "answer-3".to_string(),
                interaction_session_id: "interaction-1".to_string(),
                request_id: "request-1".to_string(),
                answer: crate::agent_chat::AgentChatAnswer::Permission {
                    allow: false,
                    shown: None,
                },
            },
            HubRequest::AgentChatContextV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
            },
            HubRequest::AgentChatWatchV1 {
                box_id: "this-laptop".to_string(),
                agent_id: "agent-1".to_string(),
            },
        ]
    }

    #[test]
    fn agent_chat_requests_round_trip_and_stay_distinct() {
        for request in agent_chat_requests() {
            let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    /// The names the phone writes on the wire.
    #[test]
    fn agent_chat_requests_use_their_wire_names() {
        let kinds: Vec<_> = agent_chat_requests()
            .into_iter()
            .map(|request| serde_json::to_value(request).expect("to value")["kind"].clone())
            .collect();
        assert_eq!(
            kinds,
            [
                "agent_chat_timeline_v1",
                "agent_chat_send_v1",
                "agent_chat_interrupt_v1",
                "agent_chat_answer_v1",
                "agent_chat_answer_v1",
                "agent_chat_alert_answer_v1",
                "agent_chat_context_v1",
                "agent_chat_watch_v1",
            ]
        );
        let value = serde_json::to_value(&agent_chat_requests()[3]).expect("to value");
        assert_eq!(
            value["answer"],
            serde_json::json!({ "kind": "permission", "allow": true, "shown": { "scope": "once" } })
        );
        // What a phone that predates `shown` sends.
        let older: crate::agent_chat::AgentChatAnswer =
            serde_json::from_value(serde_json::json!({ "kind": "permission", "allow": true }))
                .expect("reads");
        assert_eq!(
            older,
            crate::agent_chat::AgentChatAnswer::Permission {
                allow: true,
                shown: None,
            }
        );
        let first = serde_json::to_value(HubRequest::AgentChatTimelineV1 {
            box_id: "b".to_string(),
            agent_id: "a".to_string(),
            before: None,
            limit: None,
            person_views: None,
        })
        .expect("to value");
        assert_eq!(
            first,
            serde_json::json!({ "kind": "agent_chat_timeline_v1", "box_id": "b", "agent_id": "a" })
        );
    }

    /// The longest message a phone may send still fits the greeting.
    #[test]
    fn the_longest_allowed_chat_message_always_fits_the_greeting() {
        use crate::conversation::{MAX_AGENT_PROMPT_BYTES, normalize_agent_prompt};
        let text = "\"".repeat(MAX_AGENT_PROMPT_BYTES);
        assert_eq!(normalize_agent_prompt(&text).as_ref(), Ok(&text));
        let request = HubRequest::AgentChatSendV1 {
            box_id: "i".repeat(256),
            agent_id: "i".repeat(160),
            action_id: "a".repeat(crate::agent_chat::MAX_AGENT_CHAT_ACTION_ID_BYTES),
            text,
        };
        let framed = encode_phone_hello_for(&"t".repeat(43), request.clone()).expect("fits");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    /// A first read carries neither limit nor cursor; a prompt that does not
    /// name a conversation accepts the current one. Absence must not fail the
    /// greeting, which the phone would show as a revoked pairing.
    #[test]
    fn conversation_requests_without_optional_fields_read_as_defaults() {
        let hello: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "token": "t",
            "request": {
                "kind": "conversation_transcript_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
            },
        }))
        .expect("reads");
        assert_eq!(
            hello.request,
            HubRequest::ConversationTranscriptV1 {
                box_id: "b".to_string(),
                workspace_id: "w".to_string(),
                session_id: "s".to_string(),
                limit: None,
                after: None,
                person_views: None,
            }
        );
        let hello: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "token": "t",
            "request": {
                "kind": "agent_prompt_v1",
                "box_id": "b",
                "workspace_id": "w",
                "session_id": "s",
                "text": "hi",
                "expected_terminal_epoch": "e",
            },
        }))
        .expect("reads");
        assert_eq!(
            hello.request,
            HubRequest::AgentPromptV1 {
                box_id: "b".to_string(),
                workspace_id: "w".to_string(),
                session_id: "s".to_string(),
                text: "hi".to_string(),
                expected_terminal_epoch: "e".to_string(),
                expected_conversation_id: None,
            }
        );
    }

    /// A desktop built before these requests still answers them the way it
    /// answers every question it does not know: `Unsupported`, which it
    /// closes on after the greeting without writing anything.
    #[test]
    fn a_desktop_that_predates_the_conversation_requests_reads_them_as_unsupported() {
        /// The request enum as a build before these variants had it, cut
        /// down to what the decision depends on: tagged by `kind`, with the
        /// `serde(other)` catch-all.
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum EarlierHubRequest {
            Catalog,
            Attach {
                writable: bool,
                box_id: String,
            },
            SessionAccountsV1 {
                session_id: String,
            },
            #[serde(other)]
            Unsupported,
        }
        #[derive(Deserialize)]
        struct EarlierHello {
            request: EarlierHubRequest,
        }

        for request in [
            HubRequest::SecretV1,
            // Not an account switch either (#2857).
            HubRequest::MoveToProviderV1 {
                session_id: "session-1".to_string(),
                action_id: "press-1".to_string(),
                agent_id: "agent-1".to_string(),
                from_provider: "claude".to_string(),
                to_provider: "codex".to_string(),
                account_id: None,
            },
            HubRequest::ConversationTranscriptV1 {
                box_id: "this-laptop".to_string(),
                workspace_id: "workspace-1".to_string(),
                session_id: "session-1".to_string(),
                limit: Some(20),
                after: Some(conversation_cursor()),
                person_views: Some(true),
            },
            HubRequest::AgentPromptV1 {
                box_id: "this-laptop".to_string(),
                workspace_id: "workspace-1".to_string(),
                session_id: "session-1".to_string(),
                text: "hi".to_string(),
                expected_terminal_epoch: "terminal-1".to_string(),
                expected_conversation_id: None,
            },
            HubRequest::AgentBackgroundWorkV1 {
                box_id: "this-laptop".to_string(),
                workspace_id: "workspace-1".to_string(),
                session_id: "session-1".to_string(),
            },
            prompt_with_images("hi", 1),
        ]
        .into_iter()
        .chain(agent_chat_requests())
        {
            let framed = encode_hello_for("token-1", request).expect("encodes");
            let payload =
                frame::read_bytes(&mut framed.as_slice(), MAX_HELLO_BYTES).expect("frame");
            let earlier: EarlierHello = serde_json::from_slice(&payload).expect("still reads");
            assert_eq!(earlier.request, EarlierHubRequest::Unsupported);
        }
    }

    /// The exported limit is a promise: the longest allowed prompt, written in
    /// the worst way JSON escapes it, still fits the greeting next to a real
    /// device token and ids at their 256-byte bound.
    #[test]
    fn the_longest_allowed_prompt_always_fits_the_greeting() {
        use crate::conversation::{MAX_AGENT_PROMPT_BYTES, normalize_agent_prompt};
        let id = "i".repeat(256);
        // Quotes escape to two bytes, the most an allowed character costs.
        let text = "\"".repeat(MAX_AGENT_PROMPT_BYTES);
        assert_eq!(normalize_agent_prompt(&text).as_ref(), Ok(&text));
        let request = HubRequest::AgentPromptV1 {
            box_id: id.clone(),
            workspace_id: id.clone(),
            session_id: id.clone(),
            text,
            expected_terminal_epoch: id.clone(),
            expected_conversation_id: Some(id),
        };
        // A device token is 32 random bytes, URL-safe base64 without padding.
        let token = "t".repeat(43);
        let framed = encode_phone_hello_for(&token, request.clone()).expect("fits the greeting");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    /// A prompt longer than the greeting can hold fails on the phone, before
    /// a byte is sent, rather than being cut or silently dropped.
    #[test]
    fn a_prompt_that_does_not_fit_the_greeting_is_refused_before_sending() {
        let request = HubRequest::AgentPromptV1 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            text: "x".repeat(MAX_HELLO_BYTES),
            expected_terminal_epoch: "terminal-1".to_string(),
            expected_conversation_id: None,
        };
        assert!(matches!(
            encode_hello_for("token-1", request),
            Err(FrameError::OutOfRange { .. })
        ));
    }

    fn prompt_with_images(text: &str, count: usize) -> HubRequest {
        HubRequest::AgentPromptV2 {
            box_id: "this-laptop".to_string(),
            workspace_id: "workspace-1".to_string(),
            session_id: "session-1".to_string(),
            text: text.to_string(),
            expected_terminal_epoch: "terminal-1".to_string(),
            expected_conversation_id: Some("conversation-1".to_string()),
            images: vec![
                crate::prompt_image::PromptImageHeader {
                    media_type: "image/jpeg".to_string(),
                    bytes: 182_044,
                };
                count
            ],
        }
    }

    /// A prompt with pictures names each picture's type and length on the
    /// wire, never a path or a name.
    #[test]
    fn a_prompt_with_pictures_round_trips_under_its_own_name() {
        let request = prompt_with_images("", 2);
        let value = serde_json::to_value(&request).expect("to value");
        assert_eq!(value["kind"], "agent_prompt_v2");
        assert_eq!(
            value["images"][0],
            serde_json::json!({ "media_type": "image/jpeg", "bytes": 182_044 })
        );
        let framed = encode_hello_for("token-1", request.clone()).expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    /// The longest allowed words beside the most pictures, the words written
    /// in the worst way JSON escapes them, still fit the greeting: the
    /// pictures themselves follow it.
    #[test]
    fn the_longest_prompt_with_pictures_fits_the_greeting() {
        use crate::conversation::MAX_AGENT_PROMPT_BYTES;
        use crate::prompt_image::{MAX_PROMPT_IMAGE_BYTES, MAX_PROMPT_IMAGES, PromptImageHeader};
        let id = "i".repeat(256);
        let request = HubRequest::AgentPromptV2 {
            box_id: id.clone(),
            workspace_id: id.clone(),
            session_id: id.clone(),
            text: "\"".repeat(MAX_AGENT_PROMPT_BYTES),
            expected_terminal_epoch: id.clone(),
            expected_conversation_id: Some(id),
            images: vec![
                PromptImageHeader {
                    media_type: "image/webp".to_string(),
                    bytes: MAX_PROMPT_IMAGE_BYTES,
                };
                MAX_PROMPT_IMAGES
            ],
        };
        let token = "t".repeat(43);
        let framed = encode_phone_hello_for(&token, request.clone()).expect("fits the greeting");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }

    #[test]
    fn ack_round_trips_between_the_two_halves() {
        let framed = encode_ack("device-1", "내 아이폰").expect("encodes");
        let ack = read_ack(&mut framed.as_slice()).expect("reads");
        assert_eq!(
            ack,
            HubHelloAck {
                agent_load_v1: false,
                attach_outcome: false,
                hub_hello_version: HUB_HELLO_VERSION,
                device_id: "device-1".to_string(),
                device_label: "내 아이폰".to_string(),
                newest_phone_feature: NEWEST_PHONE_FEATURE,
            }
        );
    }

    /// The newest phone feature is optional both ways: a hub that predates
    /// it says nothing, which reads as 0, below every phone that knows it;
    /// and a phone that predates it reads the acknowledgement as before.
    #[test]
    fn the_newest_phone_feature_is_optional_both_ways() {
        let older_hub = frame::encode(
            &serde_json::json!({
                "hub_hello_version": HUB_HELLO_VERSION,
                "device_id": "device-1",
                "device_label": "Phone",
            }),
            MAX_HELLO_BYTES,
        )
        .expect("encodes");
        assert_eq!(
            read_ack(&mut older_hub.as_slice())
                .expect("reads")
                .newest_phone_feature,
            0
        );

        #[derive(Deserialize)]
        struct OlderPhoneAck {
            hub_hello_version: u16,
            device_id: String,
        }
        let current = encode_ack("device-1", "Phone").expect("encodes");
        let read: OlderPhoneAck = read_versioned(&mut current.as_slice()).expect("reads");
        assert_eq!(
            (read.hub_hello_version, read.device_id.as_str()),
            (HUB_HELLO_VERSION, "device-1")
        );
    }

    #[test]
    fn rejects_a_version_this_build_does_not_speak() {
        let framed = frame::encode(
            &HubHello {
                hub_hello_version: HUB_HELLO_VERSION + 1,
                token: "token-1".to_string(),
                request: HubRequest::Catalog,
                removal_notice: false,
                tells_held_hosts: false,
                sends_server_key: false,
                shows_turn_failures: false,
                reads_no_capabilities: false,
                list_changes: false,
                mark: None,
                shows_chat_diffs: false,
                shows_chat_context: false,
                shows_cloud_changes: false,
                shows_deleted_messages: false,
                answers_chat_alerts: false,
                agent_load_v1: false,
            },
            MAX_HELLO_BYTES,
        )
        .expect("encodes");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect_err("unsupported"),
            HelloError::UnsupportedVersion {
                found: HUB_HELLO_VERSION + 1
            }
        );
    }

    #[test]
    fn ack_rejects_a_version_this_build_does_not_speak() {
        let framed = frame::encode(
            &HubHelloAck {
                agent_load_v1: false,
                attach_outcome: false,
                hub_hello_version: HUB_HELLO_VERSION + 1,
                device_id: "device-1".to_string(),
                device_label: "내 아이폰".to_string(),
                newest_phone_feature: NEWEST_PHONE_FEATURE,
            },
            MAX_HELLO_BYTES,
        )
        .expect("encodes");
        assert!(matches!(
            read_ack(&mut framed.as_slice()),
            Err(HelloError::UnsupportedVersion { .. })
        ));
    }

    /// 토큰이 `Debug` 로 새지 않는다는 것.
    #[test]
    fn debug_withholds_the_token() {
        let hello = HubHello {
            hub_hello_version: HUB_HELLO_VERSION,
            token: "s3cret-token".to_string(),
            request: HubRequest::Attach {
                attach_outcome: false,
                writable: true,
                box_id: "this-laptop".to_string(),
            },
            removal_notice: true,
            tells_held_hosts: true,
            sends_server_key: false,
            shows_turn_failures: false,
            reads_no_capabilities: false,
            list_changes: false,
            mark: None,
            shows_chat_diffs: false,
            shows_chat_context: false,
            shows_cloud_changes: false,
            shows_deleted_messages: false,
            answers_chat_alerts: false,
            agent_load_v1: false,
        };
        let rendered = format!("{hello:?}");
        assert!(!rendered.contains("s3cret-token"), "{rendered}");
    }

    /// 모르는 질문은 깨진 문서가 아니다.
    ///
    /// Before this variant, a newer phone asking an older laptop a new question
    /// sent a document the laptop read as broken, and the laptop ended the
    /// connection without a byte: the phone could only say that it could not
    /// connect, when that laptop just did not know the question yet.
    #[test]
    fn a_question_this_build_does_not_know_is_read_as_unsupported() {
        let hello: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "device": { "device_id": "d-1", "device_label": "폰", "public_key": "k" },
            "token": "t",
            // 이 빌드가 모르는 이름이어야 한다. 언젠가 배울 이름을 쓰면, 그
            // 이름을 배우는 날 이 시험은 "모르는 질문" 을 시험하지 않게 된다.
            "request": { "kind": "a_question_from_a_later_build", "whatever": true },
        }))
        .expect("모르는 질문도 문서는 읽힌다");

        assert_eq!(hello.request, HubRequest::Unsupported);
    }

    /// 아는 질문은 그대로 읽힌다 — 위의 갈래가 모든 것을 삼키면 안 된다.
    #[test]
    fn a_question_this_build_knows_is_still_itself() {
        let hello: HubHello = serde_json::from_value(serde_json::json!({
            "hub_hello_version": HUB_HELLO_VERSION,
            "device": { "device_id": "d-1", "device_label": "폰", "public_key": "k" },
            "token": "t",
            "request": { "kind": "attach", "writable": true, "box_id": "b-1" },
        }))
        .expect("아는 질문");

        assert_eq!(
            hello.request,
            HubRequest::Attach {
                attach_outcome: false,
                writable: true,
                box_id: "b-1".to_string()
            }
        );
    }

    /// A registration crosses as the phone wrote it, grant bytes included,
    /// and fits the greeting's bound with the longest token and claims.
    #[test]
    fn a_push_registration_round_trips_within_the_greeting_bound() {
        use crate::push::{
            ApnsEnvironment, MAX_GRANT_CLAIMS_BYTES, MAX_GRANT_SIGNATURE_BYTES, PushGrant,
            PushLanguage, PushPreference, PushRegistration, PushSubscription,
        };
        let mut key = vec![0x04];
        key.extend([7; 64]);
        let registration = PushRegistration {
            subscription: PushSubscription {
                token: "ab".repeat(256).try_into().unwrap(),
                environment: ApnsEnvironment::Production,
                preference: PushPreference::All,
                language: PushLanguage::Ko,
            },
            grant: PushGrant::new(
                key,
                vec![b'x'; MAX_GRANT_CLAIMS_BYTES],
                vec![1; MAX_GRANT_SIGNATURE_BYTES],
            )
            .unwrap(),
        };
        for request in [
            HubRequest::UpdatePushSubscriptionV2 {
                registration: Some(registration),
            },
            HubRequest::UpdatePushSubscriptionV2 { registration: None },
        ] {
            let framed =
                encode_phone_hello_for("token-1", request.clone()).expect("fits the bound");
            assert_eq!(
                read_hello(&mut framed.as_slice()).expect("reads").request,
                request
            );
        }
    }

    #[test]
    fn remove_agent_round_trips_within_the_greeting_bound() {
        let request = HubRequest::RemoveAgentV1 {
            agent_id: "agent-dead-1".to_string(),
            action_id: "remove-1".to_string(),
        };
        let framed = encode_phone_hello_for("token-1", request.clone()).expect("fits the bound");
        assert_eq!(
            read_hello(&mut framed.as_slice()).expect("reads").request,
            request
        );
    }
}

#[cfg(test)]
mod attach_tests {
    use super::*;

    fn bytes(body: &str) -> Vec<u8> {
        frame::encode_bytes(body.as_bytes(), MAX_HELLO_BYTES).unwrap()
    }

    #[test]
    fn attach_outcome_is_optional_on_both_greetings() {
        #[derive(Deserialize)]
        struct OlderHello {
            request: OlderRequest,
        }
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OlderRequest {
            Attach {
                writable: bool,
                box_id: String,
            },
            #[serde(other)]
            Unsupported,
        }
        let old = bytes(
            r#"{"hub_hello_version":2,"token":"t","request":{"kind":"attach","writable":true,"box_id":"b"}}"#,
        );
        let new = bytes(
            r#"{"hub_hello_version":2,"token":"t","request":{"kind":"attach","writable":true,"box_id":"b","attach_outcome":true}}"#,
        );
        let old_request = read_hello(&mut old.as_slice()).unwrap().request;
        let new_request = read_hello(&mut new.as_slice()).unwrap().request;
        assert_ne!(old_request, new_request);
        assert_eq!(encode_hello_for("t", old_request).unwrap(), old);
        let sent = encode_hello_for("t", new_request).unwrap();
        assert_eq!(sent, new);
        let earlier: OlderHello = frame::read(&mut sent.as_slice(), MAX_HELLO_BYTES).unwrap();
        assert!(
            matches!(earlier.request, OlderRequest::Attach { writable: true, box_id } if box_id == "b")
        );
    }

    #[test]
    fn attach_outcome_requires_an_explicit_acknowledgement() {
        let old = bytes(&format!(
            r#"{{"hub_hello_version":2,"device_id":"d","device_label":"p","newest_phone_feature":{NEWEST_PHONE_FEATURE}}}"#
        ));
        let new = bytes(&format!(
            r#"{{"hub_hello_version":2,"device_id":"d","device_label":"p","newest_phone_feature":{NEWEST_PHONE_FEATURE},"attach_outcome":true}}"#
        ));
        assert_eq!(encode_ack("d", "p").unwrap(), old);
        let ack = read_ack(&mut new.as_slice()).unwrap();
        assert_ne!(read_ack(&mut old.as_slice()).unwrap(), ack);
        assert_eq!(frame::encode(&ack, MAX_HELLO_BYTES).unwrap(), new);
    }

    #[test]
    fn person_views_has_three_states_and_stays_compatible_both_ways() {
        #[derive(Debug, Deserialize, PartialEq)]
        struct OlderHello {
            request: OlderRequest,
        }
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OlderRequest {
            AgentChatTimelineV1 {
                box_id: String,
                agent_id: String,
                #[serde(default)]
                before: Option<u64>,
                #[serde(default)]
                limit: Option<u32>,
            },
            ConversationTranscriptV1 {
                box_id: String,
                workspace_id: String,
                session_id: String,
                #[serde(default)]
                limit: Option<u32>,
                #[serde(default)]
                after: Option<crate::conversation::ConversationCursor>,
            },
            #[serde(other)]
            Unsupported,
        }

        // Absent (older phone) -> None; true -> Some(true); false -> Some(false).
        for (state, expected_field) in [
            (None, None),
            (Some(true), Some(true)),
            (Some(false), Some(false)),
        ] {
            let timeline = HubRequest::AgentChatTimelineV1 {
                box_id: "b".to_string(),
                agent_id: "a".to_string(),
                before: None,
                limit: Some(8),
                person_views: state,
            };
            let wire = serde_json::to_value(&timeline).unwrap();
            assert_eq!(
                wire.get("person_views"),
                expected_field.map(serde_json::Value::Bool).as_ref()
            );
            let framed = encode_phone_hello_for("token-1", timeline.clone()).unwrap();
            assert_eq!(
                read_hello(&mut framed.as_slice()).unwrap().request,
                timeline
            );
            let earlier: OlderHello = frame::read(&mut framed.as_slice(), MAX_HELLO_BYTES).unwrap();
            assert_eq!(
                earlier.request,
                OlderRequest::AgentChatTimelineV1 {
                    box_id: "b".to_string(),
                    agent_id: "a".to_string(),
                    before: None,
                    limit: Some(8),
                }
            );

            let transcript = HubRequest::ConversationTranscriptV1 {
                box_id: "b".to_string(),
                workspace_id: "w".to_string(),
                session_id: "s".to_string(),
                limit: Some(0),
                after: None,
                person_views: state,
            };
            let wire = serde_json::to_value(&transcript).unwrap();
            assert_eq!(
                wire.get("person_views"),
                expected_field.map(serde_json::Value::Bool).as_ref()
            );
            let framed = encode_phone_hello_for("token-1", transcript.clone()).unwrap();
            assert_eq!(
                read_hello(&mut framed.as_slice()).unwrap().request,
                transcript
            );
            let earlier: OlderHello = frame::read(&mut framed.as_slice(), MAX_HELLO_BYTES).unwrap();
            assert_eq!(
                earlier.request,
                OlderRequest::ConversationTranscriptV1 {
                    box_id: "b".to_string(),
                    workspace_id: "w".to_string(),
                    session_id: "s".to_string(),
                    limit: Some(0),
                    after: None,
                }
            );
        }

        // An older phone omits `person_views` completely.
        let older_timeline = bytes(
            r#"{"hub_hello_version":2,"token":"t","request":{"kind":"agent_chat_timeline_v1","box_id":"b","agent_id":"a","limit":60}}"#,
        );
        assert_eq!(
            read_hello(&mut older_timeline.as_slice()).unwrap().request,
            HubRequest::AgentChatTimelineV1 {
                box_id: "b".to_string(),
                agent_id: "a".to_string(),
                before: None,
                limit: Some(60),
                person_views: None,
            }
        );
    }
}

#[cfg(test)]
mod agent_load_tests {
    use super::*;

    #[test]
    fn a_terminal_prompt_explicitly_opts_in_to_waiting() {
        let request = HubRequest::AgentPromptV1 {
            box_id: "b".into(),
            session_id: "s".into(),
            workspace_id: "w".into(),
            text: "fixture".into(),
            expected_terminal_epoch: "t".into(),
            expected_conversation_id: None,
        };
        let old = encode_phone_hello_for("t", request.clone()).unwrap();
        let opted = encode_phone_hello_with_hold("t", request).unwrap();
        assert!(!read_hello(&mut old.as_slice()).unwrap().agent_load_v1);
        assert!(read_hello(&mut opted.as_slice()).unwrap().agent_load_v1);
    }

    #[test]
    fn an_older_phone_never_negotiates_agent_load() {
        let bytes = encode_hello_for(
            "t",
            HubRequest::AgentChatWatchV1 {
                box_id: "b".into(),
                agent_id: "a".into(),
            },
        )
        .unwrap();
        let hello = read_hello(&mut bytes.as_slice()).unwrap();
        assert_eq!(
            serde_json::to_value(hello).unwrap().get("agent_load_v1"),
            None
        );
        let ack = encode_ack("d", "p").unwrap();
        assert_eq!(
            serde_json::to_value(read_ack(&mut ack.as_slice()).unwrap())
                .unwrap()
                .get("agent_load_v1"),
            None
        );
    }

    #[test]
    fn an_older_hub_does_not_offer_agent_load() {
        let bytes = encode_phone_hello_for(
            "t",
            HubRequest::AgentChatWatchV1 {
                box_id: "b".into(),
                agent_id: "a".into(),
            },
        )
        .unwrap();
        let hello = read_hello(&mut bytes.as_slice()).unwrap();
        assert_eq!(serde_json::to_value(hello).unwrap()["agent_load_v1"], true);
        let old: HubHelloAck = serde_json::from_value(serde_json::json!({
            "hub_hello_version":2, "device_id":"d", "device_label":"p"
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(old).unwrap().get("agent_load_v1"),
            None
        );
    }

    #[test]
    fn both_watches_keep_the_same_change_and_clear() {
        use crate::{agent_chat, conversation};
        let load = serde_json::json!({
            "can_handover":true, "can_compact":true,
            "line":{"episode":"c:1","held_up_seconds":3300}
        });
        for value in [load, serde_json::Value::Null] {
            let chat = serde_json::json!({"hub_agent_chat_version":agent_chat::HUB_AGENT_CHAT_VERSION,
                "signal":"changed", "agent_load":value});
            let event: agent_chat::HubAgentChatWatchEvent =
                serde_json::from_value(chat.clone()).unwrap();
            assert_eq!(serde_json::to_value(event).unwrap(), chat);
            let terminal = serde_json::json!({"hub_conversation_version":conversation::HUB_CONVERSATION_VERSION,
                "signal":"changed", "agent_load":value});
            let event: conversation::HubConversationWatchEvent =
                serde_json::from_value(terminal.clone()).unwrap();
            assert_eq!(serde_json::to_value(event).unwrap(), terminal);
        }
    }

    #[test]
    fn agent_load_press_carries_a_key_or_an_episode() {
        for (action, field) in [
            ("handover", "action_id"),
            ("compact", "action_id"),
            ("cancel", "episode"),
            ("resend", "episode"),
            ("dismiss", "episode"),
        ] {
            let wire = serde_json::json!({"kind":"agent_context_v1", "box_id":"b", "agent_id":"a",
                "request":{"action":action, (field):"k"}});
            let request: HubRequest = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), wire);
        }
    }
}
