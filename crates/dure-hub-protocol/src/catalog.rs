//! 폰이 알아도 되는 것의 **허용 목록**.
//!
//! `SessionDescriptor` 를 통째로 직렬화하지 않고 필드를 하나씩 옮겨 적는다.
//! 그 옮겨 적는 함수(`entry_from`)는 hmux 를 아는 쪽(`src-tauri`)에 남고, 여기에는
//! **나가는 문서의 모양**만 있다 — 폰도 같은 모양을 읽어야 하고, 폰은 hmux 의
//! 서술자 타입을 링크하지 않는다.
//!
//! 나가지 않는 것: `capability_token`, 소켓 경로, pid. 그 셋이 여기 없는 것이
//! 이 파일의 요점이다.

use crate::frame::{self, FrameError, MAX_CATALOG_BYTES};
use crate::offer::HostMachine;
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// 이 문서의 판. 폰은 모르는 판을 거부한다.
///
/// 필드를 더할 때 올린다. 올리지 않으면 옛 폰이 모르는 필드를 무시한 채 그리고,
/// 그 화면은 "이 기능이 없는 것" 과 "이 폰이 낡은 것" 을 구별하지 못한다.
///
/// 2 판에서 더해진 것: `layout` — 사용자가 앱에서 만든 묶음 전체. `Option` 이라
/// 1 판을 읽던 폰이 깨지지는 않지만, 그 폰은 묶음 없이 그린다는 사실을 화면이
/// 알아야 하므로 판을 올린다.
///
/// 3 판에서 더해진 것: `display_title` — 노트북 사이드바에 보이는 세션 이름.
///
/// 5 판에서 더해진 것: `SessionPlacement.branch` — 그 세션이 올라앉은 git 브랜치.
/// hmux 세션 서술자에도 `branch` 자리는 있지만 생산 지점 두 곳이 모두 `None` 을
/// 넣는다(`unix_runtime.rs`, `windows_runtime.rs`) — 거기 실으면 모든 폰에 `null`
/// 이 간다. 브랜치를 아는 것은 노트북 앱이고, 그 앱이 이미 데스크탑·프로젝트를
/// 이 길로 밀어넣고 있으므로 같은 길에 얹는다.
pub const HUB_CATALOG_VERSION: u16 = 5;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubCatalogEntry {
    pub session_id: String,
    pub session_name: Option<String>,
    #[serde(default)]
    pub display_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<SessionPresentation>,
    pub workspace_id: String,
    /// hmux 가 붙인 직렬화 이름을 그대로 담는다. 이름을 정하는 곳이 hmux 하나로
    /// 남아야 하므로 여기서 열거형으로 좁히지 않는다.
    pub session_class: String,
    pub lifecycle: String,
    pub provider_id: String,
    pub runner_principal: String,
    pub runner_instance: String,
    pub channel_epoch: String,
    pub host_instance_id: String,
    pub terminal_epoch: String,
    /// What the session's Host negotiates. Empty for a phone that reads none
    /// ([`HubHello::reads_no_capabilities`](crate::hello::HubHello)), never
    /// left out: every phone so far fails on a row without the field.
    pub capabilities: Vec<String>,
    /// 이 세션이 무엇을 실행하도록 띄워졌는지, 이름만.
    ///
    /// 인자는 담지 않는다 — 명령줄에는 비밀이 산다. 그리고 *띄워질 때*의
    /// 사실이라, 셸로 시작해 나중에 ssh 를 친 세션은 여전히 셸로 읽힌다.
    #[serde(default)]
    pub launch_program: Option<String>,
    /// This desktop answers `ConversationTranscriptV1` and `AgentPromptV1`
    /// for this session: a local managed Claude Code or Codex agent.
    ///
    /// Absent from older desktops, for shells and for remote sessions, so it
    /// doubles as that capability and a phone never offers a chat the
    /// computer cannot serve. Optional like `presentation`, so an older phone
    /// ignores it and the catalog version stays. Whether the agent has
    /// reported its conversation yet is answered by the request itself
    /// (`conversation_unknown`): knowing it here would probe every session on
    /// every catalog read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conversation: bool,
    /// This desktop answers `AgentBackgroundWorkV1` for this session. Its own
    /// flag rather than implied by `conversation`, so a phone never asks a
    /// desktop that predates the request, which would close without a word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_work: bool,
    /// This desktop answers `AgentApprovalAnswerV1` for this session: the
    /// chat may show a pending approval's buttons. Its own flag, so a phone
    /// never sends the answer to a desktop that predates it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approval_answer: bool,
    /// This desktop answers `AgentQuestionAnswerV1` for this session: the
    /// chat may show the options of a question that takes one as buttons. Its
    /// own flag, so a phone never sends the answer to a desktop that predates
    /// it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question_answer: bool,
    /// This desktop answers `ConversationWatchV1` for this session and reads
    /// what its transcript appended since a cursor's position: while the
    /// agent works, the chat may follow the transcript as it is written
    /// instead of once per turn. Its own flag, so a phone never opens a watch
    /// on a desktop that predates it, which would close without a word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conversation_watch: bool,
    /// This desktop asks the session's Host to take an `AgentPromptV1`
    /// during a turn too, as typed input: the provider's prompt takes input
    /// while it works and the Host negotiates that. The Host still admits
    /// or refuses each prompt. Its own flag, so a phone never sends during a
    /// turn to a desktop whose answer would only be `not_idle`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt_while_working: bool,
    /// This desktop answers `AgentPromptV2` for this session: a prompt may
    /// carry pictures, which the desktop saves where the session's program
    /// reads them (#1749). Its own flag, so a phone never sends pictures to a
    /// desktop that predates it, which would close without a word, and offers
    /// no way to attach one there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompt_images: bool,
    /// This desktop answers `StageSessionFileV2` for this session: a picture
    /// pasted into its terminal is saved by the desktop itself and handed to
    /// the session's process (#1779), with or without its app window open.
    /// Its own flag, so a phone never sends one to a desktop that predates
    /// it, which would close without a word; there the phone stages its paste
    /// with `StageSessionFileV1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paste_images: bool,
    /// This hub raises the read mark of the row's agent (`MarkAgentReadV1`,
    /// #2056) on the backend that hosts it, so what the person reads on the
    /// phone counts on the desktop too. Set by a hub its own backend hosts,
    /// for its own box's agents. Its own flag, so a phone never sends a
    /// mark to a hub that predates it, which would close without a word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mark_read: bool,
    /// This session's Host ended, and this desktop answers
    /// `ConversationTranscriptV1`, and the image requests of its answers,
    /// from the last conversation it recorded for the session's agent, read
    /// only
    /// (#844): it takes no prompt, and nothing in it moves. Whether a record
    /// exists is answered by the request itself (`conversation_unknown`), as
    /// for `conversation`. Its own flag, so a phone never opens an ended
    /// session on a desktop that predates it, which answers `unavailable`;
    /// absent there, and for remote sessions, an older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub last_conversation: bool,
    /// The backend can resume this exact ended conversation without a desktop screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume_session: bool,
    /// What the Host recorded when this session's provider exited on its
    /// own, copied from the session descriptor in `entry_from`, or for a
    /// session on a server from that server's listing. It is an Hmux fact,
    /// so it reaches the phone whether or not the desktop's screen is
    /// running. A stop someone asked for leaves none. Absent from older
    /// desktops and from servers whose `hmux` predates the failure listing;
    /// an older phone ignores it, so the catalog version stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<SessionFailureSummary>,
    /// 이 세션이 어느 상자에 있는지. 허브가 여러 상자를 합쳐 보여주므로, 폰은
    /// 같은 목록에서 노트북 세션과 서버 세션을 구별할 수 있어야 한다.
    pub box_id: String,
    pub box_label: String,
}

// An unreadable observation must not cost the phone the rest of the catalog.
fn progress_flag<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    Ok(serde_json::Value::deserialize(input)?.as_bool())
}

/// A fact that is only ever told as `true`: any other value tells nothing,
/// and must not cost the phone the rest of the catalog either.
fn told_true<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    Ok(progress_flag(input)?.filter(|told| *told))
}

fn readable_note<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(input)?).ok())
}

/// The one pull request this computer chose for the agent's menu. The state
/// is a word so an older phone can still open a pull request in a new state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPullRequest {
    pub number: u64,
    pub url: String,
    pub state: String,
    pub checks_failed: bool,
}

fn readable_pull_request<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<SessionPullRequest>, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    if !value.is_object() {
        return Ok(None);
    }
    Ok(serde_json::from_value::<SessionPullRequest>(value)
        .ok()
        .filter(|pr| {
            pr.number > 0
                && !pr.state.trim().is_empty()
                && pr
                    .url
                    .strip_prefix("https://")
                    .is_some_and(|address| !address.trim().is_empty())
        }))
}

fn program_report<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    use crate::notice::{MAX_NOTICE_CODE_POINTS, is_unseen_character};
    let serde_json::Value::String(text) = serde_json::Value::deserialize(input)? else {
        return Ok(None);
    };
    // Match programReport on the desktop, including the cut at a whole code point.
    let mut line = Vec::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !line.is_empty() && line.last() != Some(&' ') {
                line.push(' ');
            }
        } else if matches!(ch, '\u{fe0e}' | '\u{fe0f}')
            && (line.is_empty() || line.last() == Some(&' '))
        {
            // A selector with nothing to style is invisible on its own.
            continue;
        } else if !ch.is_control()
            && !is_unseen_character(ch)
            && !matches!(
                // Keep text and emoji style (FE0E, FE0F). Drop other selectors and blanks
                // in the desktop's isUnsafeDisplayCharacter (visibleText.ts).
                u32::from(ch),
                0x600..=0x605 | 0x6dd | 0x70f | 0x890..=0x891 | 0x8e2 | 0xfe00..=0xfe0d
                    | 0x110bd | 0x110cd | 0x13430..=0x1343f | 0xe0100..=0xe01ef
                    | 0xe00 | 0x181a..=0x181f | 0x1879..=0x187f | 0x18ab..=0x18af
                    | 0xa48d..=0xa48f | 0xfa2e..=0xfa2f | 0xfb0f | 0xff00 | 0xffbf..=0xffc1
                    | 0xffc8..=0xffc9 | 0xffd0..=0xffd1 | 0xffd8..=0xffd9 | 0xffdd..=0xffdf
                    | 0xffe7 | 0xffef | 0xfffc | 0x13441..=0x13442 | 0x16fe4 | 0x1d159
            )
        {
            line.push(ch);
        }
        // Only another visible character makes this a cut, not trailing space.
        if line.len() > MAX_NOTICE_CODE_POINTS && line.last() != Some(&' ') {
            line.truncate(MAX_NOTICE_CODE_POINTS - 1);
            if line.last() == Some(&' ') {
                line.pop();
            }
            line.push('…');
            break;
        }
    }
    if line.last() == Some(&' ') {
        line.pop();
    }
    Ok((!line.is_empty()).then(|| line.into_iter().collect()))
}

/// Ignore an unfamiliar value without losing the catalog. Match the phone's
/// date range and reject zero, which conveys no known time.
pub(crate) fn known_unix_ms<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_u64()
        .filter(|ms| (1..=8_640_000_000_000_000).contains(ms)))
}

/// An offer this build can't read is none, and costs the phone nothing else.
fn known_model_offer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ModelOffer>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(deserializer)?).ok())
}

/// A wait this build can't read is none, and costs the phone nothing else.
fn known_model_wait<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ModelChangeWait>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(deserializer)?).ok())
}

/// An agent waiting for its heavy-command turn (`dure turn`, #4860).
/// Carries only the sanitized executable base name — never command arguments
/// or paths, because a command line can hold a secret.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HeavyTurnWait {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub ahead: u32,
    pub since_ms: u64,
}

const MAX_HEAVY_TURN_PROGRAM_BYTES: usize = 64;

fn valid_heavy_turn_program(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.len() > MAX_HEAVY_TURN_PROGRAM_BYTES
        || trimmed.contains(['=', '/', '\\'])
        || trimmed.chars().any(|ch| {
            ch.is_control() || ch.is_whitespace() || crate::notice::is_unseen_character(ch)
        })
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// An unreadable heavy-turn wait counts as absent without costing the catalog.
fn known_heavy_turn_wait<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<HeavyTurnWait>, D::Error> {
    let Ok(raw) =
        serde_json::from_value::<HeavyTurnWait>(serde_json::Value::deserialize(deserializer)?)
    else {
        return Ok(None);
    };
    if raw.ahead == 0 || !(1..=8_640_000_000_000_000).contains(&raw.since_ms) {
        return Ok(None);
    }
    Ok(Some(HeavyTurnWait {
        program: raw.program.as_deref().and_then(valid_heavy_turn_program),
        ahead: raw.ahead,
        since_ms: raw.since_ms,
    }))
}

/// The model an agent that a limit stopped can go on with
/// (`SessionPresentation::go_on_with_model`). The desktop chooses it; the
/// phone draws it and sends `stop` and `model` back as they are.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOffer {
    /// The provider's name for the group of models whose limit is used up.
    pub group: String,
    /// The stop it goes on from, opaque to the phone.
    pub stop: String,
    pub model: String,
    /// What the provider calls `model`.
    pub name: String,
    /// The agent changes its model now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moving: bool,
    /// What the last press came to: `unchanged` (the model stayed),
    /// `unconfirmed` (nobody knows) or `untold` (it changed, and the message
    /// to go on didn't reach the agent). A word, so a phone reads one a newer
    /// desktop adds as `unconfirmed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// A change to another model that waits
/// (`SessionPresentation::model_change_waits`): there is nothing to press.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelChangeWait {
    /// The provider's name for the group of models whose limit is used up.
    pub group: String,
    /// What the provider calls the model that takes over.
    pub name: String,
    /// What it waits for: `work` (the agent's background work), `input` (text
    /// typed in its terminal) or `rest`. A word, so a phone reads one a newer
    /// desktop adds as `rest`.
    pub after: String,
    /// The computer tells the agent to go on once the model changed. Without
    /// it, the person does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

/// Desktop-owned display observations. Kept out of the persisted placement
/// cache; absence means the desktop has not observed that field.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionPresentation {
    /// Optional display metadata: older catalogs omit it and older clients
    /// ignore it without changing session identity or attach compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// Zero-based position among this computer's pinned Work agents.
    /// Older senders supply only the pin and retain their activity order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_state: Option<String>,
    /// The project the row's repository is listed under on this desktop: the
    /// first of its copies, which can be on another computer than the row.
    /// It keys the phone's heading and filter, and never names a place to run
    /// something: a start names a target of the launch offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Where `detail` came from (`spaceRowDetail.ts`), so the phone sets a
    /// path in mono and a message in its UI font. A word, so a newer
    /// desktop's source never fails the catalog. Absent without a detail and
    /// from older desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_source: Option<String>,
    /// The Git marks agent rows used to draw (committed and uncommitted
    /// files, commits ahead and behind). Desktops stopped sending them and
    /// phones stopped drawing them when the rows lost the marks (#2906); the
    /// field stays so phones that are out still read an older desktop's
    /// catalog. It goes in 0.4.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<SessionGitSummary>,
    /// The provider account this session runs on.
    ///
    /// Present only when this desktop answers `SessionAccountsV1` and
    /// `SwitchSessionAccountV1` for the session, so it doubles as that
    /// capability: an older desktop never sends it, and a phone never offers
    /// a switch the computer cannot perform. Usage is not here — it is read
    /// when the account sheet opens (`session_account.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<SessionAccountSummary>,
    /// This computer answers `ProviderMovesV1`, `MoveToProviderV1` and
    /// `CancelProviderMoveV1` for the row (#2857). Without it a phone sends none
    /// of them. An odd value reads as absent and costs no row.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "told_true"
    )]
    pub provider_move: Option<bool>,
    /// The approval the agent waits on, while the Host carries what its
    /// provider asks. It names the same wait as `display_state: "blocked"`;
    /// the phone's home shows it there and answers it with
    /// `AgentApprovalAnswerV1` where the entry carries `approval_answer`.
    /// Absent from older desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<SessionApproval>,
    /// The question the agent waits on, while the Host carries what its
    /// provider asks (#2011). An alert about it says its first line. Absent
    /// from older desktops, for one that cannot be read, and past a catalog's
    /// budget; an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::question::readable"
    )]
    pub question: Option<crate::question::SessionQuestion>,
    /// The person muted this agent's notifications, on the desktop or from
    /// the phone (`SetAgentSettingV1`). The desktop sends no push for it and
    /// the phone sends no local alert; attention and the row itself are
    /// unchanged. Absent from older desktops, which never mute; an older
    /// phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications_muted: Option<bool>,
    /// A person gave the row's title on this desktop, rather than Dure or the
    /// agent's program: the flag alone, never the text. A phone then keeps the
    /// title where a full Host's own hub names the same agent
    /// ([`HubBox`], #2247), since that Host knows only the name the agent was
    /// started with. Absent for a made-up title and from older desktops; an
    /// older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_given: Option<bool>,
    /// The [`crate::agent_setting::AgentSetting`] kinds this desktop changes
    /// for the row's Agent with `SetAgentSettingV1`, so it doubles as that
    /// capability. Words rather than the enum, so an older phone skips a
    /// kind it does not know instead of failing the catalog. Empty for a row
    /// that is no Agent, and from older desktops, which take no setting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_settings: Vec<String>,
    /// The desktop's Agent this row shows. The phone keys who manages whom
    /// by it, so it never rebuilds the desktop's row-key rule. Absent for a
    /// row that is not an Agent, and from older desktops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The Agent that manages it, as the desktop's relation owner displays
    /// it (`agentRelations.ts`). Absent when no fact names one, and from
    /// older desktops: the phone then lists the agent at the top level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_agent_id: Option<String>,
    /// The plain shell row that manages it instead, by the session id that
    /// row is listed under: a lead started the agent from a shell pane. At
    /// most one of the two managers is set. Absent from older desktops; an
    /// older phone ignores it and lists the agent at the top level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_session_id: Option<String>,
    /// When the Agent's backend continues it by itself after its usage
    /// limit resets or a passing fault, in Unix milliseconds, while recovery waits for that
    /// (`agent_recovery.waits`). The phone's shared needs-person authority
    /// then leaves its error out of Needs you. Absent while no wait is
    /// known, and from older desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues_at_ms: Option<u64>,
    /// Only for a phone that asks for failure reasons, beside an error.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_note"
    )]
    pub turn_failure: Option<SessionTurnFailure>,
    /// Beside a wait to go on by itself after a passing fault (#4529): the
    /// Agent then reads `waiting`, and without `continues_at_ms` it waits for
    /// the provider to answer. Absent otherwise and from older computers; an
    /// older phone ignores it and shows the plain wait. One this build cannot
    /// read counts as absent, so it never takes the whole list with it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_note"
    )]
    pub recovery_fault: Option<SessionRecoveryFault>,
    /// When the usage limit that stopped the Agent resets, in Unix
    /// milliseconds, beside the state `error`: a terminal Agent's, while
    /// nothing continues it by itself and it stands at the very episode its
    /// backend lists (`agent_recovery.waits`'s `limitsReached`), a failed turn
    /// or Claude's own limit dialog (#4708), or a Chat Agent's (its
    /// `chatLimitsReached`, #4588). The phone shows it only while the reset
    /// time is in the future. Absent otherwise and from older desktops, which
    /// send the dialog as `input` with `terminal_dialog`, and an odd value
    /// reads as absent; an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub limit_resets_at_ms: Option<u64>,
    /// The model of another group, with room on the same login, that the
    /// Agent can go on with while it stands on a limit of its model's group
    /// (#4621). It doubles as the capability for
    /// `AgentSetting::GoOnWithModel`. Absent while no group is known to have
    /// room, with no desktop client to make the change, and from older
    /// desktops; an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_model_offer"
    )]
    pub go_on_with_model: Option<ModelOffer>,
    /// Instead of `go_on_with_model`: the Agent's change to such a model waits,
    /// and for what (#4621). A field of its own, as a phone from before it
    /// draws every offer as a button. Absent otherwise and from older
    /// desktops; an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_model_wait"
    )]
    pub model_change_waits: Option<ModelChangeWait>,
    /// `true` once the Agent changed to such a model and the message to go on
    /// didn't reach it (#4621), until it works again. Absent otherwise and
    /// from older desktops; an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "told_true"
    )]
    pub go_on_untold: Option<bool>,
    /// Since when the Agent rests, in Unix milliseconds (#3928): its backend
    /// stopped it while it was idle and kept its conversation, and a message
    /// wakes it. Its state then says `exited`. Absent for one that ended or
    /// runs, and from older desktops; an older phone ignores it and shows the
    /// Agent as ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resting_since_ms: Option<u64>,
    /// Start of the working turn in Unix milliseconds, only where Work
    /// can date it. Both phone views follow the Work row's newest unanswered
    /// message, even when the desktop conversation counts from the first of
    /// several unanswered messages. Older peers omit or ignore these observations.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub working_since_ms: Option<u64>,
    /// Start on the computer running the agent, independent of the turn.
    /// Omitted after 45 minutes even if compaction continues. Readers show
    /// no negative elapsed time and never use this timestamp for ordering.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub compacting_since_ms: Option<u64>,
    /// Since when the Host has observed no output and little CPU use on this turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub quiet_since_ms: Option<u64>,
    /// The Host can no longer confirm progress on this turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "progress_flag"
    )]
    pub progress_unconfirmed: Option<bool>,
    /// One bounded line from the program, quoted only in the conversation.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "program_report"
    )]
    pub program_report: Option<String>,
    /// The agent is waiting in line to run a heavy command (`dure turn`, #4860).
    /// Carries only the executable's base name, count ahead, and queue start
    /// time — never command arguments or paths. Older peers omit or ignore it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_heavy_turn_wait"
    )]
    pub heavy_turn_wait: Option<HeavyTurnWait>,
    /// Unix milliseconds of the newest direct message for which desktop
    /// Work confirmed a normal last turn with nothing still running. For an
    /// agent without such a conversation, the earlier of its `activityAt` and
    /// `restingSinceMs`. The phone compares it to that same time. Absent
    /// without confirmation and from older desktops; an older phone ignores
    /// it, and folds no agent without a conversation.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub settled_at_ms: Option<u64>,
    /// Where desktop Work read that the last turn was stopped before it was
    /// done, instead of `settled_at_ms`: the row stays for a week of rest and
    /// says so. Not when it was stopped, but the time `settled_at_ms` would
    /// have: the newest direct message, or since when the agent was quiet.
    /// Absent otherwise and from older desktops; an older phone ignores it and
    /// shows the row without the reason.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub stopped_at_ms: Option<u64>,
    /// `true` while the computer's backend doesn't know how the last turn of
    /// this agent in a cloud ended (#4607): the agent's client can be gone
    /// while that turn still runs there. The phone then keeps the row of one
    /// that ended in its place, as the desktop does. Absent once the turn is
    /// settled, for an agent that isn't in a cloud and from older computers;
    /// an older phone ignores it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "told_true"
    )]
    pub cloud_turn_unconfirmed: Option<bool>,
    /// The Agent's open approval or question is still its lead's to answer
    /// (#4149): the agent that started it has a minute, then the person is
    /// needed. Its state still says the request. Absent otherwise and from
    /// older desktops; an older phone ignores it and shows the request as the
    /// person's at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for_lead: Option<bool>,
    /// Why recovery keeps the waiting Agent on its own account instead of
    /// moving it, beside `continues_at_ms`: `pinned` (a person kept it
    /// there), `unlisted` (its account is not on the recovery list),
    /// `outside_group` (a recovery group bounds it or every other allowed
    /// account) or `other_organization` (every other allowed account belongs
    /// to another organization). A word rather than an enum, so a phone
    /// reads a reason a newer desktop adds as a plain wait instead of
    /// failing the catalog. Absent from older desktops; an older phone
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// The name of the account that held Agent waits for, beside
    /// `held_reason`. Absent for the provider's default account, which the
    /// phone names in its own language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_account: Option<String>,
    /// Recovery keeps the Agent on its account: a person pinned it, from
    /// either screen or the CLI, or its account is not on the recovery list.
    /// At a usage limit its recovery waits instead of moving it. The phone
    /// shows it on the switch that `agent_settings` offers as
    /// `recovery_pinned`, which a desktop lists only when it knows it;
    /// turning that switch off lets recovery move the Agent. Absent means
    /// recovery may move it, and from older desktops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_pinned: Option<bool>,
    /// Dure follows this agent's pull request for failed checks and review
    /// feedback (#3272), set here, from the phone or with `dure runs follow-pr`.
    /// Shown on the switch that `agent_settings` offers as `follow_pull_request`,
    /// which a computer lists only when the agent has a branch to follow or is
    /// already following. Absent means not following, and from older computers;
    /// an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_pull_request: Option<bool>,
    /// Known by this agent's own backend, even when there is no follow switch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_pull_request"
    )]
    pub pull_request: Option<SessionPullRequest>,
    /// The agent's account is signed out: it waits for someone to sign it
    /// in, or for recovery to move it to another account. It rides beside
    /// `display_state: "input"`, the wait an older phone already lists as
    /// needing a person, so that phone keeps showing it. Absent from older
    /// desktops; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<bool>,
    /// A usage or rate limit stopped the agent's last turn (#4724). It rides
    /// beside `display_state: "error"`, so an older phone still lists the wait
    /// while a newer phone shows the person-wait accent and limit copy. Odd
    /// values read as absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "told_true"
    )]
    pub at_limit: Option<bool>,
    /// The agent reads connecting because its backend's recovery is moving
    /// its expired sign-in to another account, as the desktop's attention
    /// watcher resolved it. The phone's rows say so; nobody is called.
    /// Absent otherwise and from older desktops; an older phone shows the
    /// plain connecting row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switching_account: Option<bool>,
    /// The agent waits on a dialog its program shows in its terminal, which
    /// its provider never asked about (the Host's `input_required` with the
    /// reason `terminal_dialog`). It is answered in that terminal, not with
    /// a reply. Absent from older desktops; an older phone shows the plain
    /// input wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_dialog: Option<bool>,
    /// The attention ID of a long conversation's resume menu. An older
    /// phone still opens the terminal via `terminalDialog`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_choice: Option<String>,
    /// Present when both choices are available. True when this computer
    /// also lets its person save one for future menus in Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember_resume: Option<bool>,
    /// How many messages unsent text at the agent's prompt holds, while the
    /// Host waits on the person for that (`input_required` with the reason
    /// `held_prompts`). Only the person can send or clear that text, in the
    /// terminal; a reply would be held too. Absent from older desktops; an
    /// older phone shows the plain input wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_prompts: Option<u64>,
    /// How far the person has read the agent's finished turns, by the
    /// backend's read mark (#2056): read on the desktop counts on the phone.
    /// The phone's Has a result leaves out a result the person has read.
    /// Absent while the computer does not know the mark, where its backend
    /// keeps none, and from older desktops: the phone then goes by its own
    /// record. An older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<SessionRead>,
    /// Whether this computer accepts `RemoveAgentV1` for this row's agent.
    /// Absent or false from older computers; an older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removable: bool,
    /// Quiet summary of an agent that stopped, ended, or rested without
    /// finishing its work (#4859). Populated only by this box's own backend;
    /// absent when clean, dismissed, or from older computers. An unreadable or
    /// future-trigger entry reads as absent without affecting the catalog.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_unfinished"
    )]
    pub unfinished: Option<SessionUnfinished>,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// Uncommitted or unpushed worktree edits for an unfinished agent (#4859).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionUnfinishedWorktree {
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub uncommitted_files: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub unpushed_commits: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// Quiet summary of an agent that stopped, ended, or rested without finishing
/// (#4859). Only this box's backend populates it; screen layouts never set it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionUnfinished {
    /// Stable per-episode dismissal key echoed back in `DismissUnfinishedV1`.
    pub episode: String,
    /// `"stopped"`, `"ended"`, or `"rested"`. Kept as a string so newer triggers
    /// degrade cleanly without failing catalog deserialization.
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<SessionUnfinishedWorktree>,
    /// Optional structural cause (`"no_completed_turn"` or `"cut_off"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Optional bounded last assistant sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sentence: Option<String>,
    /// Unix milliseconds when this unfinished episode was first observed.
    pub observed_at_ms: u64,
    /// Whether this hub accepts `DismissUnfinishedV1` for this row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dismissable: bool,
}

const MAX_UNFINISHED_EPISODE_BYTES: usize = 256;
const MAX_UNFINISHED_BRANCH_BYTES: usize = 256;

fn sanitize_unfinished_text(text: &str, max_bytes: usize) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.len() > max_bytes
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || crate::notice::is_unseen_character(ch))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn readable_unfinished<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SessionUnfinished>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let Ok(raw) = serde_json::from_value::<SessionUnfinished>(value) else {
        return Ok(None);
    };
    let Some(episode) = sanitize_unfinished_text(&raw.episode, MAX_UNFINISHED_EPISODE_BYTES) else {
        return Ok(None);
    };
    if !matches!(raw.trigger.as_str(), "stopped" | "ended" | "rested") {
        return Ok(None);
    }
    if !(1..=8_640_000_000_000_000).contains(&raw.observed_at_ms) {
        return Ok(None);
    }
    let worktree = raw.worktree.and_then(|wt| {
        if wt.uncommitted_files == 0 && wt.unpushed_commits == 0 {
            return None;
        }
        Some(SessionUnfinishedWorktree {
            uncommitted_files: wt.uncommitted_files,
            unpushed_commits: wt.unpushed_commits,
            branch: wt
                .branch
                .as_deref()
                .and_then(|b| sanitize_unfinished_text(b, MAX_UNFINISHED_BRANCH_BYTES)),
        })
    });
    let cause = raw
        .cause
        .filter(|c| matches!(c.as_str(), "no_completed_turn" | "cut_off"));
    let last_sentence = raw.last_sentence.and_then(|text| {
        program_report(serde_json::Value::String(text))
            .ok()
            .flatten()
    });
    Ok(Some(SessionUnfinished {
        episode,
        trigger: raw.trigger,
        worktree,
        cause,
        last_sentence,
        observed_at_ms: raw.observed_at_ms,
        dismissable: raw.dismissable,
    }))
}

/// The desktop activity feed's failure facts. A newer reason is a token the
/// phone can ignore. There is no field for the provider's message.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionTurnFailure {
    pub reason: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "failure_code"
    )]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "runtime_version"
    )]
    pub required_runtime_version: Option<String>,
}

// Match the activity feed's token bounds. Discard only the malformed detail.
fn failure_code<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(readable_note(input)?.filter(|code: &String| {
        (1..=128).contains(&code.len())
            && code
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }))
}

fn runtime_version<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(readable_note(input)?.filter(|version: &String| {
        (1..=64).contains(&version.len())
            && version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    }))
}

/// The passing fault an Agent goes on after by itself
/// (`SessionPresentation::recovery_fault`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecoveryFault {
    /// Why the turn was cut off: `connection_lost`, `overloaded` or
    /// `server_error`. A word, since a phone may meet a newer computer's.
    /// Absent when the computer doesn't know it, as after a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// The wait itself, where this computer takes the person's choice for it
    /// from the phone (`SettleFaultV1`). Only the hub whose own backend holds
    /// it says so. Absent from older computers, and the phone then shows the
    /// words alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<String>,
}

/// How far the person has read an agent's turns, in the count its runtime
/// numbers them in now (`SessionPresentation::read`): turns, never times, so
/// neither clock plays a part.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionRead {
    /// The count: the Host's terminal epoch, or `<interaction
    /// session>:<timeline epoch>` for a chat agent.
    pub terminal_epoch: String,
    /// How many turns the agent has finished in it.
    pub turns: u64,
    /// How many of those the person has read: 0 for the result the agent
    /// showed as the count began, before its first turn in it. Absent while
    /// nothing in this count was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_through: Option<u64>,
}

/// What the Host recorded about a provider that exited on its own: only
/// what the phone's shared needs-person authority reads. The code picks the
/// words (`provider_exited_at_sign_in` means sign in again), the terminal
/// epoch says whether it describes the session's current process, and the
/// time orders it. The summary prose and exit details stay on the desktop.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionFailureSummary {
    pub code: String,
    pub terminal_epoch: String,
    /// Unix milliseconds, as the Host's decimal string.
    pub occurred_unix_ms: String,
}

/// A pending approval as the desktop's runtime state names it: the Host's
/// attention id, which an answer must quote, and what the provider asks.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionApproval {
    pub attention_id: String,
    pub request: SessionApprovalRequest,
}

/// The tool, its bounded input summary and the answers that can be given now:
/// none while the request's dialog is not on the terminal, where it is then
/// answered.
///
/// Choices stay strings: the phone reads them with the same validator as the
/// Host's runtime record, so a newer choice leaves the approval to the
/// terminal instead of failing the catalog.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionApprovalRequest {
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub choices: Vec<String>,
    /// `tool_name` and `summary` say all a person allows by this request, as
    /// the provider gave it (`AgentApprovalRequest::whole`), and the computer
    /// took no character out to show it. Neither can be seen in the text
    /// itself. A computer that predates this never says it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// The request's dialog, while the Host reads it on the terminal
    /// (`AgentApprovalRequest::dialog_name`). A phone offers the choices only
    /// beside it, so those of a computer that predates it are not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_name: Option<String>,
}

impl SessionApprovalRequest {
    /// Whether `choice` can be given now.
    #[must_use]
    pub fn offers(&self, choice: &str) -> bool {
        self.dialog_name.is_some() && self.choices.iter().any(|offered| offered == choice)
    }
}

/// The account line the desktop draws for one session.
///
/// Labels are the names the desktop's selector shows. The provider's default
/// account has no name of its own, so it travels as an absent label and the
/// phone names it in its own language.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionAccountSummary {
    /// The current account. Absent: the provider's default account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// An account queued to take over when the running turn ends. Absent
    /// when no switch is waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingAccountSummary>,
}

/// The account a queued switch will move to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingAccountSummary {
    /// Absent: the provider's default account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionGitSummary {
    pub ahead: u32,
    pub behind: u32,
    pub committed: u32,
    pub worktree: u32,
}

/// 세션 하나가 사이드바에서 앉아 있는 자리.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionPlacement {
    /// 사용자가 앱에서 만든 최상위 묶음 — 사이드바의 "Workspace" 같은 것.
    pub desktop: String,
    /// 그 안의 저장소/프로젝트 — 사이드바의 "agent-ide" 같은 것.
    pub project: String,
    /// 사이드바에서의 순서. 폰이 같은 순서로 세울 수 있게.
    pub order: u32,
    /// 이 세션이 올라앉은 git 브랜치. 노트북이 모르면 `None` — 폰은 그때 아무
    /// 것도 그리지 않는다. 빈 문자열이나 대시로 채우지 않는 이유는, 브랜치를
    /// 모르는 것과 브랜치가 없는 것이 다른 사실이기 때문이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// 사용자가 앱에서 만든 묶음 전체.
///
/// # 왜 줄마다가 아니라 여기 통째로 실리나
///
/// 이 카탈로그는 노트북 로컬 세션과 노트북이 닿는 원격 세션을 함께 나른다.
/// 폰이 직접 SSH로 조사한 목록만 남은 때도 같은 자리를 복원해야 한다.
///
/// 자리를 줄마다 붙이면 지금 카탈로그에 없는 세션의 자리는 폰에 가지 않는다.
/// 그러면 노트북이 꺼졌을 때 직접 SSH 세션을 같은 구조로 복원할 수 없다.
///
/// 그래서 표 전체가 온다. 폰은 이것을 저장해 두고, 허브 목록이든 자기 SSH
/// 인구조사든 세션 id 로 자리를 찾는다.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogLayout {
    /// hmux 세션 id → 자리. 이 카탈로그가 나르지 않는 세션의 자리도 들어 있다.
    pub placements: std::collections::HashMap<String, SessionPlacement>,
    /// 데스크탑이 사이드바에 선 순서. 이름만으로는 순서를 알 수 없다.
    pub desktop_order: Vec<String>,
}

/// 대답하지 못한 상자와 그 이유.
///
/// 목록에서 조용히 빼지 않는다 — 사라진 상자는 없는 상자로 읽히고, 주인이 폰을
/// 꺼낸 이유가 그 상자일 수 있다.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnreachableBox {
    pub box_id: String,
    pub box_label: String,
    pub detail: String,
}

/// 목록 한 번의 답.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubCatalog {
    /// Only for a phone that asked for changes to its saved list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<crate::catalog_changes::Received>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_spawn: Option<crate::agent_spawn::AgentSpawnCapability>,
    pub hub_catalog_version: u16,
    /// The computer's clock in Unix milliseconds as the hub answers.
    /// Absent on older computers and on the source list before dispatch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_unix_ms"
    )]
    pub now_unix_ms: Option<u64>,
    pub sessions: Vec<HubCatalogEntry>,
    pub unreachable: Vec<UnreachableBox>,
    /// 사용자가 앱에서 만든 묶음. 화면이 아직 안 보냈으면 없다.
    ///
    /// `Option` 인 것이 정보다: **비어 있는 표**(사이드바에 아무것도 없다)와
    /// **아직 못 받았다**(화면이 뜨기 전이다)는 다른 사실이고, 폰이 그 둘을 같은
    /// 빈 화면으로 그리면 사용자는 자기가 정리한 것이 사라졌다고 읽는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<CatalogLayout>,
    /// This desktop's chat-owned agents (#562). They are not Hmux sessions,
    /// so they are listed apart from `sessions`: an older phone ignores the
    /// field and never draws a row it could only fail to attach to, and the
    /// catalog version stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_sessions: Vec<crate::agent_chat::HubChatSession>,
    /// The push registration this desktop reads (#660):
    /// [`crate::push::PUSH_REGISTRATION_VERSION`] when it takes
    /// [`crate::hello::HubRequest::UpdatePushSubscriptionV2`]. Absent from an
    /// older desktop, so the phone keeps sending it V1; an older phone
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_registration: Option<u16>,
    /// Server keys that wait on the person, for this hub's own paired phones
    /// only (`ssh_key_ask.rs`, #1787). An older phone ignores the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh_key_asks: Vec<crate::ssh_key_ask::HubSshKeyAsk>,
    /// Whether this hub takes [`crate::hello::HubRequest::SshKeyAnswerV1`]:
    /// the desktop app that keeps the asks is there to answer it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ssh_key_answer: bool,
    /// Starts that wait for the person to trust their folder, for this hub's
    /// own paired phones only (`folder_question.rs`, #3460). An older phone
    /// ignores the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder_questions: Vec<crate::folder_question::HubFolderQuestion>,
    /// The same on the servers this computer has as backends, each naming its
    /// own (#4448). Apart from the computer's: an older phone, which doesn't
    /// know of servers, ignores the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_folder_questions: Vec<crate::folder_question::HubFolderQuestion>,
    /// Whether this hub takes [`crate::hello::HubRequest::FolderAnswerV1`]:
    /// the desktop app that writes the trust is there to answer it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folder_answer: bool,
    /// The remote boxes this computer read rows from for this catalog, each
    /// with the account it reached the box as ([`HubBox`], #2247). Absent
    /// from older computers; an older phone ignores it.
    #[serde(
        default,
        deserialize_with = "readable_boxes",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub boxes: Vec<HubBox>,
    /// Whether this computer takes [`crate::hello::HubRequest::HeldHostsV1`]
    /// (#2247). Absent from an older one, which the phone never asks; an
    /// older phone ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_hosts: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_server_key: bool,
    /// None leaves the last list alone. Only an explicit empty list clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_direct_hosts"
    )]
    pub direct_hosts: Option<Vec<DirectHost>>,
    /// Whether this computer serves what its agents say to the person
    /// (`personal.rs`, #2824). Absent from an older one, and from one that
    /// keeps no such messages; an older phone ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal: Option<crate::personal::HubPersonal>,
}

pub const MAX_DIRECT_HOSTS: usize = 128;
pub const MAX_DIRECT_HOSTS_BYTES: usize = 256 * 1024;

/// What this computer reports for one server, including failed installs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectHost {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
}

impl DirectHost {
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
        self.port != 0
            && [&self.id, &self.name, &self.host, &self.user]
                .iter()
                .all(|text| text.len() <= 256)
            && self.host_key_fingerprint.as_deref().is_none_or(|pin| {
                pin.strip_prefix(crate::fingerprint::PREFIX)
                    .is_some_and(|digest| {
                        digest.len() == 43
                            && STANDARD_NO_PAD.decode_slice(digest, &mut [0; 32]) == Ok(32)
                    })
            })
    }
}

fn read_direct_hosts<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Vec<DirectHost>>, D::Error> {
    let serde_json::Value::Array(rows) = serde_json::Value::deserialize(input)? else {
        return Ok(None);
    };
    // A shortened list would withdraw servers that work on the phone, so one
    // that is too long, or has a row this version can't read, says nothing.
    if rows.len() > MAX_DIRECT_HOSTS
        || serde_json::to_vec(&rows).map_or(true, |bytes| bytes.len() > MAX_DIRECT_HOSTS_BYTES)
    {
        return Ok(None);
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            serde_json::from_value(row)
                .ok()
                .filter(DirectHost::is_well_formed)
        })
        .collect())
}

/// The most boxes a catalog names ([`HubCatalog::boxes`]).
pub const MOST_BOXES: usize = 128;

/// The most host keys one box names.
pub const MOST_BOX_KEYS: usize = 8;

/// The longest box id a catalog names an account for, in bytes: a Host's id
/// carries its SSH config alias, of at most 512 bytes, in hex.
const LONGEST_BOX_ID: usize = 2048;

/// Maximum UTF-8 character count carried in [`HubBox::box_label`].
const LONGEST_BOX_LABEL: usize = 128;

/// Sanitizes an optional display name for [`HubBox::box_label`]: trims spaces,
/// drops control and unseen characters, bounds length, and turns blank text
/// into `None` without ever discarding the box's account identity.
pub fn clean_box_label(label: Option<String>) -> Option<String> {
    let text = label?;
    let cleaned: String = text
        .trim()
        .chars()
        .filter(|&ch| !ch.is_control() && !crate::notice::is_unseen_character(ch))
        .take(LONGEST_BOX_LABEL)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Reads [`HubBox::box_label`] leniently: a wrong JSON type yields `None`
/// instead of failing deserialization and dropping the box's account identity.
fn readable_box_label<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<String>, D::Error> {
    let serde_json::Value::String(text) = serde_json::Value::deserialize(input)? else {
        return Ok(None);
    };
    Ok(clean_box_label(Some(text)))
}

/// A remote box this computer read rows from, and the account it reached the
/// box as to read them (#2247): the user its connection logged in as and the
/// pinned host key that connection verified, as a `SHA256:` fingerprint. Never
/// every key filed under the box's name, which may be another machine's.
///
/// A phone takes the box's sessions, and the chat agents that run on it
/// ([`crate::agent_chat::HubChatSession::runs_on`]), as that account's. By it
/// a phone lists such a session once, and never adds a row:
/// - While that account's own hub answers with the session, one row shows, from
///   whichever side can say what the agent does, the hub's own first. The
///   other is hidden, which may be the hub's own for a moment: an approval or a
///   question that waits for the person is never the one that is hidden. If
///   neither can say, the hub's own shows.
/// - While that hub does not answer with it, this computer's row shows.
/// - The one row keeps the pin and project the person gave it in this
///   computer's sidebar, as it keeps its seat there, and the title where the
///   person gave that too ([`SessionPresentation::title_given`]). A made-up
///   title never replaces the hub's.
///
/// The user and keys cross only inside the paired connection.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubBox {
    /// The box as its rows name it ([`HubCatalogEntry::box_id`]).
    pub box_id: String,
    /// The display name the desktop app gives this SSH host (#2690). Optional
    /// so older desktops omit it and older phones ignore it without changing
    /// [`HUB_CATALOG_VERSION`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "readable_box_label"
    )]
    pub box_label: Option<String>,
    #[serde(flatten)]
    pub account: HostMachine,
}

impl HubBox {
    /// The box `box_id`, reached as `account`, when a phone can tell that
    /// account from another's ([`HostMachine::flaw`]) and it names at most
    /// [`MOST_BOX_KEYS`] keys.
    #[must_use]
    pub fn checked(box_id: String, account: HostMachine) -> Option<Self> {
        let named = Self {
            box_id,
            box_label: None,
            account,
        };
        named.is_well_formed().then_some(named)
    }

    /// Attaches the desktop app's display name for this box, sanitized and
    /// bounded; blank text leaves it unset.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.box_label = clean_box_label(Some(label.into()));
        self
    }

    fn is_well_formed(&self) -> bool {
        is_box_id(&self.box_id)
            && self.account.host_key_fingerprints.len() <= MOST_BOX_KEYS
            && self.account.flaw().is_none()
    }
}

/// Whether `id` can name a box: the most a catalog carries of one.
pub(crate) fn is_box_id(id: &str) -> bool {
    (1..=LONGEST_BOX_ID).contains(&id.len())
}

impl HubCatalog {
    /// Names the account the rows of `box_id` were read as, while the
    /// catalog names fewer than [`MOST_BOXES`] and a phone can tell it from
    /// another's ([`HubBox::checked`]). Any other box is left unnamed, and a
    /// phone shows its rows as they come.
    pub fn name_box(&mut self, box_id: String, account: HostMachine) {
        self.name_box_labeled(box_id, account, None);
    }

    /// Like [`Self::name_box`], also carrying the desktop app's display name
    /// for the box when known (#2690).
    pub fn name_box_labeled(
        &mut self,
        box_id: String,
        account: HostMachine,
        box_label: Option<&str>,
    ) {
        if self.boxes.len() < MOST_BOXES {
            if let Some(mut named) = HubBox::checked(box_id, account) {
                if let Some(label) = box_label {
                    named = named.with_label(label);
                }
                self.boxes.push(named);
            }
        }
    }
}

/// [`HubCatalog::boxes`] as this build reads them: each box it can read and
/// tell from another's account, in order, up to [`MOST_BOXES`].
///
/// # Errors
/// When `deserializer` gives no JSON value.
pub fn readable_boxes<'de, D>(deserializer: D) -> Result<Vec<HubBox>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut boxes: Vec<HubBox> = frame::readable_entries(deserializer)?;
    boxes.retain(HubBox::is_well_formed);
    boxes.truncate(MOST_BOXES);
    Ok(boxes)
}

/// 허브 쪽: 목록을 프레임으로.
pub fn encode(catalog: &HubCatalog) -> Result<Vec<u8>, FrameError> {
    frame::encode(catalog, MAX_CATALOG_BYTES)
}

/// Phone side: read the list. Another version is refused, with the version it
/// has.
pub fn read<R: Read>(reader: &mut R) -> Result<HubCatalog, DocumentError> {
    DOCUMENT.read(reader, MAX_CATALOG_BYTES)
}

const DOCUMENT: Document = Document {
    name: "agent list",
    field: "hub_catalog_version",
    version: HUB_CATALOG_VERSION,
    unreadable: "Could not read the agent list",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_failure_tokens_drop_prose_but_keep_the_other_facts() {
        use serde_json::json;
        let read = |error, version| {
            let row: SessionPresentation = serde_json::from_value(json!({
                "turnFailure": {
                    "reason": "provider_error", "status": 503,
                    "error": error, "requiredRuntimeVersion": version
                }
            }))
            .unwrap();
            json!(row.turn_failure)
        };
        let basic = json!({"reason": "provider_error", "status": 503});
        for (error, version) in [
            (json!("private provider text"), json!("update to 2")),
            (json!("ServerError"), json!("2_1")),
            (json!(""), json!("")),
            (json!("a".repeat(129)), json!("v".repeat(65))),
            (json!(true), json!(42)),
        ] {
            assert_eq!(read(error, version), basic);
        }
        let code = "a_01".repeat(32);
        let version = "v1.2-A+3".repeat(8);
        assert_eq!(read(json!(code), json!("bad version"))["error"], code);
        assert_eq!(
            read(json!("bad code"), json!(version))["requiredRuntimeVersion"],
            version
        );
    }

    #[test]
    fn live_presentation_roundtrips_and_old_catalogs_keep_it_absent() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            pinned: Some(true),
            pin_order: Some(0),
            activity_at: Some(1_700_000_000_000),
            detail: Some("Working on the session list".into()),
            detail_source: Some("activity".into()),
            git: Some(SessionGitSummary {
                committed: 2,
                worktree: 51,
                ahead: 0,
                behind: 6,
            }),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        // The desktop and the phone name it in TypeScript too.
        assert_eq!(
            serde_json::to_value(&current.sessions[0].presentation).unwrap()["detailSource"],
            "activity"
        );
        let old = encode(&catalog()).unwrap();
        assert!(
            read(&mut old.as_slice()).unwrap().sessions[0]
                .presentation
                .is_none()
        );
        let old_presentation: SessionPresentation =
            serde_json::from_str(r#"{"activityAt":1700000000000}"#).unwrap();
        assert_eq!(old_presentation.pinned, None);
        assert_eq!(old_presentation.pin_order, None);
        assert_eq!(
            serde_json::to_value(&current.sessions[0].presentation).unwrap()["pinOrder"],
            0
        );
        assert!(
            serde_json::to_value(old_presentation)
                .unwrap()
                .get("pinned")
                .is_none()
        );
    }

    /// The read mark is optional both ways: an older desktop sends none, and
    /// an older phone reading a newer catalog ignores it.
    #[test]
    fn the_read_mark_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            read: Some(SessionRead {
                terminal_epoch: "terminal-1".into(),
                turns: 4,
                read_through: Some(3),
            }),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire["read"],
            serde_json::json!({ "terminalEpoch": "terminal-1", "turns": 4, "readThrough": 3 })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"activityAt":1700000000000}"#).unwrap();
        assert_eq!(older.read, None);
        let unread: SessionRead =
            serde_json::from_str(r#"{"terminalEpoch":"terminal-2","turns":1}"#).unwrap();
        assert_eq!(unread.read_through, None);
        assert_eq!(
            serde_json::to_value(unread).unwrap(),
            serde_json::json!({ "terminalEpoch": "terminal-2", "turns": 1 })
        );
    }

    /// The account line is a capability: absent from an older desktop, and an
    /// older phone reading a newer catalog ignores it without losing the row.
    #[test]
    fn the_account_line_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            account: Some(SessionAccountSummary {
                label: Some("Work".into()),
                pending: Some(PendingAccountSummary { label: None }),
            }),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(wire["account"]["label"], "Work");
        assert_eq!(wire["account"]["pending"], serde_json::json!({}));

        let older: SessionPresentation =
            serde_json::from_str(r#"{"activityAt":1700000000000}"#).unwrap();
        assert_eq!(older.account, None);
    }

    /// Only a plain yes offers another provider, and an odd value costs neither
    /// the row nor the list (#2857).
    #[test]
    fn only_a_plain_yes_offers_another_provider() {
        let offered = |value: serde_json::Value| {
            serde_json::from_value::<SessionPresentation>(value)
                .unwrap()
                .provider_move
        };
        assert_eq!(
            offered(serde_json::json!({ "providerMove": true })),
            Some(true)
        );
        for odd in [
            serde_json::json!({}),
            serde_json::json!({ "providerMove": false }),
            serde_json::json!({ "providerMove": "codex" }),
            serde_json::json!({ "providerMove": { "to": "codex" } }),
        ] {
            assert_eq!(offered(odd), None);
        }
    }

    /// A pending approval travels in the shape the phone's shared reader
    /// takes, and an older desktop's presentation reads as "none carried".
    #[test]
    fn the_pending_approval_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("blocked".into()),
            approval: Some(SessionApproval {
                attention_id: "attention-7".into(),
                request: SessionApprovalRequest {
                    tool_name: "Bash".into(),
                    summary: Some("cargo test".into()),
                    choices: vec!["approve".into(), "deny".into()],
                    whole: true,
                    dialog_name: Some("approve Bash: cargo test".into()),
                },
            }),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire["approval"],
            serde_json::json!({
                "attentionId": "attention-7",
                "request": {
                    "toolName": "Bash",
                    "summary": "cargo test",
                    "choices": ["approve", "deny"],
                    "whole": true,
                    "dialogName": "approve Bash: cargo test",
                },
            })
        );
        // A desktop that predates `whole`, or whose text is not the whole
        // request, does not say it.
        let request: SessionApprovalRequest =
            serde_json::from_str(r#"{"toolName":"Bash","choices":["approve","deny"]}"#).unwrap();
        assert!(!request.whole);
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({ "toolName": "Bash", "choices": ["approve", "deny"] })
        );
        let mut asked = current.sessions[0].presentation.take().unwrap();
        let request = &mut asked.approval.as_mut().unwrap().request;
        assert!(request.offers("approve") && !request.offers("approve_always"));
        // A computer that does not say the dialog is on the terminal.
        request.dialog_name = None;
        assert!(!request.offers("approve") && !request.offers("deny"));

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"blocked"}"#).unwrap();
        assert_eq!(older.approval, None);
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("approval")
                .is_none()
        );
    }

    /// The mute travels under the name the phone's shared presentation type
    /// reads, and an older desktop's presentation reads as "not muted".
    #[test]
    fn the_notification_mute_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            notifications_muted: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(wire, serde_json::json!({ "notificationsMuted": true }));

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"idle"}"#).unwrap();
        assert_eq!(older.notifications_muted, None);
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("notificationsMuted")
                .is_none()
        );
    }

    /// The setting capability travels as words under the phone's shared
    /// presentation name: a kind this build does not know stays a word, and
    /// an older desktop's row offers no setting.
    #[test]
    fn the_agent_setting_capability_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            agent_settings: vec!["notifications_muted".into(), "a_later_kind".into()],
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "agentSettings": ["notifications_muted", "a_later_kind"] })
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"notificationsMuted":true}"#).unwrap();
        assert!(older.agent_settings.is_empty());
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("agentSettings")
                .is_none()
        );
    }

    /// The conversation capability is optional both ways: a catalog from an
    /// older desktop reads as "no chat here", and an entry without it writes
    /// nothing an older phone could trip on.
    #[test]
    fn the_conversation_capability_is_optional_both_ways() {
        let mut served = catalog();
        served.sessions[0].conversation = true;
        let encoded = encode(&served).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), served);

        let without = serde_json::to_value(entry()).unwrap();
        assert!(without.get("conversation").is_none());
        let older: HubCatalogEntry = serde_json::from_value(without).unwrap();
        assert!(!older.conversation);
    }

    #[test]
    fn resume_is_absent_by_default_and_an_older_reader_ignores_it() {
        #[derive(serde::Deserialize)]
        struct Older {
            last_conversation: bool,
        }
        let mut row = serde_json::to_value(entry()).unwrap();
        assert!(row.get("resume_session").is_none());
        row["last_conversation"] = true.into();
        row["resume_session"] = true.into();
        assert!(
            serde_json::from_value::<Older>(row.clone())
                .unwrap()
                .last_conversation
        );
        let current: HubCatalogEntry = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(serde_json::to_value(current).unwrap(), row);
    }

    /// Like `conversation`: an older desktop never sends the flags of the
    /// requests it predates, so a newer phone asks nothing it cannot answer,
    /// and an older phone ignores them.
    #[test]
    fn the_request_flags_are_optional_both_ways() {
        type Flag = fn(&mut HubCatalogEntry) -> &mut bool;
        let flags: [(&str, Flag); 8] = [
            ("background_work", |entry| &mut entry.background_work),
            ("approval_answer", |entry| &mut entry.approval_answer),
            ("question_answer", |entry| &mut entry.question_answer),
            ("conversation_watch", |entry| &mut entry.conversation_watch),
            ("prompt_while_working", |entry| {
                &mut entry.prompt_while_working
            }),
            ("prompt_images", |entry| &mut entry.prompt_images),
            ("paste_images", |entry| &mut entry.paste_images),
            ("last_conversation", |entry| &mut entry.last_conversation),
        ];
        for (name, flag) in flags {
            let mut served = catalog();
            served.sessions[0].conversation = true;
            *flag(&mut served.sessions[0]) = true;
            let encoded = encode(&served).unwrap();
            assert_eq!(read(&mut encoded.as_slice()).unwrap(), served, "{name}");

            let without = serde_json::to_value(entry()).unwrap();
            assert!(without.get(name).is_none(), "{name}");
            let mut older: HubCatalogEntry = serde_json::from_value(without).unwrap();
            assert!(!*flag(&mut older), "{name}");
        }
    }

    /// Who manages whom travels as two Agent ids under the names the phone's
    /// shared presentation type reads, and an older desktop's presentation
    /// reads as "no relation known".
    #[test]
    fn the_agent_and_manager_ids_are_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            agent_id: Some("agent-worker".into()),
            manager_agent_id: Some("agent-lead".into()),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "agentId": "agent-worker", "managerAgentId": "agent-lead" })
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"working"}"#).unwrap();
        assert_eq!(
            (
                older.agent_id.as_deref(),
                older.manager_agent_id.as_deref(),
                older.manager_session_id.as_deref()
            ),
            (None, None, None)
        );
        let written = serde_json::to_value(older).unwrap();
        assert!(written.get("agentId").is_none());
        assert!(written.get("managerAgentId").is_none());
        assert!(written.get("managerSessionId").is_none());
    }

    /// A shell row's manager travels as the session id the phone lists that
    /// row under, beside the worker's Agent id.
    #[test]
    fn a_shell_manager_travels_by_its_session_id() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            agent_id: Some("agent-worker".into()),
            manager_session_id: Some("session-shell".into()),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "agentId": "agent-worker", "managerSessionId": "session-shell" })
        );
    }

    /// A dialog in the agent's terminal travels under the name the phone
    /// reads, and an older desktop's presentation reads as a plain wait.
    #[test]
    fn a_terminal_dialog_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("input".into()),
            terminal_dialog: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "input", "terminalDialog": true })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"input"}"#).unwrap();
        assert_eq!(older.terminal_dialog, None);
    }

    #[test]
    fn removable_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            agent_id: Some("agent-1".into()),
            removable: true,
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "agentId": "agent-1", "removable": true })
        );

        let older: SessionPresentation = serde_json::from_str(r#"{"agentId":"agent-1"}"#).unwrap();
        assert!(!older.removable);
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("removable")
                .is_none()
        );
    }

    /// The messages unsent text holds travel under the name the phone
    /// reads, and an older desktop's presentation reads as a plain wait.
    #[test]
    fn held_prompts_are_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("input".into()),
            held_prompts: Some(6),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "input", "heldPrompts": 6 })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"input"}"#).unwrap();
        assert_eq!(older.held_prompts, None);
    }

    /// A recovery wait travels under the name the phone's shared
    /// presentation type reads, and an older desktop's presentation reads
    /// as "no wait known".
    #[test]
    fn the_recovery_wait_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("error".into()),
            continues_at_ms: Some(1_700_000_600_000),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "error", "continuesAtMs": 1_700_000_600_000u64 })
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"error"}"#).unwrap();
        assert_eq!(older.continues_at_ms, None);
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("continuesAtMs")
                .is_none()
        );
    }

    /// A wait for a lead travels under the name the phone's shared
    /// presentation type reads, and an older desktop's presentation reads as
    /// the person's wait.
    #[test]
    fn a_wait_for_a_lead_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("blocked".into()),
            waits_for_lead: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "blocked", "waitsForLead": true })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"blocked"}"#).unwrap();
        assert_eq!(older.waits_for_lead, None);
    }

    /// A reached usage limit travels under the name the phone's shared
    /// presentation type reads, and an older desktop's presentation reads as
    /// no limit reached.
    #[test]
    fn a_reached_limit_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("error".into()),
            limit_resets_at_ms: Some(1_700_000_900_000),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "error", "limitResetsAtMs": 1_700_000_900_000u64 })
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"error"}"#).unwrap();
        assert_eq!(older.limit_resets_at_ms, None);
        // An older desktop sends Claude's limit dialog as any dialog (#4708).
        let dialog: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"input","terminalDialog":true}"#).unwrap();
        assert_eq!(
            (dialog.terminal_dialog, dialog.limit_resets_at_ms),
            (Some(true), None)
        );
        assert!(
            serde_json::to_value(older)
                .unwrap()
                .get("limitResetsAtMs")
                .is_none()
        );

        for odd in [
            "null",
            "0",
            "-1",
            "1.5",
            "8640000000000001",
            r#""soon""#,
            "{}",
        ] {
            let read = serde_json::from_str::<SessionPresentation>(&format!(
                r#"{{"displayState":"error","limitResetsAtMs":{odd}}}"#
            ));
            assert_eq!(read.unwrap().limit_resets_at_ms, None, "{odd}");
        }
    }

    #[test]
    fn an_agent_that_was_not_told_to_go_on_says_so_or_nothing() {
        let read = |untold: serde_json::Value| {
            let row = serde_json::json!({ "displayState": "waiting", "goOnUntold": untold });
            let read: SessionPresentation = serde_json::from_value(row).expect("the row reads");
            serde_json::to_value(read).unwrap()
        };
        assert_eq!(read(true.into())["goOnUntold"], true);
        for odd in [serde_json::Value::Null, false.into(), 7.into()] {
            let row = read(odd);
            assert_eq!(row.get("goOnUntold"), None);
            assert_eq!(row["displayState"], "waiting");
        }
    }

    #[test]
    fn a_model_change_that_waits_is_optional_and_an_unreadable_one_leaves_the_row_readable() {
        let read = |waits: &serde_json::Value| {
            serde_json::from_value::<SessionPresentation>(serde_json::json!({
                "displayState": "error", "modelChangeWaits": waits,
            }))
            .expect("the row reads")
        };
        let told = serde_json::json!({
            "group": "Claude and GPT models", "name": "Gemini 4 Neon",
            "after": "a_later_word", "told": true,
        });
        let mut untold = told.clone();
        untold.as_object_mut().unwrap().remove("told");
        for waits in [told, untold.clone()] {
            let row = serde_json::to_value(read(&waits)).unwrap();
            assert_eq!(row["modelChangeWaits"], waits);
        }
        untold.as_object_mut().unwrap().remove("name");
        for odd in [serde_json::Value::Null, 7.into(), untold] {
            let row = read(&odd);
            assert_eq!(row.model_change_waits, None, "{odd}");
            assert_eq!(row.display_state.as_deref(), Some("error"));
        }
    }

    #[test]
    fn a_model_offer_is_optional_and_an_unreadable_one_leaves_the_row_readable() {
        let offer = serde_json::json!({
            "group": "Claude and GPT models", "stop": "turn-4",
            "model": "gemini-4-neon", "name": "Gemini 4 Neon",
        });
        let read = |offer: &serde_json::Value| {
            serde_json::from_value::<SessionPresentation>(serde_json::json!({
                "displayState": "error", "goOnWithModel": offer,
            }))
            .expect("the row reads")
        };
        let row = read(&offer);
        let told = row.go_on_with_model.as_ref().expect("an offer");
        assert_eq!((told.moving, told.failed.as_deref()), (false, None));
        assert_eq!(serde_json::to_value(&row).unwrap()["goOnWithModel"], offer);

        let mut pressed = offer.clone();
        pressed["moving"] = true.into();
        pressed["failed"] = "a_later_word".into();
        let row = read(&pressed);
        assert_eq!(
            serde_json::to_value(&row).unwrap()["goOnWithModel"],
            pressed
        );

        let mut unnamed = offer;
        unnamed.as_object_mut().unwrap().remove("model");
        for odd in [serde_json::Value::Null, 7.into(), unnamed] {
            let row = read(&odd);
            assert_eq!(row.display_state.as_deref(), Some("error"));
            assert_eq!(row.go_on_with_model, None, "{odd}");
        }
    }

    #[test]
    fn catalog_answer_clock_is_optional_and_odd_values_leave_the_list_readable() {
        let mut wire = serde_json::to_value(catalog()).unwrap();
        assert!(wire.get("now_unix_ms").is_none());
        let read_back = |wire: &serde_json::Value| {
            let frame = frame::encode(wire, MAX_CATALOG_BYTES).unwrap();
            let listed = read(&mut frame.as_slice()).unwrap();
            assert_eq!(listed.sessions, catalog().sessions);
            serde_json::to_value(listed).unwrap()
        };
        for odd in serde_json::json!([0, -1, null, true, "42", 0.1, {}, 8640000000000001_u64])
            .as_array()
            .unwrap()
        {
            wire["now_unix_ms"] = odd.clone();
            assert!(read_back(&wire).get("now_unix_ms").is_none());
        }
        wire["now_unix_ms"] = serde_json::json!(1_750_000_000_000_u64);
        assert_eq!(read_back(&wire), wire);
    }

    #[test]
    fn working_turn_round_trips_without_requiring_either_peer_to_upgrade() {
        #[derive(Deserialize)]
        struct OldPhone {
            #[serde(rename = "displayState")]
            state: String,
        }
        let old = serde_json::json!({"displayState":"working"});
        let row: SessionPresentation = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), old);

        let wire = serde_json::json!({
            "compactingSinceMs":1_700_000_001_000_u64,
            "displayState":"working", "workingSinceMs":1_700_000_000_000_u64,
            "progressUnconfirmed":true, "programReport":"Running tests"
        });
        let mut current = catalog();
        current.sessions[0].presentation = Some(serde_json::from_value(wire.clone()).unwrap());
        let decoded = read(&mut encode(&current).unwrap().as_slice()).unwrap();
        let sent = serde_json::to_value(&decoded.sessions[0].presentation).unwrap();
        assert_eq!(sent, wire);
        assert_eq!(
            serde_json::from_value::<OldPhone>(sent).unwrap().state,
            "working"
        );
    }

    #[test]
    fn working_turn_preserves_text_and_emoji_style_and_marks_only_a_cut() {
        let reported = |text: &str| {
            let row: SessionPresentation = serde_json::from_value(serde_json::json!({
                "programReport": text
            }))
            .unwrap();
            row.program_report.unwrap()
        };
        assert_eq!(reported("⚠️ Retrying ⚠︎"), "⚠️ Retrying ⚠︎");
        let full = "🌱".repeat(280);
        assert_eq!(reported(&format!("{full} \n\u{200b}")), full);
        assert_eq!(
            reported(&format!("{full}!")),
            format!("{}…", "🌱".repeat(279))
        );
    }

    #[test]
    fn odd_working_turn_values_never_cost_the_catalog_a_row() {
        let far = serde_json::json!(8_640_000_000_000_001_u64);
        for (since, report) in [
            (serde_json::json!(-1), serde_json::json!({"msg":"odd"})),
            // The phone would count from 1970.
            (serde_json::json!(0), serde_json::json!("\u{0600}\u{fe0f}")),
            (
                serde_json::json!("soon"),
                serde_json::json!("\u{fffc}\u{13441}\u{16fe4}"),
            ),
            (far, serde_json::json!(" \u{200b}\n ")),
        ] {
            let row: SessionPresentation = serde_json::from_value(serde_json::json!({
                "displayState":"working", "workingSinceMs":since,
                "progressUnconfirmed":"yes", "programReport":report
            }))
            .unwrap();
            assert_eq!(
                serde_json::to_value(row).unwrap(),
                serde_json::json!({"displayState":"working"})
            );
        }
        let row: SessionPresentation = serde_json::from_value(serde_json::json!({
            "programReport": format!("  Run\r\n\"a\"\u{202e}\0\u{200b}\u{2028}{}  ", "🌱".repeat(500))
        })).unwrap();
        assert_eq!(
            serde_json::to_value(row).unwrap()["programReport"],
            format!("Run \"a\" {}…", "🌱".repeat(271))
        );
    }

    #[test]
    fn quiet_since_round_trips_and_bad_times_leave_the_catalog_intact() {
        let mut current = catalog();
        let old = serde_json::json!({"displayState":"working", "workingSinceMs":42});
        current.sessions[0].presentation = Some(serde_json::from_value(old.clone()).unwrap());
        let mut wire = serde_json::to_value(&current).unwrap();
        assert_eq!(wire["sessions"][0]["presentation"], old);
        let mut quiet = old.clone();
        quiet["quietSinceMs"] = 1_700_000_000_000_u64.into();
        wire["sessions"][0]["presentation"] = quiet.clone();
        let listed: HubCatalog = serde_json::from_value(wire.clone()).unwrap();
        let decoded = read(&mut encode(&listed).unwrap().as_slice()).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded.sessions[0].presentation).unwrap(),
            quiet
        );

        for bad in serde_json::json!([0, -1, "later", {}]).as_array().unwrap() {
            wire["sessions"][0]["presentation"]["quietSinceMs"] = bad.clone();
            assert_eq!(
                serde_json::from_value::<HubCatalog>(wire.clone()).unwrap(),
                current
            );
        }
    }

    #[test]
    fn heavy_turn_wait_round_trips_and_drops_unsafe_values_without_failing_catalog() {
        let wire = serde_json::json!({
            "displayState": "working",
            "heavyTurnWait": {
                "program": "cargo",
                "ahead": 2,
                "sinceMs": 1_700_000_000_000_u64
            }
        });
        let mut current = catalog();
        current.sessions[0].presentation = Some(serde_json::from_value(wire.clone()).unwrap());
        let decoded = read(&mut encode(&current).unwrap().as_slice()).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded.sessions[0].presentation).unwrap(),
            wire
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"working"}"#).unwrap();
        assert_eq!(older.heavy_turn_wait, None);

        // Unsafe program names (arguments, assignments, paths) are stripped, while
        // malformed counts or timestamps drop only the wait field.
        let sanitized: SessionPresentation = serde_json::from_value(serde_json::json!({
            "displayState": "working",
            "heavyTurnWait": {
                "program": "SECRET=123",
                "ahead": 1,
                "sinceMs": 1_700_000_000_000_u64
            }
        }))
        .unwrap();
        assert_eq!(
            sanitized.heavy_turn_wait,
            Some(HeavyTurnWait {
                program: None,
                ahead: 1,
                since_ms: 1_700_000_000_000,
            })
        );
        for bad in [
            serde_json::json!({"ahead": 0, "sinceMs": 1_700_000_000_000_u64}),
            serde_json::json!({"ahead": 1, "sinceMs": 0}),
            serde_json::json!("bad"),
        ] {
            let row: SessionPresentation = serde_json::from_value(serde_json::json!({
                "displayState": "working",
                "heavyTurnWait": bad
            }))
            .unwrap();
            assert_eq!(row.heavy_turn_wait, None);
        }
    }

    #[test]
    fn settled_message_time_is_optional_in_both_directions() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct OlderRow {
            agent_id: String,
        }

        let row = serde_json::json!({"agentId": "a", "settledAtMs": 1_700_000_000_123_u64, "stoppedAtMs": 1_700_000_000_124_u64});
        let mut current = catalog();
        current.sessions[0].presentation = Some(serde_json::from_value(row.clone()).unwrap());
        let bytes = encode(&current).unwrap();
        let received = read(&mut bytes.as_slice()).unwrap();
        let wire = serde_json::to_value(&received.sessions[0].presentation).unwrap();
        assert_eq!(wire, row);
        assert_eq!(
            serde_json::from_value::<OlderRow>(wire).unwrap().agent_id,
            "a"
        );
        assert_eq!(received.hub_catalog_version, 5);
        let old = serde_json::json!({"agentId": "a"});
        let older: SessionPresentation = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(older).unwrap(), old);
    }

    #[test]
    fn odd_settled_times_do_not_cost_the_phone_its_catalog() {
        let mut wire = serde_json::to_value(catalog()).unwrap();
        for bad in serde_json::json!([null, false, "1", {}, [], -1, 0, 0.5, 9007199254740992_u64])
            .as_array()
            .unwrap()
        {
            wire["sessions"][0]["presentation"] =
                serde_json::json!({"agentId": "a", "settledAtMs": bad, "stoppedAtMs": bad});
            let frame = frame::encode(&wire, MAX_CATALOG_BYTES).unwrap();
            let received = read(&mut frame.as_slice()).unwrap();
            assert_eq!(
                serde_json::to_value(&received.sessions[0].presentation).unwrap(),
                serde_json::json!({"agentId": "a"})
            );
        }
    }

    /// Only `true` is ever told of an unconfirmed cloud turn: a value this
    /// phone can't read is none, and costs neither the row nor the catalog
    /// (#4607).
    #[test]
    fn an_unconfirmed_cloud_turn_is_optional_in_both_directions() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct OlderRow {
            agent_id: String,
        }

        let received = |presentation: &serde_json::Value| {
            let mut wire = serde_json::to_value(catalog()).unwrap();
            wire["sessions"][0]["presentation"] = presentation.clone();
            let frame = frame::encode(&wire, MAX_CATALOG_BYTES).unwrap();
            let received = read(&mut frame.as_slice()).unwrap();
            assert_eq!(received.hub_catalog_version, 5);
            serde_json::to_value(&received.sessions[0].presentation).unwrap()
        };
        let told = serde_json::json!({"agentId": "a", "cloudTurnUnconfirmed": true});
        let older = serde_json::json!({"agentId": "a"});
        assert_eq!(received(&told), told);
        assert_eq!(
            serde_json::from_value::<OlderRow>(told).unwrap().agent_id,
            "a"
        );
        assert_eq!(received(&older), older);
        for odd in [
            serde_json::json!(null),
            serde_json::json!(false),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!({}),
            serde_json::json!([true]),
        ] {
            let row = serde_json::json!({"agentId": "a", "cloudTurnUnconfirmed": odd});
            assert_eq!(received(&row), older, "{odd}");
        }
    }

    /// Since when an Agent rests travels beside `exited`, which every phone
    /// knows, and an older desktop's row says none (#3928).
    #[test]
    fn since_when_an_agent_rests_is_optional_in_both_directions() {
        let rests = SessionPresentation {
            display_state: Some("exited".into()),
            resting_since_ms: Some(1_700_000_000_000),
            ..Default::default()
        };
        let wire = serde_json::to_value(&rests).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "exited", "restingSinceMs": 1_700_000_000_000u64 })
        );
        let read: SessionPresentation = serde_json::from_value(wire).unwrap();
        assert_eq!(read, rests);
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"exited"}"#).unwrap();
        assert_eq!(older.resting_since_ms, None);
    }

    /// Why recovery holds a waiting Agent, the account it waits for and its
    /// pin travel under the names the phone's shared presentation type
    /// reads, and an older desktop's presentation reads as a plain wait.
    #[test]
    fn the_recovery_hold_and_pin_are_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("error".into()),
            continues_at_ms: Some(1_700_000_600_000),
            held_reason: Some("pinned".into()),
            held_account: Some("Work".into()),
            recovery_pinned: Some(true),
            agent_settings: vec!["recovery_pinned".into()],
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "displayState": "error",
                "continuesAtMs": 1_700_000_600_000u64,
                "heldReason": "pinned",
                "heldAccount": "Work",
                "recoveryPinned": true,
                "agentSettings": ["recovery_pinned"],
            })
        );

        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"error","continuesAtMs":1700000600000}"#)
                .unwrap();
        assert_eq!(
            (older.held_reason, older.held_account, older.recovery_pinned),
            (None, None, None)
        );
        // A reason a newer desktop adds still reads, as a word.
        let newer: SessionPresentation =
            serde_json::from_str(r#"{"heldReason":"a_later_reason"}"#).unwrap();
        assert_eq!(newer.held_reason.as_deref(), Some("a_later_reason"));
    }

    #[test]
    fn follow_pull_request_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            follow_pull_request: Some(true),
            agent_settings: vec!["follow_pull_request".into()],
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "followPullRequest": true,
                "agentSettings": ["follow_pull_request"],
            })
        );

        let older: SessionPresentation = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(older.follow_pull_request, None);
    }

    #[test]
    fn an_agents_pull_request_is_optional_and_a_bad_one_never_costs_the_catalog() {
        use serde_json::json;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct OlderRow {
            follow_pull_request: bool,
        }

        let received = |row: serde_json::Value| {
            let mut wire = serde_json::to_value(catalog()).unwrap();
            wire["sessions"][0]["presentation"] = row;
            let frame = frame::encode(&wire, MAX_CATALOG_BYTES).unwrap();
            let catalog = read(&mut frame.as_slice()).unwrap();
            serde_json::to_value(&catalog.sessions[0].presentation).unwrap()
        };
        let older = json!({"followPullRequest": true});
        assert_eq!(received(older.clone()), older);
        let pr = json!({"number": 42, "url": "https://example.org/pull/42", "state": "open", "checksFailed": true});
        let mut row = json!({"followPullRequest": true, "pullRequest": pr});
        assert_eq!(received(row.clone()), row);
        assert!(
            serde_json::from_value::<OlderRow>(row.clone())
                .unwrap()
                .follow_pull_request
        );
        row["pullRequest"]["state"] = json!("later");
        let mut newer = row.clone();
        newer["pullRequest"]["extra"] = json!(1);
        assert_eq!(received(newer), row);
        for bad in [
            json!(null),
            json!(false),
            json!({}),
            json!([42, "https://example.org/pull/42", "open", false]),
        ] {
            row["pullRequest"] = bad;
            assert_eq!(received(row.clone()), older);
        }
        for (key, value) in [
            ("number", json!(0)),
            ("number", json!(1.5)),
            ("url", json!("http://example.org")),
            ("url", json!("https://")),
            ("state", json!(false)),
            ("checksFailed", json!("true")),
        ] {
            row["pullRequest"] = pr.clone();
            row["pullRequest"][key] = value;
            assert_eq!(received(row.clone()), older, "{key}");
        }
    }

    /// A sign-out travels beside the input wait older phones show, under the
    /// name the phone's shared presentation type reads.
    #[test]
    fn a_sign_out_rides_beside_the_input_wait() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("input".into()),
            signed_out: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "input", "signedOut": true })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"input"}"#).unwrap();
        assert_eq!(older.signed_out, None);
    }

    /// A usage-limit stop travels beside the error older phones show, and odd
    /// values never break the catalog (#4724).
    #[test]
    fn an_at_limit_stop_rides_beside_error_and_ignores_odd_values() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("error".into()),
            at_limit: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "error", "atLimit": true })
        );
        for raw in [
            r#"{"displayState":"error"}"#,
            r#"{"displayState":"error","atLimit":false}"#,
            r#"{"displayState":"error","atLimit":"yes"}"#,
            r#"{"displayState":"error","atLimit":1}"#,
            r#"{"displayState":"error","atLimit":null}"#,
        ] {
            let parsed: SessionPresentation = serde_json::from_str(raw).unwrap();
            assert_eq!(parsed.at_limit, None, "{raw}");
        }
    }

    /// A wait after a passing fault travels beside the waiting state older
    /// phones show, under the names the phone's shared presentation type
    /// reads.
    #[test]
    fn a_recovery_fault_is_optional_in_both_directions() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("waiting".into()),
            recovery_fault: Some(SessionRecoveryFault {
                cause: Some("overloaded".into()),
                attempt_id: Some("attempt-1".into()),
            }),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "displayState": "waiting",
                "recoveryFault": { "cause": "overloaded", "attemptId": "attempt-1" },
            })
        );
        let unknown: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"waiting","recoveryFault":{}}"#).unwrap();
        assert_eq!(
            unknown.recovery_fault,
            Some(SessionRecoveryFault::default())
        );
        for unread in [
            r#"{"displayState":"waiting"}"#,
            r#"{"displayState":"waiting","recoveryFault":null}"#,
            r#"{"displayState":"waiting","recoveryFault":"soon"}"#,
            r#"{"displayState":"waiting","recoveryFault":{"cause":7}}"#,
        ] {
            let shown: SessionPresentation = serde_json::from_str(unread).unwrap();
            assert_eq!(shown.recovery_fault, None, "{unread}");
            assert_eq!(shown.display_state.as_deref(), Some("waiting"), "{unread}");
        }
    }

    /// A move to another account travels beside the connecting state older
    /// phones show, under the name the phone's shared presentation type
    /// reads.
    #[test]
    fn a_switching_account_rides_beside_the_connecting_state() {
        let mut current = catalog();
        current.sessions[0].presentation = Some(SessionPresentation {
            display_state: Some("connecting".into()),
            switching_account: Some(true),
            ..Default::default()
        });
        let encoded = encode(&current).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), current);
        let wire = serde_json::to_value(&current.sessions[0].presentation).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({ "displayState": "connecting", "switchingAccount": true })
        );
        let older: SessionPresentation =
            serde_json::from_str(r#"{"displayState":"connecting"}"#).unwrap();
        assert_eq!(older.switching_account, None);
    }

    /// The failure summary is optional both ways: an older desktop sends
    /// none, which a newer phone reads as "no exit recorded", and an entry
    /// without one writes nothing an older phone could trip on.
    #[test]
    fn the_failure_summary_is_optional_both_ways() {
        let mut served = catalog();
        served.sessions[0].failure = Some(SessionFailureSummary {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "terminal-1".into(),
            occurred_unix_ms: "1700000000000".into(),
        });
        let encoded = encode(&served).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), served);
        let wire = serde_json::to_value(&served.sessions[0]).unwrap();
        assert_eq!(
            wire["failure"],
            serde_json::json!({
                "code": "provider_exited_at_sign_in",
                "terminal_epoch": "terminal-1",
                "occurred_unix_ms": "1700000000000",
            })
        );

        let without = serde_json::to_value(entry()).unwrap();
        assert!(without.get("failure").is_none());
        let older: HubCatalogEntry = serde_json::from_value(without).unwrap();
        assert_eq!(older.failure, None);
    }

    /// Like `chat_sessions`: a phone that predates the field reads a
    /// catalog that carries it, and a desktop that predates it sends none,
    /// which a newer phone reads as "send V1 here".
    #[test]
    fn the_push_registration_capability_is_optional_both_ways() {
        #[derive(Deserialize)]
        struct OlderPhoneCatalog {
            hub_catalog_version: u16,
            sessions: Vec<HubCatalogEntry>,
        }

        let mut served = catalog();
        served.push_registration = Some(crate::push::PUSH_REGISTRATION_VERSION);
        let encoded = encode(&served).unwrap();
        assert_eq!(read(&mut encoded.as_slice()).unwrap(), served);
        let older: OlderPhoneCatalog = serde_json::from_slice(&encoded[4..]).unwrap();
        assert_eq!(
            (older.hub_catalog_version, older.sessions.len()),
            (HUB_CATALOG_VERSION, 1)
        );

        let without = serde_json::to_value(catalog()).unwrap();
        assert!(without.get("push_registration").is_none());
        let from_older_desktop: HubCatalog = serde_json::from_value(without).unwrap();
        assert_eq!(from_older_desktop.push_registration, None);
    }

    /// 구조체 리터럴인 것이 의도다: 매니페스트에 필드가 늘면 컴파일이 깨져
    /// 허용 목록을 다시 보게 된다.
    fn entry() -> HubCatalogEntry {
        HubCatalogEntry {
            session_id: "session-1".to_string(),
            session_name: Some("잉? 다시 어두워짐".to_string()),
            display_title: Some("mobile".to_string()),
            presentation: None,
            workspace_id: "workspace-1".to_string(),
            session_class: "agent".to_string(),
            lifecycle: "running".to_string(),
            provider_id: "claude".to_string(),
            runner_principal: "principal-1".to_string(),
            runner_instance: "instance-1".to_string(),
            channel_epoch: "epoch-1".to_string(),
            host_instance_id: "host-1".to_string(),
            terminal_epoch: "terminal-1".to_string(),
            capabilities: vec!["terminal_stream".to_string()],
            launch_program: Some("zsh".to_string()),
            conversation: false,
            background_work: false,
            approval_answer: false,
            question_answer: false,
            conversation_watch: false,
            prompt_while_working: false,
            prompt_images: false,
            paste_images: false,
            mark_read: false,
            last_conversation: false,
            resume_session: false,
            failure: None,
            box_id: "box-1".to_string(),
            box_label: "노트북".to_string(),
        }
    }

    fn catalog() -> HubCatalog {
        HubCatalog {
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: vec![entry()],
            unreachable: vec![UnreachableBox {
                box_id: "box-2".to_string(),
                box_label: "gate1".to_string(),
                detail: "시간이 초과되었습니다".to_string(),
            }],
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
        }
    }

    fn account(user: &str) -> HostMachine {
        HostMachine {
            user: user.to_string(),
            host_key_fingerprints: vec![crate::fingerprint::of_der(b"an ssh host key")],
        }
    }

    #[test]
    fn the_largest_direct_list_fits_beside_a_large_catalog() {
        let mut full = catalog();
        full.sessions = (0..2_000)
            .map(|index| HubCatalogEntry {
                session_id: format!("session-{index}"),
                ..entry()
            })
            .collect();
        let text = "é".repeat(128);
        full.direct_hosts = Some(vec![
            DirectHost {
                id: text.clone(),
                name: text.clone(),
                host: text.clone(),
                user: text,
                port: u16::MAX,
                installed: false,
                host_key_fingerprint: Some(crate::fingerprint::of_der(b"host"))
            };
            MAX_DIRECT_HOSTS
        ]);
        let bytes = encode(&full).unwrap();
        let added = serde_json::to_vec(&full.direct_hosts).unwrap().len();
        println!(
            "direct hosts {added} bytes, framed catalog {} bytes",
            bytes.len()
        );
        assert!(added <= MAX_DIRECT_HOSTS_BYTES);
        assert!(bytes.len() - 4 <= MAX_CATALOG_BYTES);
        assert_eq!(read(&mut bytes.as_slice()).unwrap(), full);

        // JSON escaping can take a list of the same width right up to the byte limit.
        let mut left = MAX_DIRECT_HOSTS_BYTES - added;
        for row in full.direct_hosts.as_mut().unwrap() {
            for text in [&mut row.id, &mut row.name, &mut row.host, &mut row.user] {
                let escaped = left.min(256);
                *text = "\\".repeat(escaped) + &"a".repeat(256 - escaped);
                left -= escaped;
            }
        }
        assert_eq!(
            serde_json::to_vec(&full.direct_hosts).unwrap().len(),
            MAX_DIRECT_HOSTS_BYTES
        );
        let largest = encode(&full).unwrap();
        println!("with maximum escaping {} bytes", largest.len());
        assert_eq!(read(&mut largest.as_slice()).unwrap(), full);
    }

    #[test]
    fn a_list_of_servers_with_an_unreadable_row_says_nothing() {
        use serde_json::json;
        let mut wire = json!(catalog());
        assert!(wire.get("direct_hosts").is_none());
        let good = json!({"id":"dev","name":"Dev","host":"dev.example","port":65535,
            "user":"me","installed":true, "host_key_fingerprint":crate::fingerprint::of_der(b"host")});
        let mut bad_rows = vec![json!(null)];
        for (field, value) in [
            ("port", json!(0)),
            ("port", json!(65536)),
            ("port", json!("22")),
            ("user", json!("é".repeat(129))),
            ("name", json!("a".repeat(257))),
            ("host", json!("a".repeat(257))),
            ("id", json!("a".repeat(257))),
            ("installed", json!(1)),
            ("host_key_fingerprint", json!("SHA256:short")),
            (
                "host_key_fingerprint",
                json!(format!("SHA256:{}", "?".repeat(43))),
            ),
        ] {
            let mut bad = good.clone();
            bad[field] = value;
            bad_rows.push(bad);
        }
        let failed =
            json!({"id":"box","name":"Box","host":"box","port":1,"user":"you","installed":false});
        let mut newer = good.clone();
        newer["future"] = true.into();
        let mut read = |list| {
            wire["direct_hosts"] = list;
            let frame = frame::encode(&wire, MAX_CATALOG_BYTES).unwrap();
            json!(super::read(&mut frame.as_slice()).unwrap())
        };
        assert_eq!(
            read(json!([newer, failed]))["direct_hosts"],
            json!([good, failed])
        );
        assert_eq!(read(json!([]))["direct_hosts"], json!([]));
        for bad in bad_rows {
            let list = read(json!([good, bad]));
            assert!(list.get("direct_hosts").is_none(), "{bad}");
        }
        for bad in [json!(null), json!("?"), json!(vec![good; 129])] {
            assert!(read(bad).get("direct_hosts").is_none());
        }
    }

    #[test]
    fn hub_box_label_is_optional_and_sanitized() {
        let mut cat = catalog();
        cat.name_box_labeled(
            "box-2".into(),
            account("dev"),
            Some("  Build\u{202E} Box\n "),
        );
        let encoded = encode(&cat).unwrap();
        let decoded = read(&mut encoded.as_slice()).unwrap();
        assert_eq!(decoded.boxes.len(), 1);
        assert_eq!(decoded.boxes[0].box_label.as_deref(), Some("Build Box"));

        // Older desktops omit box_label; newer phones decode it as None.
        let mut without_label = serde_json::to_value(&cat).unwrap();
        without_label["boxes"][0]
            .as_object_mut()
            .unwrap()
            .remove("box_label");
        let parsed: HubCatalog = serde_json::from_value(without_label).unwrap();
        assert_eq!(parsed.boxes[0].box_label, None);

        // A wrong JSON type in box_label yields None without dropping the box or its account.
        for bad in [serde_json::json!(42), serde_json::json!({ "name": "x" })] {
            let mut wrong_type = serde_json::to_value(&cat).unwrap();
            wrong_type["boxes"][0]["box_label"] = bad;
            let parsed: HubCatalog = serde_json::from_value(wrong_type).unwrap();
            assert_eq!(parsed.boxes.len(), 1);
            assert_eq!(parsed.boxes[0].box_id, "box-2");
            assert_eq!(parsed.boxes[0].account, account("dev"));
            assert_eq!(parsed.boxes[0].box_label, None);
        }
    }

    /// Whether a person gave a row's title crosses as the flag alone: absent
    /// from an older computer, and from one whose title was made up.
    #[test]
    fn a_given_title_is_an_optional_flag() {
        let older: SessionPresentation = serde_json::from_str("{}").unwrap();
        assert_eq!(older.title_given, None);
        assert_eq!(serde_json::to_string(&older).unwrap(), "{}");
        let given = SessionPresentation {
            title_given: Some(true),
            ..SessionPresentation::default()
        };
        let written = serde_json::to_value(&given).unwrap();
        assert_eq!(written, serde_json::json!({ "titleGiven": true }));
        assert_eq!(
            serde_json::from_value::<SessionPresentation>(written).unwrap(),
            given
        );
    }

    /// The boxes a computer read rows from cross with their accounts, and
    /// only when it read some: an older computer's catalog reads as none,
    /// and an older phone ignores them (#2247).
    #[test]
    fn the_boxes_are_optional_both_ways() {
        let older = encode(&catalog()).expect("encodes");
        assert!(read(&mut older.as_slice()).expect("reads").boxes.is_empty());
        let wire = serde_json::to_value(catalog()).expect("to value");
        assert!(wire.get("boxes").is_none());

        let mut current = catalog();
        current.boxes = vec![HubBox::checked("box-2".into(), account("dev")).expect("well formed")];
        let framed = encode(&current).expect("encodes");
        assert_eq!(read(&mut framed.as_slice()).expect("reads"), current);
        assert_eq!(
            serde_json::to_value(&current).expect("to value")["boxes"],
            serde_json::json!([{
                "box_id": "box-2",
                "user": "dev",
                "host_key_fingerprints": [crate::fingerprint::of_der(b"an ssh host key")],
            }])
        );
    }

    /// A box this build can't read, or whose account it can't tell from
    /// another's, is left out, and the catalog still reads: a later computer
    /// may say more of a box (#2247).
    #[test]
    fn a_box_this_build_cannot_tell_apart_is_left_out() {
        let mut wire = serde_json::to_value(catalog()).expect("to value");
        let good = serde_json::json!({
            "box_id": "box-2",
            "user": "dev",
            "host_key_fingerprints": [crate::fingerprint::of_der(b"an ssh host key")],
            "a_later_field": { "any": "shape" },
        });
        let mut no_user = good.clone();
        no_user["user"] = "".into();
        let mut raw_key = good.clone();
        raw_key["host_key_fingerprints"] = serde_json::json!(["ssh-ed25519 AAAAC3Nza"]);
        let mut no_box = good.clone();
        no_box["box_id"] = "".into();
        wire["boxes"] = serde_json::json!([no_user, good, raw_key, 7, no_box]);
        let framed = frame::encode(&wire, MAX_CATALOG_BYTES).expect("encodes");
        let read = read(&mut framed.as_slice()).expect("the catalog still reads");
        assert_eq!(
            read.boxes,
            vec![HubBox::checked("box-2".into(), account("dev")).expect("well formed")]
        );
        assert_eq!(read.sessions, catalog().sessions);
        assert_eq!(HubBox::checked("box-2".into(), account("")), None);
        assert_eq!(HubBox::checked(String::new(), account("dev")), None);

        let mut nine = account("dev");
        nine.host_key_fingerprints = (0..=MOST_BOX_KEYS)
            .map(|key| crate::fingerprint::of_der(&[key as u8]))
            .collect();
        assert_eq!(HubBox::checked("box-2".into(), nine.clone()), None);
        wire["boxes"] = serde_json::json!([{
            "box_id": "box-2", "user": "dev", "host_key_fingerprints": nine.host_key_fingerprints,
        }]);
        let framed = frame::encode(&wire, MAX_CATALOG_BYTES).expect("encodes");
        assert!(
            super::read(&mut framed.as_slice())
                .expect("reads")
                .boxes
                .is_empty()
        );

        for other in [
            serde_json::Value::Null,
            serde_json::json!({ "box-2": "dev" }),
        ] {
            wire["boxes"] = other;
            let framed = frame::encode(&wire, MAX_CATALOG_BYTES).expect("encodes");
            let read = super::read(&mut framed.as_slice()).expect("the catalog still reads");
            assert!(read.boxes.is_empty());
        }
    }

    /// A catalog naming as many boxes as it may, each at its largest, fits
    /// well inside the frame and reads back whole; a box past the most is
    /// neither written nor read (#2247).
    #[test]
    fn the_largest_boxes_fit_the_frame() {
        let largest = |index: usize| HostMachine {
            user: "u".repeat(crate::offer::LONGEST_USER),
            host_key_fingerprints: (0..MOST_BOX_KEYS)
                .map(|key| crate::fingerprint::of_der(&[index as u8, key as u8]))
                .collect(),
        };
        let mut current = catalog();
        for index in 0..=MOST_BOXES {
            let box_id = format!("{index:04}{}", "b".repeat(LONGEST_BOX_ID - 4));
            current.name_box(box_id, largest(index));
        }
        assert_eq!(current.boxes.len(), MOST_BOXES);
        let framed = encode(&current).expect("encodes");
        assert!(
            framed.len() <= MAX_CATALOG_BYTES / 8,
            "{} bytes of boxes",
            framed.len()
        );
        assert_eq!(read(&mut framed.as_slice()).expect("reads"), current);

        let mut wire = serde_json::to_value(&current).expect("to value");
        let extra = serde_json::to_value(&current.boxes[0]).expect("to value");
        wire["boxes"].as_array_mut().expect("a list").push(extra);
        let framed = frame::encode(&wire, MAX_CATALOG_BYTES).expect("encodes");
        assert_eq!(
            read(&mut framed.as_slice()).expect("reads").boxes,
            current.boxes
        );
    }

    #[test]
    fn round_trips_between_the_two_halves() {
        let framed = encode(&catalog()).expect("encodes");
        assert_eq!(read(&mut framed.as_slice()).expect("reads"), catalog());
        assert_eq!(
            catalog().sessions[0].display_title.as_deref(),
            Some("mobile")
        );
    }

    #[test]
    fn rejects_a_version_this_build_does_not_read() {
        let mut future = catalog();
        future.hub_catalog_version = HUB_CATALOG_VERSION + 1;
        let framed = frame::encode(&future, MAX_CATALOG_BYTES).expect("encodes");
        assert_eq!(
            read(&mut framed.as_slice()).expect_err("unsupported"),
            DocumentError::UnsupportedVersion {
                document: DOCUMENT.name,
                found: HUB_CATALOG_VERSION + 1
            }
        );
    }

    /// 대답하지 못한 상자가 목록에서 사라지지 않는다는 것.
    #[test]
    fn carries_unreachable_boxes_across_the_wire() {
        let framed = encode(&catalog()).expect("encodes");
        let decoded = read(&mut framed.as_slice()).expect("reads");
        assert_eq!(decoded.unreachable.len(), 1);
        assert_eq!(decoded.unreachable[0].box_label, "gate1");
    }

    /// `launch_program` 이 없는 옛 문서도 읽힌다는 것 — `#[serde(default)]` 가
    /// 그 자리에 있는 이유이고, 없으면 옛 노트북에 붙은 폰이 목록을 통째로
    /// 못 읽는다.
    #[test]
    fn tolerates_a_document_without_launch_program() {
        let mut value = serde_json::to_value(catalog()).expect("to value");
        value["sessions"][0]
            .as_object_mut()
            .expect("object")
            .remove("launch_program");
        let body = serde_json::to_vec(&value).expect("to vec");
        let mut framed = u32::try_from(body.len())
            .expect("fits")
            .to_be_bytes()
            .to_vec();
        framed.extend_from_slice(&body);

        let decoded = read(&mut framed.as_slice()).expect("reads");
        assert_eq!(decoded.sessions[0].launch_program, None);
    }

    /// 세션의 capability token 이 이 문서의 모양에 아예 없다는 것.
    ///
    /// 이름으로 검사하는 이유: 누군가 필드를 더할 때 이 시험이 먼저 깨져야
    /// 하고, 타입으로는 "없음" 을 표현할 수 없다.
    #[test]
    fn the_document_has_no_field_that_could_carry_a_capability_token() {
        let value = serde_json::to_value(entry()).expect("to value");
        let fields: Vec<&String> = value.as_object().expect("object").keys().collect();
        for forbidden in ["capability_token", "socket_path", "pid"] {
            assert!(
                !fields.iter().any(|name| name.as_str() == forbidden),
                "{forbidden} 이 폰으로 나가는 문서에 들어왔습니다: {fields:?}"
            );
        }
    }

    #[test]
    fn unfinished_presentation_round_trips_and_discards_unreadable_entries() {
        let valid = SessionUnfinished {
            episode: "rest:term:ep1:1".into(),
            trigger: "stopped".into(),
            worktree: Some(SessionUnfinishedWorktree {
                uncommitted_files: 3,
                unpushed_commits: 1,
                branch: Some("agent/auth-refresh".into()),
            }),
            cause: None,
            last_sentence: Some("Stopped before committing.".into()),
            observed_at_ms: 1_700_000_000_000,
            dismissable: true,
        };
        let shown = SessionPresentation {
            unfinished: Some(valid.clone()),
            ..SessionPresentation::default()
        };
        let round_tripped: SessionPresentation =
            serde_json::from_value(serde_json::to_value(&shown).unwrap()).unwrap();
        assert_eq!(round_tripped.unfinished, Some(valid));

        // Newer unknown trigger, bad episode, or zero-count worktree degrade safely.
        let future_trigger: SessionPresentation = serde_json::from_value(serde_json::json!({
            "unfinished": {
                "episode": "ep-1",
                "trigger": "future_trigger",
                "observedAtMs": 1_700_000_000_000u64,
                "dismissable": true,
                "extraField": 42
            }
        }))
        .unwrap();
        assert_eq!(future_trigger.unfinished, None);

        let cleaned: SessionPresentation = serde_json::from_value(serde_json::json!({
            "unfinished": {
                "episode": "ep-2",
                "trigger": "ended",
                "worktree": { "uncommittedFiles": 0, "unpushedCommits": 0 },
                "cause": "future_cause",
                "observedAtMs": 1_700_000_000_000u64,
                "extraField": "ignored"
            }
        }))
        .unwrap();
        let entry = cleaned.unfinished.expect("valid entry kept");
        assert_eq!(entry.worktree, None);
        assert_eq!(entry.cause, None);
        assert!(!entry.dismissable);
    }
}
