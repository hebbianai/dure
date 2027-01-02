use crate::{
    alert_line::{alert_title, allows_once, chat_line, chat_permission, whole_request},
    hub_conversation::{
        self, AgentChatActionInput, AgentChatTarget, AgentChatTimelineInput, ApprovalAnswerInput,
        PromptInput,
    },
    hub_personal::{self, Answered},
    hub_store::HubEntry,
    limit_alert::LimitCopy,
    CommandError, HubProbe, HubProbeSession,
};
use dure_hub_protocol::{
    agent_chat::{
        AgentChatActionState, AgentChatAnswer, AgentChatRefusal, AgentChatTimeline,
        AgentChatTimelineOutcome, HubAgentChatTimelineResult,
    },
    allow::{AllowShown, ALLOW_ONCE},
    catalog::SessionApprovalRequest,
    conversation::{AgentPromptState, HubAgentPromptResult},
    hello::HubRequest,
    notice::{is_answer_notice, NoticeReply},
    push::{
        PushAlertContext, PushApproval, PushChatApproval, PushId, PushLanguage, PushPreference,
        PushRefusal, PushReply, PUSH_ALERT_CONTEXT_KEY, PUSH_APPROVAL_CATEGORY,
        PUSH_CHAT_APPROVAL_CATEGORY, PUSH_REPLY_CATEGORY, PUSH_WHOLE_APPROVAL_CATEGORY,
        PUSH_WHOLE_CHAT_APPROVAL_CATEGORY,
    },
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{ipc::Channel, Manager};
use tauri_plugin_notification::{Action, ActionType, NotificationExt};

/// A tapped alert, for the screen to open its agent as a tap on its row would.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushActivation {
    /// The paired computer the alert came from (`HubEntry::id`): another
    /// computer may list an agent under the same key.
    hub: String,
    /// The phone's catalog key for the agent (`PushId`).
    session_id: String,
    /// A group tap opens Work even when the representative has gone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    open_work: bool,
    /// Allow once or Deny, pressed while approvals need Face ID: the screen
    /// answers it past its approval sheet, as a Needs you card does.
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<ActivationAnswer>,
    /// Open the agent before checking the press against the computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_answer: Option<Box<ChatPress>>,
    /// The conversation a message's alert is about, which the tap opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    talk: Option<ActivationTalk>,
    /// A reply for the agent's own composer, only from our local notice.
    #[serde(skip_serializing_if = "Option::is_none")]
    unsent: Option<UnsentAnswer>,
}

/// The action the person chose and the alert they saw. Only the phone
/// knows these words. They stay out of logs and the push service.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct ChatPress {
    approval: PushChatApproval,
    choice: String,
    category: String,
    shown: String,
}

impl std::fmt::Debug for ChatPress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatPress")
            .field("approval", &self.approval)
            .finish_non_exhaustive()
    }
}

/// The conversation a tap opens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActivationTalk {
    conversation: String,
    /// The answer typed on the alert that did not get there, for the
    /// conversation's field.
    #[serde(skip_serializing_if = "Option::is_none")]
    unsent: Option<UnsentAnswer>,
}

/// An answer the person typed on an alert, as it was not sent.
#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnsentAnswer {
    text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    uncertain: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    conversation_changed: bool,
    /// Chat and kept messages retry with this ID. A terminal box uses it
    /// only to recognize another tap on the same returned reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interaction_session_id: Option<String>,
}

impl std::fmt::Debug for UnsentAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnsentAnswer").finish_non_exhaustive()
    }
}

/// The key beside [`PUSH_ALERT_CONTEXT_KEY`] under which this phone's own
/// notice carries an [`UnsentAnswer`].
const UNSENT_KEY: &str = "unsent";

/// The approval an alert's action answers, and how.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationAnswer {
    choice: &'static str,
    attention_id: String,
    terminal_epoch: String,
    /// What the alert said. The screen lets Allow once through only when that
    /// is the whole request.
    shown: String,
}

impl PushActivation {
    /// The activation a tap on this delivered alert asks for, read from the
    /// alert's whole JSON payload. None for an alert that names no agent, or
    /// no computer in `hubs`.
    fn from_payload(payload: &[u8], hubs: &[HubEntry]) -> Option<Self> {
        let context = PushAlertContext::from_payload(payload);
        let talk = context.message().map(|(conversation, _)| ActivationTalk {
            conversation: conversation.to_string(),
            unsent: None,
        });
        Some(Self {
            hub: paired(hubs, context.hub.as_deref()?)?.id.clone(),
            open_work: context.opens_work(),
            session_id: context.session?.into(),
            chat_answer: None,
            answer: None,
            talk,
            unsent: None,
        })
    }

    /// [`Self::from_payload`], for a notice this phone posted itself
    /// ([`FailureNotice`]). Only such a one puts words into a field: what a
    /// push carries under that key is not read.
    fn from_own_notice(payload: &[u8], hubs: &[HubEntry]) -> Option<Self> {
        let mut activation = Self::from_payload(payload, hubs)?;
        let unsent = serde_json::from_slice::<serde_json::Value>(payload)
            .ok()
            .and_then(|mut notice| serde_json::from_value(notice.get_mut(UNSENT_KEY)?.take()).ok());
        if let Some(talk) = &mut activation.talk {
            talk.unsent = unsent;
        } else {
            activation.unsent = unsent;
        }
        Some(activation)
    }

    /// Whether it brings back an answer the person typed, which is nowhere else.
    fn has_words(&self) -> bool {
        self.unsent.is_some() || self.talk.as_ref().is_some_and(|talk| talk.unsent.is_some())
    }
}

/// The paired computer `hub` names (`HubEntry::id`), or None.
///
/// Every tap, answer and reply from an alert goes through here: an alert
/// from a computer this phone does not hold, such as one it forgot, opens
/// nothing and answers nothing. The push service fills in the alert's
/// computer from the certificate that signed the request, so the computer
/// cannot name another.
fn paired<'a>(hubs: &'a [HubEntry], hub: &str) -> Option<&'a HubEntry> {
    hubs.iter().find(|entry| entry.id == hub)
}

/// The computers this phone is paired with. Empty when the store cannot be
/// read: no alert is then from a paired computer.
fn paired_hubs(app: &tauri::AppHandle) -> Vec<HubEntry> {
    crate::hub_store_path(app)
        .ok()
        .and_then(|path| crate::hub_store::load(&path).ok())
        .map(|document| document.hubs)
        .unwrap_or_default()
}

/// A tap on a delivered alert, or on a notice this phone posted about one
/// (`own`): the screen opens its agent, or the conversation its message is in.
pub fn open_from_alert(app: &tauri::AppHandle, payload: &[u8], own: bool) {
    let read = if own {
        PushActivation::from_own_notice
    } else {
        PushActivation::from_payload
    };
    if let Some(activation) = read(payload, &paired_hubs(app)) {
        app.state::<PushActivations>().offer(activation);
    }
}

/// The Host choice Allow once sends.
const APPROVE: &str = "approve";

/// The alert actions that answer an approval, and the Host choice each sends.
const ALLOW_ONCE_ACTION: (&str, &str) = ("dure.approval.approve", APPROVE);
const DENY_ACTION: (&str, &str) = ("dure.approval.deny", "deny");

/// What [`push_alert_actions`] registers for approval alerts: Allow once only
/// where the alert's text is the whole request.
const APPROVAL_CATEGORIES: [(&str, &[(&str, &str)]); 4] = [
    (PUSH_APPROVAL_CATEGORY, &[DENY_ACTION]),
    (
        PUSH_WHOLE_APPROVAL_CATEGORY,
        &[ALLOW_ONCE_ACTION, DENY_ACTION],
    ),
    (PUSH_CHAT_APPROVAL_CATEGORY, &[DENY_ACTION]),
    (
        PUSH_WHOLE_CHAT_APPROVAL_CATEGORY,
        &[ALLOW_ONCE_ACTION, DENY_ACTION],
    ),
];

/// The Host choice an alert action sends, or none for any other action.
pub fn action_choice(action: &str) -> Option<&'static str> {
    [ALLOW_ONCE_ACTION, DENY_ACTION]
        .into_iter()
        .find(|(id, _)| *id == action)
        .map(|(_, choice)| choice)
}

/// Leave the system time to post the local notice and complete the response.
const PRESS_BUDGET: Duration = Duration::from_secs(20);

/// The text action [`push_alert_actions`] registers under [`PUSH_REPLY_CATEGORY`].
pub const REPLY_ACTION: &str = "dure.reply.send";

/// The screen's approval preference and alert copy, kept here for alert
/// actions, which run when no screen does. The screen owns them and sends
/// them again whenever they change; this file is only their mirror.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AlertActions {
    /// Face ID before an approval (the screen's `approvalBiometric`). The
    /// approval actions then open the app, whose approval sheet asks.
    owner_check: bool,
    /// Name the agent and what it asks or said in its alerts (the screen's
    /// `alertDetails`). Off, or from a mirror older than the setting, the
    /// notification service extension leaves every alert generic.
    #[serde(default)]
    details: bool,
    approve: String,
    deny: String,
    /// What an approval alert says under a request it does not show all of.
    /// Empty in a mirror older than the sentence.
    #[serde(default)]
    more: String,
    /// What the phone says when an answer from an alert did not land.
    failed: String,
    #[serde(default)]
    gone: String,
    #[serde(default)]
    unconfirmed: String,
    /// The body of a failed turn's alert, distinct from an answer that did
    /// not land (`failed`). An older mirror leaves the relay's text intact.
    #[serde(default)]
    pub(crate) turn_failed: String,
    /// The body of a Chat turn's alert when delivery could not be confirmed.
    /// Empty in an older mirror, which keeps `turn_failed`.
    #[serde(default)]
    pub(crate) delivery_unconfirmed: String,
    /// The reply action, its send button and its field's placeholder.
    reply: String,
    send: String,
    placeholder: String,
    /// What the phone says when a reply from an alert did not land.
    reply_failed: String,
    /// The same for an answer to an agent's message. Empty in a mirror older
    /// than it, which says `reply_failed`.
    #[serde(default)]
    answer_failed: String,
    /// The line that names the server a relayed notice came from, with
    /// `{server}` where its name goes. Empty in a mirror older than it: such
    /// a notice then keeps the relay's sentence.
    #[serde(default)]
    via: String,
    /// Work summary copy, absent in older mirrors.
    #[serde(default)]
    summary_one: String,
    #[serde(default)]
    summary_many: String,
    /// The title for agents that stopped together, absent in earlier mirrors.
    #[serde(default)]
    pub(crate) stopped_agents: String,
    /// The title of a message from a command on a server, with `{server}`
    /// where the server's name goes. Empty in a mirror older than it: such a
    /// message then keeps the relay's sentence.
    #[serde(default)]
    server_command_title: String,
    /// What a limit notice's alert says from its facts. None in a mirror
    /// older than them, and for sentences this version can't read: such an
    /// alert then says the computer's text, and the others keep their words.
    #[serde(
        default,
        deserialize_with = "crate::limit_alert::readable",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) limit: Option<LimitCopy>,
}

impl AlertActions {
    fn path(app: &tauri::AppHandle) -> Result<PathBuf, CommandError> {
        Ok(Self::path_in(&crate::config_root(app)?))
    }

    /// The mirror's file in the device configuration directory, which the
    /// notification service extension reads too.
    pub(crate) fn path_in(root: &Path) -> PathBuf {
        root.join("push-alert-actions.json")
    }

    pub(crate) fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    /// Whether alerts may name the agent and what it asks or said.
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn details(&self) -> bool {
        self.details
    }

    /// What an approval alert says under a request it does not show all of.
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn more(&self) -> &str {
        &self.more
    }

    /// The line a relayed notice names its server in.
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn via(&self) -> &str {
        &self.via
    }

    /// The line that titles a message from a command on a server.
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn server_command_title(&self) -> &str {
        &self.server_command_title
    }

    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn notice_summary(&self, count: u32) -> Option<String> {
        match count {
            1 if !self.summary_one.is_empty() => Some(self.summary_one.clone()),
            2.. if self.summary_many.contains("{count}") => {
                Some(self.summary_many.replace("{count}", &count.to_string()))
            }
            _ => None,
        }
    }

    fn load_for(app: &tauri::AppHandle) -> Option<Self> {
        Self::load(&Self::path(app).ok()?)
    }

    /// Written whole and swapped in, so an alert never reads half a file.
    fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec(self)?)?;
        std::fs::rename(&temporary, path)
    }
}

/// What the phone tells the person when an answer from an alert did not land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureNotice {
    pub body: String,
    /// The agent, its computer and the message, so a tap on the notice opens
    /// what a tap on the alert would.
    about: PushAlertContext,
    /// The typed answer, which that tap puts back into the conversation.
    unsent: Option<UnsentAnswer>,
}

impl FailureNotice {
    /// The notice for an alert that names an agent, with this `body`.
    fn about(context: &PushAlertContext, body: String) -> Option<Self> {
        Some(Self {
            body,
            about: PushAlertContext {
                session: Some(context.session.clone()?),
                kind: context.kind,
                hub: context.hub.clone(),
                notice: context.notice.clone(),
                ..PushAlertContext::default()
            },
            unsent: None,
        })
    }

    /// What the notice carries for the tap on it.
    pub fn user_info(&self) -> serde_json::Value {
        let mut info = serde_json::json!({ PUSH_ALERT_CONTEXT_KEY: self.about });
        if let Some(unsent) = &self.unsent {
            info[UNSENT_KEY] = serde_json::json!(unsent);
        }
        info
    }
}

/// What an Allow once or Deny on an alert becomes.
#[derive(Debug, PartialEq, Eq)]
enum AlertAnswer {
    /// The screen answers it past its approval sheet: the action opened the app.
    Screen(PushActivation),
    /// Answered from here, on the computer the alert came from.
    Here {
        hub: String,
        session: PushId,
        approval: PushApproval,
    },
    /// A Chat permission answered without the screen.
    Chat {
        hub: String,
        session: PushId,
        press: ChatPress,
    },
    /// Nothing this alert can answer.
    Unanswerable,
}

fn alert_answer(
    context: &PushAlertContext,
    hubs: &[HubEntry],
    actions: Option<&AlertActions>,
    choice: &'static str,
    category: &str,
    shown: &str,
) -> AlertAnswer {
    // An unknown preference counts as Face ID: no answer skips a sheet it may need.
    let owner_check = actions.is_none_or(|actions| actions.owner_check);
    if let (Some((hub, session, _)), Some(approval)) =
        (context.subject(), context.chat_approval.as_ref())
    {
        if paired(hubs, hub).is_none() {
            return AlertAnswer::Unanswerable;
        }
        let press = ChatPress {
            approval: approval.clone(),
            choice: choice.into(),
            category: category.into(),
            shown: shown.into(),
        };
        if owner_check {
            return AlertAnswer::Screen(PushActivation {
                hub: hub.to_owned(),
                session_id: session.as_str().into(),
                open_work: false,
                answer: None,
                chat_answer: Some(Box::new(press)),
                talk: None,
                unsent: None,
            });
        }
        return AlertAnswer::Chat {
            hub: hub.to_owned(),
            session: session.clone(),
            press,
        };
    }
    let Some((hub, session, approval)) = context
        .answerable()
        .filter(|(hub, _, _)| paired(hubs, hub).is_some())
    else {
        return AlertAnswer::Unanswerable;
    };
    if owner_check {
        return AlertAnswer::Screen(PushActivation {
            hub: hub.to_string(),
            session_id: session.as_str().to_string(),
            chat_answer: None,
            answer: Some(ActivationAnswer {
                choice,
                attention_id: approval.attention_id.as_str().to_string(),
                terminal_epoch: approval.terminal_epoch.as_str().to_string(),
                shown: shown.to_string(),
            }),
            open_work: false,
            talk: None,
            unsent: None,
        });
    }
    AlertAnswer::Here {
        hub: hub.to_string(),
        session: session.clone(),
        approval: approval.clone(),
    }
}

/// The request of the approval an alert named, while it is the one pending in
/// that terminal. A Host counts its attention ids from each terminal's start.
pub(crate) fn alerted_request<'a>(
    row: &'a HubProbeSession,
    alerted: &PushApproval,
) -> Option<&'a SessionApprovalRequest> {
    let pending = row.presentation.as_ref()?.approval.as_ref()?;
    (row.session.terminal_epoch == alerted.terminal_epoch.as_str()
        && pending.attention_id == alerted.attention_id.as_str())
    .then_some(&pending.request)
}

/// The answer the screen's card for this agent would send: the catalog
/// names the box and workspace, the alert the approval. It goes out only
/// while the computer offers that choice for that approval, and the Host
/// admits it only while that approval of that process is still pending. Allow
/// once needs more: `shown`, what the alert said, is that whole request, as
/// its computer states it now.
fn approval_target(
    probe: &HubProbe,
    session: &PushId,
    approval: &PushApproval,
    choice: &str,
    shown: &str,
) -> Option<ApprovalAnswerInput> {
    let row = probe
        .sessions
        .iter()
        .find(|row| row.session.session_id == session.as_str() && row.approval_answer)?;
    alerted_request(row, approval).filter(|asked| asked.offers(choice))?;
    if choice == APPROVE && whole_request(row, approval).as_deref() != Some(shown) {
        return None;
    }
    Some(ApprovalAnswerInput {
        box_id: row.box_id.clone(),
        workspace_id: row.session.workspace_id.clone(),
        session_id: row.session.session_id.clone(),
        expected_terminal_epoch: approval.terminal_epoch.as_str().to_string(),
        attention_id: approval.attention_id.as_str().to_string(),
        choice: choice.to_string(),
        shown: None,
    })
}

/// Allow once or Deny pressed on an alert that said `shown`. `done` is called
/// once, when nothing more will happen, with what to tell the person if it
/// failed. Allow once on an alert that did not show the whole request answers
/// nothing, here or on the screen.
pub fn answer_from_alert(
    app: &tauri::AppHandle,
    payload: &[u8],
    category: String,
    shown: String,
    choice: &'static str,
    done: impl FnOnce(Option<FailureNotice>) + Send + 'static,
) {
    let deadline = Instant::now() + PRESS_BUDGET;
    let context = PushAlertContext::from_payload(payload);
    let actions = AlertActions::load_for(app);
    let notice =
        |actions: Option<&AlertActions>| FailureNotice::about(&context, actions?.failed.clone());
    match alert_answer(
        &context,
        &paired_hubs(app),
        actions.as_ref(),
        choice,
        &category,
        &shown,
    ) {
        AlertAnswer::Screen(activation) => {
            app.state::<PushActivations>().offer(activation);
            done(None);
        }
        AlertAnswer::Unanswerable => done(notice(actions.as_ref())),
        AlertAnswer::Chat {
            hub,
            session,
            press,
        } => {
            let Some(words) = actions else {
                return done(None);
            };
            // Only a mirror written when registering the Chat categories
            // has the words for a lost receipt.
            if words.unconfirmed.is_empty() {
                return done(FailureNotice::about(&context, words.failed));
            }
            let app = app.clone();
            let settled_agent_id = session.as_str().to_owned();
            let settled_interaction = press.approval.interaction_session_id.as_str().to_owned();
            let settled_request = press.approval.request_id.as_str().to_owned();
            tauri::async_runtime::spawn(async move {
                let check = prepare_chat_alert(app.clone(), hub.clone(), session, press);
                let result =
                    background_chat(deadline, check, || crate::hub_target(&app, &hub).ok()).await;
                if result.is_ok() {
                    crate::alert_withdrawal::withdraw_local_now(
                        &hub,
                        crate::alert_withdrawal::LocalSettlement {
                            chat_approval: Some(crate::alert_withdrawal::LocalChatAnswer {
                                agent_id: settled_agent_id,
                                interaction_session_id: Some(settled_interaction),
                                request_id: settled_request,
                            }),
                            ..crate::alert_withdrawal::LocalSettlement::default()
                        },
                    )
                    .await;
                }
                done(result.err().and_then(|why| {
                    let body = match why {
                        ChatNotice::Unconfirmed => words.unconfirmed,
                        ChatNotice::Gone => words.gone,
                        ChatNotice::Changed | ChatNotice::Rejected | ChatNotice::Failed => {
                            words.failed
                        }
                    };
                    FailureNotice::about(&context, body)
                }));
            });
        }
        AlertAnswer::Here {
            hub,
            session,
            approval,
        } => {
            let failed = notice(actions.as_ref());
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let landed = answer_here(&app, hub, &session, &approval, choice, &shown).await;
                done(if landed { None } else { failed });
            });
        }
    }
}

/// A read only. The screen opens the agent first and sends a checked
/// action through the Chat card's owner gate. None means the wait is gone.
/// A failed read (including an older hub without interaction IDs) proves
/// nothing about whether the request still waits.
#[tauri::command]
pub(crate) async fn prepare_chat_alert(
    app: tauri::AppHandle,
    hub: String,
    session: PushId,
    press: ChatPress,
) -> Result<Option<AgentChatActionInput>, ()> {
    let probe = catalog_of(&app, &hub).await;
    chat_target(&hub, &session, &press, probe.as_ref(), |read| async {
        hub_conversation::hub_agent_chat_timeline(app, hub.clone(), read)
            .await
            .ok()
    })
    .await
}

async fn chat_target<F: std::future::Future<Output = Option<HubAgentChatTimelineResult>>>(
    hub: &str,
    session: &PushId,
    press: &ChatPress,
    probe: Option<&HubProbe>,
    read: impl FnOnce(AgentChatTimelineInput) -> F,
) -> Result<Option<AgentChatActionInput>, ()> {
    let Some(row) = probe
        .ok_or(())?
        .sessions
        .iter()
        .find(|row| row.agent_chat && row.session.session_id == session.as_str())
    else {
        return Ok(None);
    };
    let target = AgentChatTarget {
        box_id: row.box_id.clone(),
        agent_id: session.as_str().to_owned(),
    };
    let result = read(AgentChatTimelineInput {
        target: target.clone(),
        before: None,
        limit: Some(1),
        person_views: false,
    })
    .await
    .ok_or(())?;
    if result.outcome != AgentChatTimelineOutcome::Timeline {
        return if result.code == Some(AgentChatRefusal::AgentNotFound) {
            Ok(None)
        } else {
            Err(())
        };
    }
    let page = result.timeline.ok_or(())?;
    if page.provider_id != row.session.provider_id {
        return Ok(None);
    }
    page.interaction_session_id.as_ref().ok_or(())?;
    Ok(chat_action(hub, target, press, Some(&page)))
}

#[derive(Debug, PartialEq, Eq)]
enum ChatNotice {
    Changed,
    Rejected,
    Failed,
    Gone,
    Unconfirmed,
}

/// One deadline for the entire press, including queueing and DNS. Letting
/// go of a blocking task does not stop it, so the read phase cannot write
/// an answer, and the writer checks the same deadline before sending.
async fn background_chat(
    deadline: Instant,
    check: impl std::future::Future<Output = Result<Option<AgentChatActionInput>, ()>>,
    paired: impl FnOnce() -> Option<HubEntry>,
) -> Result<(), ChatNotice> {
    background_reply(
        deadline,
        async {
            let input = check
                .await
                .map_err(|_| ChatNotice::Failed)?
                .ok_or(ChatNotice::Gone)?;
            hub_conversation::agent_chat_action_request(input).map_err(|_| ChatNotice::Failed)
        },
        paired,
    )
    .await
}

async fn background_reply(
    deadline: Instant,
    check: impl std::future::Future<Output = Result<HubRequest, ChatNotice>>,
    paired: impl FnOnce() -> Option<HubEntry>,
) -> Result<(), ChatNotice> {
    use tauri::async_runtime::spawn_blocking;
    use tokio::time::timeout_at;
    use ChatNotice::{Failed, Gone, Unconfirmed};

    let prepare = async {
        let request = check.await?;
        let entry = paired().ok_or(Failed)?;
        spawn_blocking(move || {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(Failed)?;
            let relay = entry
                .relay_endpoint
                .as_deref()
                .zip(entry.server_id.as_deref());
            let stream = crate::hub_client::dial_within(relay, &entry.fingerprint, left)
                .map_err(|_| Failed)?;
            Ok((stream, entry.token, request))
        })
        .await
        .map_err(|_| Failed)?
    };
    let (mut stream, token, request) = timeout_at(deadline.into(), prepare)
        .await
        .map_err(|_| Failed)??;
    let write = spawn_blocking(move || {
        if Instant::now() >= deadline {
            return Err(Failed);
        }
        if matches!(request, HubRequest::AgentAlertPromptV1 { .. }) {
            let result = hub_conversation::prompt_on_stream(&mut stream, &token, request)
                .map_err(|_| Failed)?;
            return match result.state {
                AgentPromptState::WrittenToPty => Ok(()),
                AgentPromptState::Refused => Err(Failed),
                AgentPromptState::Unknown | AgentPromptState::Waiting => Err(Unconfirmed),
            };
        }
        let result = hub_conversation::agent_chat_action_on_stream(&mut stream, &token, request)
            .map_err(|_| Failed)?;
        match result.state {
            AgentChatActionState::Done => Ok(()),
            AgentChatActionState::Refused
                if result.code == Some(AgentChatRefusal::ConversationChanged) =>
            {
                Err(ChatNotice::Changed)
            }
            AgentChatActionState::Refused
                if matches!(
                    result.code,
                    Some(AgentChatRefusal::RequestNotFound | AgentChatRefusal::AgentNotFound)
                ) =>
            {
                Err(Gone)
            }
            AgentChatActionState::Refused if result.code == Some(AgentChatRefusal::Rejected) => {
                Err(ChatNotice::Rejected)
            }
            AgentChatActionState::Refused => Err(Failed),
            AgentChatActionState::Unknown | AgentChatActionState::Unrecognized => Err(Unconfirmed),
        }
    });
    timeout_at(deadline.into(), write)
        .await
        .map_err(|_| Unconfirmed)?
        .map_err(|_| Unconfirmed)?
}

fn alert_action_id(identity: &impl Serialize) -> Option<String> {
    let identity = serde_json::to_vec(identity).ok()?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &identity);
    Some(format!(
        "alert-{}",
        base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, digest)
    ))
}

fn chat_action(
    hub: &str,
    target: AgentChatTarget,
    press: &ChatPress,
    page: Option<&AgentChatTimeline>,
) -> Option<AgentChatActionInput> {
    let approval = &press.approval;
    let permission = chat_permission(page?, approval)?;
    let allow = match (press.choice.as_str(), press.category.as_str()) {
        (APPROVE, PUSH_WHOLE_CHAT_APPROVAL_CATEGORY)
            if allows_once(permission)
                && chat_line(permission).as_deref() == Some(&press.shown) =>
        {
            true
        }
        ("deny", PUSH_CHAT_APPROVAL_CATEGORY | PUSH_WHOLE_CHAT_APPROVAL_CATEGORY) => false,
        _ => return None,
    };
    // All deliveries of one press use the same bounded backend idempotency
    // key. Hash a tuple rather than joining ids that may contain separators.
    let action_id = alert_action_id(&(hub, &target.agent_id, approval))?;
    Some(AgentChatActionInput::Answer {
        target,
        action_id,
        expected_interaction_session_id: Some(approval.interaction_session_id.as_str().into()),
        request_id: approval.request_id.as_str().into(),
        answer: AgentChatAnswer::Permission {
            allow,
            shown: allow.then(|| AllowShown {
                scope: ALLOW_ONCE.into(),
                partial: false,
                rule: None,
                files: false,
                diffs: false,
            }),
        },
    })
}

async fn answer_here(
    app: &tauri::AppHandle,
    hub: String,
    session: &PushId,
    approval: &PushApproval,
    choice: &str,
    shown: &str,
) -> bool {
    let Some(probe) = catalog_of(app, &hub).await else {
        return false;
    };
    let Some(input) = approval_target(&probe, session, approval, choice, shown) else {
        return false;
    };
    let settled = crate::alert_withdrawal::LocalTerminalRequest {
        session_id: input.session_id.clone(),
        terminal_epoch: input.expected_terminal_epoch.clone(),
        attention_id: input.attention_id.clone(),
    };
    let landed = written(crate::hub_conversation::answer_approval(app, &hub, input).await);
    if landed {
        crate::alert_withdrawal::withdraw_local_now(
            &hub,
            crate::alert_withdrawal::LocalSettlement {
                terminal_approval: Some(settled),
                ..crate::alert_withdrawal::LocalSettlement::default()
            },
        )
        .await;
    }
    landed
}

/// The prompt the chat's composer would send to this agent: the catalog
/// names the box and workspace and must serve the agent's conversation, the
/// alert names the process. The Host admits it only while that process is
/// idle with nothing raised.
fn reply_target(
    probe: &HubProbe,
    session: &PushId,
    reply: &PushReply,
    title: &str,
    text: &str,
) -> Option<PromptInput> {
    let row = agent_titled(probe, session, title).filter(|row| row.conversation)?;
    Some(PromptInput {
        box_id: row.box_id.clone(),
        workspace_id: row.session.workspace_id.clone(),
        session_id: row.session.session_id.clone(),
        text: text.to_string(),
        expected_terminal_epoch: reply.terminal_epoch.as_str().to_string(),
        expected_conversation_id: None,
        pictures: Vec::new(),
    })
}

/// The extension and a later press both check the direct route. A proxied
/// catalog row may describe the same agent but cannot accept its prompt.
pub(crate) fn takes_answer_reply(row: &HubProbeSession, target: &NoticeReply) -> bool {
    row.box_id == hub_personal::OWN_BOX
        && match target {
            NoticeReply::TerminalEpoch(epoch) => {
                row.conversation && !row.agent_chat && row.session.terminal_epoch == epoch.as_str()
            }
            NoticeReply::InteractionSessionId(_) => row.agent_chat,
        }
}

/// A single notification response. iOS supplies the same request identifier
/// again on redelivery. Only identifiers, never the typed words, name it.
struct AnswerPress {
    hub: String,
    session: PushId,
    notice: String,
    target: NoticeReply,
    action_id: String,
}

impl AnswerPress {
    fn read(context: &PushAlertContext, payload: &[u8], request_id: &str) -> Option<Self> {
        let (hub, session, kind) = context.subject()?;
        let notice = context.notice.as_ref()?.as_str();
        if kind != dure_hub_protocol::push::PushKind::Message
            || !is_answer_notice(notice)
            || context.approval.is_some()
            || context.reply.is_some()
        {
            return None;
        }
        #[derive(Deserialize)]
        struct Delivered {
            #[serde(rename = "answerReply")]
            target: NoticeReply,
        }
        let target = serde_json::from_slice::<Delivered>(payload).ok()?.target;
        let action_id = alert_action_id(&(hub, session, notice, &target, request_id))?;
        Some(Self {
            hub: hub.into(),
            session: session.clone(),
            notice: notice.into(),
            target,
            action_id,
        })
    }

    fn request(&self, probe: &HubProbe, title: &str, text: &str) -> Option<HubRequest> {
        let row = agent_titled(probe, &self.session, title)
            .filter(|row| takes_answer_reply(row, &self.target))?;
        match &self.target {
            NoticeReply::InteractionSessionId(id) => {
                hub_conversation::agent_chat_action_request(AgentChatActionInput::Send {
                    target: AgentChatTarget {
                        box_id: row.box_id.clone(),
                        agent_id: row.session.session_id.clone(),
                    },
                    action_id: self.action_id.clone(),
                    text: text.into(),
                    expected_interaction_session_id: Some(id.as_str().into()),
                })
                .ok()
            }
            NoticeReply::TerminalEpoch(epoch) => Some(HubRequest::AgentAlertPromptV1 {
                box_id: row.box_id.clone(),
                workspace_id: row.session.workspace_id.clone(),
                session_id: row.session.session_id.clone(),
                expected_terminal_epoch: epoch.as_str().into(),
                notice: self.notice.clone(),
                text: dure_hub_protocol::conversation::normalize_agent_prompt(text)
                    .ok()?
                    .into(),
            }),
        }
    }

    fn failure(
        &self,
        context: &PushAlertContext,
        words: AlertActions,
        why: ChatNotice,
        text: String,
    ) -> Option<FailureNotice> {
        let interaction_session_id = match &self.target {
            NoticeReply::InteractionSessionId(_) if why == ChatNotice::Changed => None,
            NoticeReply::InteractionSessionId(id) => Some(id.as_str().to_owned()),
            NoticeReply::TerminalEpoch(_) => None,
        };
        let unsent = UnsentAnswer {
            text,
            uncertain: why == ChatNotice::Unconfirmed,
            conversation_changed: why == ChatNotice::Changed,
            client_id: (!matches!(why, ChatNotice::Changed | ChatNotice::Rejected))
                .then(|| self.action_id.clone()),
            interaction_session_id,
        };
        reply_failure(context, words, &why, unsent)
    }
}

/// The notice for a reply to an agent that did not get there, with its text
/// for the agent's box.
fn reply_failure(
    context: &PushAlertContext,
    words: AlertActions,
    why: &ChatNotice,
    unsent: UnsentAnswer,
) -> Option<FailureNotice> {
    let body = match why {
        ChatNotice::Unconfirmed if !words.unconfirmed.is_empty() => words.unconfirmed,
        ChatNotice::Unconfirmed if !words.delivery_unconfirmed.is_empty() => {
            words.delivery_unconfirmed
        }
        _ => words.reply_failed,
    };
    Some(FailureNotice {
        unsent: Some(unsent),
        ..FailureNotice::about(context, body)?
    })
}

/// The agent `session`, while the computer's catalog gives it the name and
/// project that stand on the alert as `title`. What the person types goes to
/// the agent they read there, and to no other.
fn agent_titled<'a>(
    probe: &'a HubProbe,
    session: &PushId,
    title: &str,
) -> Option<&'a HubProbeSession> {
    probe
        .sessions
        .iter()
        .find(|row| row.session.session_id == session.as_str())
        .filter(|row| alert_title(probe, row).as_deref() == Some(title))
}

/// Text typed on an alert: the next prompt to an agent whose turn finished, or
/// the answer to a message, in its conversation. `title` is what stands on the
/// alert. `done` is called once, when
/// nothing more will happen, with what to tell the person if it failed. An
/// empty reply sends nothing and says nothing.
pub fn reply_from_alert(
    app: &tauri::AppHandle,
    payload: &[u8],
    request_id: &str,
    title: String,
    text: String,
    done: impl FnOnce(Option<FailureNotice>) + Send + 'static,
) {
    let deadline = Instant::now() + PRESS_BUDGET;
    if text.trim().is_empty() {
        return done(None);
    }
    let context = PushAlertContext::from_payload(payload);
    let actions = AlertActions::load_for(app);
    let hubs = paired_hubs(app);
    if let Some((hub, conversation, seq)) = message_to(&context, &hubs) {
        let failed = actions.and_then(|actions| answer_failure(&context, actions));
        let (app, hub) = (app.clone(), hub.to_string());
        let (conversation, text) = (conversation.to_string(), text.trim().to_string());
        let client_id = typed_answer_id(seq);
        let session = context.session.clone();
        tauri::async_runtime::spawn(async move {
            let place = (conversation.as_str(), seq);
            let agent = async {
                let probe = catalog_of(&app, &hub).await?;
                message_agent(&probe, session.as_ref()?, &title)
            };
            let answered =
                hub_personal::answer_message(&app, &hub, place, agent, &text, &client_id).await;
            if answered == Answered::Kept {
                crate::alert_withdrawal::reconcile_personal_hub_within(&app, &hub, deadline).await;
            }
            done(failed.and_then(|notice| unsent_notice(notice, answered, text, client_id)));
        });
        return;
    }
    if let Some(press) = AnswerPress::read(&context, payload, request_id) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let check = async {
                let probe = catalog_of(&app, &press.hub)
                    .await
                    .ok_or(ChatNotice::Failed)?;
                press
                    .request(&probe, &title, &text)
                    .ok_or(ChatNotice::Failed)
            };
            let result =
                background_reply(deadline, check, || crate::hub_target(&app, &press.hub).ok())
                    .await;
            // Without the words on file the reply is still sent; only the
            // notice about a failure needs them.
            done(
                result
                    .err()
                    .and_then(|why| press.failure(&context, actions?, why, text)),
            );
        });
        return;
    }
    let Some((hub, session, reply)) = reply_to(&context, &hubs) else {
        return done(
            actions.and_then(|words| typed_back(&context, words, &ChatNotice::Failed, text)),
        );
    };
    let (app, hub, session, reply) = (app.clone(), hub.to_string(), session.clone(), reply.clone());
    tauri::async_runtime::spawn(async move {
        let sent = reply_here(&app, hub, &session, &reply, &title, &text, deadline).await;
        done(
            sent.err()
                .and_then(|why| typed_back(&context, actions?, &why, text)),
        );
    });
}

/// The message an answer typed on this alert is to, on a paired computer: its
/// conversation and its number there. None for an alert about anything else.
fn message_to<'a>(
    context: &'a PushAlertContext,
    hubs: &[HubEntry],
) -> Option<(&'a str, &'a str, u64)> {
    let hub = context.hub.as_deref()?;
    let (conversation, seq) = context.message()?;
    paired(hubs, hub).map(|_| (hub, conversation, seq))
}

/// The agent whose message this alert showed under `title`, by the id its
/// computer opens a conversation with. A Chat is listed under that id itself,
/// also while an agent that was a Chat runs in a terminal. One that runs in
/// another session by now is found as the only agent under `title`; the
/// caller sends only into the conversation of the alert.
fn message_agent(probe: &HubProbe, session: &PushId, title: &str) -> Option<String> {
    let agent_id = |row: &HubProbeSession| {
        let named = row.presentation.as_ref().and_then(|p| p.agent_id.clone());
        named.or_else(|| row.agent_chat.then(|| row.session.session_id.clone()))
    };
    let titled: Vec<_> = probe
        .sessions
        .iter()
        .filter(|row| row.box_id == hub_personal::OWN_BOX)
        .filter(|row| alert_title(probe, row).as_deref() == Some(title))
        .collect();
    let named = titled.iter().copied().find(|row| {
        row.session.session_id == session.as_str()
            || agent_id(row).as_deref() == Some(session.as_str())
    });
    named
        .or(match titled[..] {
            [only] => Some(only),
            _ => None,
        })
        .and_then(agent_id)
}

/// Names an answer typed on the alert of the message `seq`, so that sent twice
/// it posts once. No two are typed in one nanosecond.
fn typed_answer_id(seq: u64) -> String {
    let typed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("alert-{seq}-{typed_at}")
}

/// The notice for an answer to a message that did not get there.
fn answer_failure(context: &PushAlertContext, actions: AlertActions) -> Option<FailureNotice> {
    let body = if actions.answer_failed.is_empty() {
        actions.reply_failed
    } else {
        actions.answer_failed
    };
    FailureNotice::about(context, body)
}

/// `notice` with the answer `text` for the conversation's field, or none once
/// the computer keeps it. One that may have arrived keeps its name.
fn unsent_notice(
    notice: FailureNotice,
    answered: Answered,
    text: String,
    client_id: String,
) -> Option<FailureNotice> {
    let client_id = match answered {
        Answered::Kept => return None,
        // A secret card can be opened, but its alert takes no words.
        Answered::InvalidRequest => {
            // Drop this cut once upgrades can no longer read a mirror from
            // 0.2.1 build 19 or earlier. Its second sentence suggests a retry
            // in the conversation. Keep only the failure.
            let mut failure = notice;
            if let Some(end) = failure.body.find(". ") {
                failure.body.truncate(end + 1);
            }
            return Some(failure);
        }
        Answered::Unconfirmed => Some(client_id),
        Answered::Refused => None,
    };
    Some(FailureNotice {
        unsent: Some(UnsentAnswer {
            text,
            client_id,
            uncertain: false,
            conversation_changed: false,
            interaction_session_id: None,
        }),
        ..notice
    })
}

/// What a reply from this alert reaches: the agent and its process on a
/// paired computer. None for an alert that takes no reply, or comes from a
/// computer this phone does not hold.
fn reply_to<'a>(
    context: &'a PushAlertContext,
    hubs: &[HubEntry],
) -> Option<(&'a str, &'a PushId, &'a PushReply)> {
    if !matches!(
        context.kind,
        None | Some(dure_hub_protocol::push::PushKind::Done)
    ) {
        return None;
    }
    context
        .repliable()
        .filter(|(hub, _, _)| paired(hubs, hub).is_some())
}

async fn reply_here(
    app: &tauri::AppHandle,
    hub: String,
    session: &PushId,
    reply: &PushReply,
    title: &str,
    text: &str,
    deadline: Instant,
) -> Result<(), ChatNotice> {
    let target = async {
        let probe = catalog_of(app, &hub).await?;
        reply_target(&probe, session, reply, title, text)
    };
    let send = |input| async {
        prompt_outcome(crate::hub_conversation::send_prompt(app, &hub, input).await)
    };
    found_then_sent(deadline, target, send).await
}

/// Find what a reply goes to and send it, both by `deadline`. Time that runs
/// out before the sending means nothing was sent; after it, that is unknown.
async fn found_then_sent<T, F>(
    deadline: Instant,
    target: impl std::future::Future<Output = Option<T>>,
    send: impl FnOnce(T) -> F,
) -> Result<(), ChatNotice>
where
    F: std::future::Future<Output = Result<(), ChatNotice>>,
{
    use tokio::time::timeout_at;
    let found = timeout_at(deadline.into(), target).await;
    let input = found.ok().flatten().ok_or(ChatNotice::Failed)?;
    timeout_at(deadline.into(), send(input))
        .await
        .unwrap_or(Err(ChatNotice::Unconfirmed))
}

/// What became of a prompt. An error comes before anything was written.
fn prompt_outcome(result: Result<HubAgentPromptResult, CommandError>) -> Result<(), ChatNotice> {
    match result.map(|result| result.state) {
        Ok(AgentPromptState::WrittenToPty) => Ok(()),
        Ok(AgentPromptState::Unknown | AgentPromptState::Waiting) => Err(ChatNotice::Unconfirmed),
        Ok(AgentPromptState::Refused) | Err(_) => Err(ChatNotice::Failed),
    }
}

/// [`reply_failure`] for a reply that has no press of its own.
fn typed_back(
    context: &PushAlertContext,
    words: AlertActions,
    why: &ChatNotice,
    text: String,
) -> Option<FailureNotice> {
    let unsent = UnsentAnswer {
        text,
        uncertain: *why == ChatNotice::Unconfirmed,
        conversation_changed: false,
        client_id: None,
        interaction_session_id: None,
    };
    reply_failure(context, words, why, unsent)
}

/// The paired computer's catalog, read the way the screen's `hub_open` reads it.
async fn catalog_of(app: &tauri::AppHandle, hub: &str) -> Option<HubProbe> {
    let generation = crate::device_reset::current_generation();
    let entry = crate::hub_target(app, hub).ok()?;
    let mut probe = tauri::async_runtime::spawn_blocking(move || crate::connect_to(&entry))
        .await
        .ok()?
        .ok()?;
    crate::remember_catalog(app, &mut probe, generation);
    Some(probe)
}

/// Whether the Host confirmed it wrote the answer.
fn written(result: Result<HubAgentPromptResult, CommandError>) -> bool {
    prompt_outcome(result).is_ok()
}

/// The screen's approval preference or copy changed, or it started: keep
/// the mirror and register the alert actions to match. With Face ID on, the
/// approval actions open the app; otherwise they answer without it, once the
/// phone is unlocked. A reply always needs the phone unlocked.
#[tauri::command]
pub fn push_alert_actions(
    app: tauri::AppHandle,
    actions: AlertActions,
) -> Result<(), CommandError> {
    let error = |message: String| CommandError {
        code: "push_actions_failed".into(),
        message,
    };
    if [
        &actions.approve,
        &actions.deny,
        &actions.more,
        &actions.failed,
        &actions.gone,
        &actions.unconfirmed,
        &actions.turn_failed,
        &actions.delivery_unconfirmed,
        &actions.reply,
        &actions.send,
        &actions.placeholder,
        &actions.reply_failed,
        &actions.answer_failed,
    ]
    .iter()
    .any(|text| text.trim().is_empty() || text.len() > 512)
    {
        return Err(error("Alert action copy is missing or too long".into()));
    }
    actions
        .save(&AlertActions::path(&app)?)
        .map_err(|failure| error(failure.to_string()))?;
    let button = |&(id, choice): &(&str, &str)| {
        let title = if choice == APPROVE {
            &actions.approve
        } else {
            &actions.deny
        };
        Action::builder(id, title.as_str())
            .foreground(actions.owner_check)
            .requires_authentication(!actions.owner_check)
            .build()
    };
    let mut types: Vec<ActionType> = APPROVAL_CATEGORIES
        .iter()
        .map(|(category, offered)| {
            ActionType::builder(*category)
                .actions(offered.iter().map(button).collect())
                .build()
        })
        .collect();
    let reply = Action::builder(REPLY_ACTION, actions.reply.as_str())
        .input(true)
        .input_button_title(actions.send.as_str())
        .input_placeholder(actions.placeholder.as_str())
        .requires_authentication(true)
        .build();
    types.push(
        ActionType::builder(PUSH_REPLY_CATEGORY)
            .actions(vec![reply])
            .build(),
    );
    app.notification()
        .register_action_types(types)
        .map_err(|failure| error(failure.to_string()))
}

type ActivationReceiver = Box<dyn Fn(PushActivation) -> bool + Send>;

/// Taps on alerts, between the system and the screen. A tap that launches
/// the app arrives before the WebView listens, so the latest one waits here.
/// An earlier unread tap is superseded, as only one agent can be opened, but
/// not one that has the person's words.
#[derive(Default)]
pub struct PushActivations {
    inner: Mutex<(Vec<PushActivation>, Option<ActivationReceiver>)>,
}

impl PushActivations {
    /// The system reported a tap.
    pub fn offer(&self, activation: PushActivation) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(receiver) = &inner.1 {
            if receiver(activation.clone()) {
                return;
            }
            // The screen that listened is gone; the next one reads this tap.
            inner.1 = None;
        }
        inner.0.retain(PushActivation::has_words);
        inner.0.push(activation);
    }

    /// The screen listens. What waits is delivered first, the latest tap last; a
    /// newer screen replaces an older one.
    fn listen(&self, receiver: ActivationReceiver) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let mut waiting = std::mem::take(&mut inner.0).into_iter();
        while let Some(tap) = waiting.next() {
            if !receiver(tap.clone()) {
                inner.0 = std::iter::once(tap).chain(waiting).collect();
                return;
            }
        }
        inner.1 = Some(receiver);
    }
}

/// The screen's channel for alert taps (`PushActivations`).
#[tauri::command]
pub fn push_activations(
    activations: tauri::State<'_, PushActivations>,
    channel: Channel<PushActivation>,
) {
    activations.listen(Box::new(move |activation| channel.send(activation).is_ok()));
}

/// Reconciles delivered remote alerts on this phone against each paired
/// computer that still has shown alerts (#5689). Makes zero network calls when
/// no remote alerts stand.
#[tauri::command]
pub async fn push_reconcile_delivered_alerts(app: tauri::AppHandle) {
    crate::alert_withdrawal::reconcile_all_delivered(&app).await;
}

/// How long forgetting a computer waits for it to hear that alerts stop.
#[cfg(target_os = "ios")]
const FORGET_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// Asks a computer about to be forgotten to stop sending this phone alerts,
/// waiting at most [`FORGET_BUDGET`]. Best effort: a computer that is off or
/// slow keeps its subscription until the epoch the forget raises supersedes
/// its grant, so the forget never waits on it.
pub async fn stop_alerts_before_forget(entry: HubEntry) {
    #[cfg(target_os = "ios")]
    {
        let stopped = tauri::async_runtime::spawn_blocking(move || {
            crate::push_sync::within(FORGET_BUDGET, move || crate::push_sync::stop_alerts(&entry))
        })
        .await;
        if let Ok(Some(Err(detail))) = stopped {
            eprintln!("A forgotten computer was not told to stop alerts: {detail}");
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        // Only iOS registers alerts with a computer: nothing to stop.
        let _ = entry;
    }
}

#[derive(Serialize)]
pub struct PushSyncResult {
    supported: bool,
    outcomes: Vec<HubPushOutcome>,
}

/// One computer's part of a sync, as the screen reports it. Built by
/// [`crate::push_sync`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HubPushOutcome {
    pub(crate) id: String,
    /// The computer's name, for the note that says which computer it was.
    pub(crate) computer: String,
    pub(crate) error: Option<String>,
    /// Why, when the phone or the computer could name it. The screen picks
    /// its note by this; `error` is the computer's own sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code: Option<SyncCode>,
}

/// Why one computer's registration did not finish.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncCode {
    /// The service challenged this phone's key and the challenge alert did
    /// not arrive in time to be signed back; the next sync finishes it.
    SetupPending,
    /// The connection ended before the computer answered. Retried on the
    /// next sync, never by asking in the older version.
    ComputerUnreachable,
    /// A computer that reads only the first version refused: updating Dure
    /// there is what makes alerts work.
    ComputerUpdate,
    /// The computer or its push service named the reason.
    #[serde(untagged)]
    Refused(PushRefusal),
}

/// The preference a sync registers with `hubs`, or None to stop alerts: Off,
/// or no computer left to send them. With none left, alerts stop as Off stops
/// them and the token stops working, so no grant a forgotten computer still
/// holds reaches this phone (#660).
#[cfg(any(target_os = "ios", test))]
fn registered_preference(
    preference: Option<PushPreference>,
    hubs: &[HubEntry],
) -> Option<PushPreference> {
    preference.filter(|_| !hubs.is_empty())
}

/// Register this phone's alerts with each paired computer, or stop them, and then
/// tell each which Hosts the phone holds ([`crate::held_hosts`]). The answer is
/// the alerts' alone.
#[tauri::command]
pub async fn sync_push_notifications(
    app: tauri::AppHandle,
    preference: Option<PushPreference>,
    language: PushLanguage,
) -> Result<PushSyncResult, CommandError> {
    let generation = crate::device_reset::current_generation();
    let synced = sync_alerts(&app, preference, language, generation).await;
    // Also without alerts, or where they failed.
    let outcomes = synced.as_ref().map(|synced| synced.outcomes.clone());
    tell_held_hosts(&app, generation, outcomes.unwrap_or_default());
    synced
}

/// Nobody waits for it: a computer that is away takes its time, and what fails is
/// told by the next sync.
fn tell_held_hosts(
    app: &tauri::AppHandle,
    generation: crate::device_reset::ConfigGeneration,
    outcomes: Vec<HubPushOutcome>,
) {
    let Ok(store) = crate::hub_store_path(app) else {
        return;
    };
    static TURNS: crate::held_hosts::Turns = crate::held_hosts::Turns::new();
    let place = TURNS.place();
    tauri::async_runtime::spawn_blocking(move || {
        TURNS.take(place, || {
            crate::held_hosts::tell_all(
                &store,
                || crate::device_reset::mutation_guard(generation),
                &outcomes,
                crate::hub_client::dial,
            );
        });
    });
}

/// Only iPhones take alerts from a computer.
#[cfg(not(target_os = "ios"))]
async fn sync_alerts(
    _: &tauri::AppHandle,
    _: Option<PushPreference>,
    _: PushLanguage,
    _: crate::device_reset::ConfigGeneration,
) -> Result<PushSyncResult, CommandError> {
    Ok(PushSyncResult {
        supported: false,
        outcomes: Vec::new(),
    })
}

#[cfg(target_os = "ios")]
async fn sync_alerts(
    app: &tauri::AppHandle,
    preference: Option<PushPreference>,
    language: PushLanguage,
    generation: crate::device_reset::ConfigGeneration,
) -> Result<PushSyncResult, CommandError> {
    let error = |message: String| CommandError {
        code: "push_registration_failed".into(),
        message,
    };
    let hubs = crate::hub_store::load(&crate::hub_store_path(app)?)?.hubs;
    let subscription = match registered_preference(preference, &hubs) {
        Some(preference) => {
            let (token, environment) = crate::push_ios::register(app).await.map_err(error)?;
            Some(dure_hub_protocol::push::PushSubscription {
                token,
                environment,
                preference,
                language,
            })
        }
        None => {
            crate::push_ios::unregister(app).map_err(error)?;
            None
        }
    };
    let push_root = crate::push_root(app)?;
    let app = app.clone();
    let outcomes = tauri::async_runtime::spawn_blocking(move || {
        // Loaded and readied under the reset guard, so a key or epoch
        // written after a reset cannot undo it, and a forget's epoch rise
        // is never read half done.
        let key = match &subscription {
            Some(subscription) => {
                let _guard = crate::device_reset::mutation_guard(generation)
                    .map_err(|failure| error(failure.to_string()))?;
                let mut key =
                    crate::push_key::PushKey::load_or_create(&push_root).map_err(error)?;
                key.prepare_grants(&push_root, subscription.preference)
                    .map_err(error)?;
                Some(key)
            }
            None => None,
        };
        let alerts = subscription
            .as_ref()
            .zip(key.as_ref())
            .map(|(subscription, key)| crate::push_sync::Alerts { subscription, key });
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let challenges = app.state::<crate::push_sync::PushChallenges>();
        Ok::<_, CommandError>(crate::push_sync::synchronize(
            &hubs,
            alerts,
            &challenges,
            now,
        ))
    })
    .await
    .map_err(|_| error("Push synchronization was interrupted".into()))??;
    Ok(PushSyncResult {
        supported: true,
        outcomes,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dure_hub_protocol::catalog::{
        SessionApproval, SessionApprovalRequest, SessionPresentation,
    };

    /// The computer every alert in these tests comes from, as the phone
    /// paired it.
    fn hub() -> String {
        dure_hub_protocol::fingerprint::of_der(b"hub")
    }

    pub(crate) fn assert_opens_conversation(payload: &[u8], hub: &str, conversation: &str) {
        let tap = PushActivation::from_payload(payload, &paired_with(hub)).unwrap();
        let talk = tap.talk.unwrap();
        assert_eq!(talk.conversation, conversation);
        assert!(talk.unsent.is_none());
    }

    fn paired_with(hub: &str) -> Vec<HubEntry> {
        vec![HubEntry {
            id: hub.to_string(),
            box_label: "Laptop".into(),
            endpoint: "192.168.0.12:47823".into(),
            fingerprint: hub.to_string(),
            token: "paired-token".into(),
            relay_endpoint: Some("relay.example:8787".into()),
            server_id: Some("server-1".into()),
            push_registration: None,
            account: None,
            device_id: None,
            boxes: Vec::new(),
            held_hosts: false,
            told_hosts: Vec::new(),
            offline_since_unix_ms: None,
            direct_hosts: None,
        }]
    }

    #[test]
    fn only_a_paired_group_message_opens_work_on_launch_or_while_listening() {
        use std::sync::Arc;
        let hubs = paired_with(&hub());
        let group = format!("w.{}", "b".repeat(32));
        let payload = |kind: &str, id: &str| {
            serde_json::to_vec(&serde_json::json!({
                "aps": {}, "dure": {"hub":hub(),"session":"managed_1","notice":id,"kind":kind}
            }))
            .unwrap()
        };
        let tap = payload("message", &group);
        // Before Work-list taps, an ordinary message without a conversation
        // opens the paired session. Exercise the same fields an older phone reads.
        let older = PushAlertContext::from_payload(&tap);
        assert!(paired(&hubs, older.hub.as_deref().unwrap()).is_some());
        assert_eq!(older.notice.as_ref().unwrap().as_str(), group);
        assert_eq!(older.message(), None);
        assert_eq!(older.session.unwrap().as_str(), "managed_1");
        assert_eq!(PushActivation::from_payload(&tap, &[]), None);
        for (kind, id) in [
            ("message", "n.7"),
            ("message", "w.1"),
            ("failure", group.as_str()),
        ] {
            let ordinary = PushActivation::from_payload(&payload(kind, id), &hubs).unwrap();
            assert!(!ordinary.open_work);
            assert_eq!(ordinary.session_id, "managed_1");
        }
        let activations = PushActivations::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let screen = Arc::clone(&seen);
        activations.offer(PushActivation::from_payload(&tap, &hubs).unwrap());
        activations.listen(Box::new(move |activation| {
            screen
                .lock()
                .unwrap()
                .push(serde_json::to_value(activation).unwrap());
            true
        }));
        activations.offer(PushActivation::from_payload(&tap, &hubs).unwrap());
        let work = serde_json::json!({"hub":hub(),"sessionId":"managed_1","openWork":true});
        assert_eq!(*seen.lock().unwrap(), [work.clone(), work]);
    }

    #[test]
    fn a_tap_that_launched_the_app_waits_for_the_screen_and_the_latest_wins() {
        use std::sync::{Arc, Mutex};
        let hubs = paired_with(&hub());
        let tap = |session: &str| {
            PushActivation::from_payload(
                format!(
                    r#"{{"aps":{{}},"dure":{{"session":"{session}","hub":"{}"}}}}"#,
                    hub()
                )
                .as_bytes(),
                &hubs,
            )
            .unwrap()
        };
        assert_eq!(PushActivation::from_payload(br#"{"aps":{}}"#, &hubs), None);
        let activations = PushActivations::default();
        activations.offer(tap("agent-1"));
        activations.offer(tap("agent-2"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let screen = |seen: &Arc<Mutex<Vec<String>>>, open: bool| -> ActivationReceiver {
            let seen = seen.clone();
            Box::new(move |activation: PushActivation| {
                if open {
                    seen.lock().unwrap().push(activation.session_id);
                }
                open
            })
        };
        activations.listen(screen(&seen, true));
        activations.offer(tap("agent-3"));
        assert_eq!(*seen.lock().unwrap(), ["agent-2", "agent-3"]);
        // A screen that stopped listening loses no tap: the next one reads it.
        activations.listen(screen(&seen, false));
        activations.offer(tap("agent-4"));
        activations.listen(screen(&seen, true));
        assert_eq!(*seen.lock().unwrap(), ["agent-2", "agent-3", "agent-4"]);
        // What the person typed waits too, whatever was tapped after it.
        let mut typed = tap("agent-5");
        typed.talk = Some(ActivationTalk {
            conversation: "cnv-1".into(),
            unsent: Some(UnsentAnswer {
                text: "B, please.".into(),
                uncertain: false,
                conversation_changed: false,
                interaction_session_id: None,
                client_id: None,
            }),
        });
        activations.listen(screen(&seen, false));
        for each in [typed, tap("agent-6"), tap("agent-7")] {
            activations.offer(each);
        }
        activations.listen(screen(&seen, false));
        activations.listen(screen(&seen, true));
        assert_eq!(seen.lock().unwrap()[3..], ["agent-5", "agent-7"]);
    }

    fn approval_alert(owner_check: Option<bool>) -> (PushAlertContext, Option<AlertActions>) {
        let hub = hub();
        let context = PushAlertContext::from_payload(
            format!(
                r#"{{"aps":{{}},"dure":{{"session":"managed_1","hub":"{hub}","approval":{{"attentionId":"attention-3","terminalEpoch":"7"}}}}}}"#
            )
            .as_bytes(),
        );
        let actions = owner_check.map(|owner_check| AlertActions {
            owner_check,
            details: true,
            approve: "Allow once".into(),
            deny: "Deny".into(),
            more: "There is more.".into(),
            failed: "Dure could not answer that approval.".into(),
            gone: "That approval is no longer waiting.".into(),
            unconfirmed: "The answer could not be confirmed.".into(),
            reply: "Reply".into(),
            send: "Send".into(),
            placeholder: "Message the agent".into(),
            reply_failed: "Dure could not send that reply.".into(),
            answer_failed: "Dure could not send your answer.".into(),
            via: "via {server}".into(),
            turn_failed: "Turn failed".into(),
            delivery_unconfirmed: "Delivery not confirmed".into(),
            summary_one: "1 new message in Work".into(),
            summary_many: "{count} new messages in Work".into(),
            stopped_agents: "{count} agents stopped".into(),
            server_command_title: "Command on {server}".into(),
            limit: Some(crate::limit_alert::tests::copy("en")),
        });
        (context, actions)
    }

    fn chat_alert() -> PushAlertContext {
        let payload = serde_json::json!({"dure":{"session":"agent-1","kind":"approval","hub":hub(),
            "chatApproval":{"interactionSessionId":"chat-1","requestId":"ask-1"}}});
        PushAlertContext::from_payload(&serde_json::to_vec(&payload).unwrap())
    }

    #[test]
    fn chat_approval_needs_a_paired_computer_and_respects_the_owner_setting() {
        let context = chat_alert();
        for owner in [None, Some(true), Some(false)] {
            let (_, actions) = approval_alert(owner);
            let answer = |hubs: &[HubEntry]| {
                alert_answer(
                    &context,
                    hubs,
                    actions.as_ref(),
                    "deny",
                    PUSH_CHAT_APPROVAL_CATEGORY,
                    "generic",
                )
            };
            assert_eq!(answer(&[]), AlertAnswer::Unanswerable);
            let paired = answer(&paired_with(&hub()));
            assert_ne!(paired, AlertAnswer::Unanswerable);
            if owner == Some(false) {
                assert!(matches!(paired, AlertAnswer::Chat { .. }));
            } else {
                assert!(matches!(
                    paired,
                    AlertAnswer::Screen(PushActivation {
                        chat_answer: Some(_),
                        ..
                    })
                ));
            }
        }
    }

    fn deny_press() -> ChatPress {
        ChatPress {
            approval: chat_alert().chat_approval.unwrap(),
            choice: "deny".into(),
            category: PUSH_CHAT_APPROVAL_CATEGORY.into(),
            shown: "generic".into(),
        }
    }

    #[tokio::test]
    async fn chat_target_requires_a_reachable_computer_its_agent_provider_and_interaction() {
        let session = chat_alert().session.unwrap();
        let mut current = probe_of(&[("agent-1", true, false)]);
        current.sessions[0].agent_chat = true;
        let press = deny_press();
        for probe in [None, Some(probe_of(&[]))] {
            let offline = probe.is_none();
            let checked = chat_target(&hub(), &session, &press, probe.as_ref(), |_| async {
                panic!("no agent to read")
            })
            .await;
            assert!(if offline {
                checked.is_err()
            } else {
                matches!(checked, Ok(None))
            });
        }
        for (provider, interaction, waiting) in [
            ("codex", Some("chat-1"), true),
            ("claude", None, true),
            ("claude", Some("another"), true),
            ("claude", Some("chat-1"), false),
            ("claude", Some("chat-1"), true),
        ] {
            let page = serde_json::from_value(serde_json::json!({
                "provider_id":provider,"interaction_session_id":interaction,"latest":1,
                "pending":if waiting { serde_json::json!([{"kind":"permission","request_id":"ask-1"}]) } else { serde_json::json!([]) }
            })).unwrap();
            let checked = chat_target(
                &hub(),
                &session,
                &press,
                Some(&current),
                |input| async move {
                    assert_eq!(input.target.agent_id, "agent-1");
                    assert!(!input.person_views);
                    Some(HubAgentChatTimelineResult::timeline(page))
                },
            )
            .await;
            let expected = if interaction.is_none() {
                Err(ChatNotice::Failed)
            } else if provider == "claude" && interaction == Some("chat-1") && waiting {
                Ok(())
            } else {
                Err(ChatNotice::Gone)
            };
            if expected.is_ok() {
                assert!(matches!(checked, Ok(Some(_))));
            } else {
                let result = background_chat(
                    Instant::now() + Duration::from_secs(1),
                    async { checked },
                    || panic!("nothing to send"),
                )
                .await;
                assert_eq!(result, expected);
            }
        }
    }

    #[tokio::test]
    async fn one_deadline_covers_chat_reads_and_a_missing_receipt_is_unconfirmed() {
        let result = background_chat(
            Instant::now() + Duration::from_millis(20),
            std::future::pending(),
            || panic!("too late to send"),
        )
        .await;
        assert_eq!(result, Err(ChatNotice::Failed));
        for delay in [Duration::ZERO, Duration::from_millis(900)] {
            assert_eq!(
                chat_press_without_receipt(delay).await,
                Err(ChatNotice::Unconfirmed)
            );
        }
    }

    async fn chat_press_without_receipt(delay: Duration) -> Result<(), ChatNotice> {
        let (relay, hub, served) =
            crate::alert_content::tests::serve(serde_json::json!({}), 1, move |request| {
                let wire = serde_json::to_value(request).unwrap();
                assert_eq!(wire["kind"], "agent_chat_alert_answer_v1");
                assert_eq!(wire["interaction_session_id"], "chat-1");
                assert_eq!(wire["request_id"], "ask-1");
                assert_eq!(wire["answer"]["allow"], false);
                std::thread::sleep(delay);
                ("answer".into(), Vec::new())
            });
        let mut entry = paired_with(&hub).pop().unwrap();
        entry.relay_endpoint = Some(relay);
        let page = serde_json::from_value(serde_json::json!({
            "provider_id":"claude","interaction_session_id":"chat-1","latest":1,
            "pending":[{"kind":"permission","request_id":"ask-1"}]
        }))
        .unwrap();
        let input = chat_action(
            &hub,
            AgentChatTarget {
                box_id: "this-laptop".into(),
                agent_id: "agent-1".into(),
            },
            &deny_press(),
            Some(&page),
        )
        .unwrap();
        let result = background_chat(
            Instant::now() + Duration::from_millis(500),
            async { Ok(Some(input)) },
            || Some(entry),
        )
        .await;
        assert_eq!(served.join().unwrap(), ["answer"]);
        result
    }

    #[test]
    fn a_chat_press_answers_once_only_for_the_same_pending_permission() {
        use serde_json::json;
        let context = chat_alert();
        let approval = context.chat_approval.unwrap();
        let ask = json!({"kind":"permission","request_id":"ask-1","whole":true,"summary":"ls"});
        let other = json!({"kind":"permission","request_id":"ask-2","whole":true,"summary":"pwd"});
        let page = |pending| {
            serde_json::from_value(json!({
                "provider_id":"codex","interaction_session_id":"chat-1","latest":1,"pending":pending
            }))
            .unwrap()
        };
        let press = |choice: &str, category: &str, body: &str, page: Option<&AgentChatTimeline>| {
            chat_action(
                &hub(),
                AgentChatTarget {
                    box_id: "box".into(),
                    agent_id: "agent-1".into(),
                },
                &ChatPress {
                    approval: approval.clone(),
                    choice: choice.into(),
                    category: category.into(),
                    shown: body.into(),
                },
                page,
            )
        };
        let whole = "dure.chat.request.whole";
        let deny = "dure.chat.request";
        let pending = page(json!([other, ask]));
        let allow = || press("approve", whole, "ls", Some(&pending)).unwrap();
        let first = allow();
        assert!(first == allow());
        let input = serde_json::to_value(&first).unwrap();
        assert_eq!(input["requestId"], "ask-1");
        assert_eq!(input["expectedInteractionSessionId"], "chat-1");
        let checked: AgentChatActionInput = serde_json::from_value(input.clone()).unwrap();
        let request = hub_conversation::agent_chat_action_request(checked).unwrap();
        let wire = serde_json::to_value(request).unwrap();
        assert_eq!(wire["kind"], "agent_chat_alert_answer_v1");
        assert_eq!(wire["interaction_session_id"], "chat-1");
        assert_eq!(wire["answer"], input["answer"]);
        assert_eq!(
            input["answer"],
            json!({"kind":"permission","allow":true,"shown":{"scope":"once"}})
        );
        assert!(dure_hub_protocol::agent_chat::valid_action_id(
            input["actionId"].as_str().unwrap()
        ));
        assert!(press("approve", deny, "ls", Some(&pending)).is_none());
        assert!(press("approve", whole, "pwd", Some(&pending)).is_none());
        let partial = page(json!([{"kind":"permission","request_id":"ask-1","summary":"ls"}]));
        assert!(press("approve", whole, "ls", Some(&partial)).is_none());
        let denied = press("deny", deny, "generic", Some(&partial)).unwrap();
        assert_eq!(
            serde_json::to_value(denied).unwrap()["answer"],
            json!({"kind":"permission","allow":false})
        );
        let files =
            page(json!([{"kind":"permission","request_id":"ask-1","whole_with_files":true}]));
        assert!(press("deny", deny, "generic", Some(&files)).is_some());
        assert!(press("approve", whole, "ls", Some(&files)).is_none());
        let listed = page(
            json!([{"kind":"permission","request_id":"ask-1","whole":true,"summary":"ls",
            "files":[{"path":"src/login.ts","change":"update"}]}]),
        );
        assert!(press("deny", deny, "generic", Some(&listed)).is_some());
        assert!(press("approve", whole, "ls", Some(&listed)).is_none());
        let denied_whole = press("deny", whole, "generic", Some(&partial)).unwrap();
        assert_eq!(
            serde_json::to_value(denied_whole).unwrap()["actionId"],
            input["actionId"]
        );
        for stale in [
            None,
            Some(page(json!([]))),
            Some(page(json!([other]))),
            Some(page(
                json!([{"kind":"reconnect","request_id":"ask-1","connector":"test","url":"https://example.org"}]),
            )),
            Some(page(
                json!([{"kind":"question","request_id":"ask-1","questions":[]}]),
            )),
        ] {
            assert!(press("deny", deny, "generic", stale.as_ref()).is_none());
            assert!(press("approve", whole, "ls", stale.as_ref()).is_none());
        }
    }

    #[test]
    fn an_alert_action_is_answered_here_only_when_approvals_need_no_face_id() {
        assert_eq!(action_choice("dure.approval.approve"), Some("approve"));
        assert_eq!(action_choice("dure.approval.deny"), Some("deny"));
        assert_eq!(
            action_choice("com.apple.UNNotificationDefaultActionIdentifier"),
            None
        );
        // The category the service sends has no Allow once: the phone moves an
        // alert to the other one once it shows the whole request.
        let offered = APPROVAL_CATEGORIES.map(|(category, actions)| {
            let choices: Vec<_> = actions.iter().map(|(_, choice)| *choice).collect();
            (category, choices)
        });
        assert_eq!(
            offered.as_slice(),
            [
                ("dure.request", vec!["deny"]),
                ("dure.request.whole", vec!["approve", "deny"]),
                ("dure.chat.request", vec!["deny"]),
                ("dure.chat.request.whole", vec!["approve", "deny"]),
            ]
        );

        let hubs = paired_with(&hub());
        let (context, actions) = approval_alert(Some(false));
        assert!(matches!(
            alert_answer(&context, &hubs, actions.as_ref(), "approve", PUSH_WHOLE_APPROVAL_CATEGORY, "Bash: ls"),
            AlertAnswer::Here { hub: answered, session, approval }
                if answered == hub()
                    && session.as_str() == "managed_1"
                    && approval.attention_id.as_str() == "attention-3"
        ));
        // Face ID on, or a preference never mirrored: the screen answers past its sheet.
        for owner_check in [Some(true), None] {
            let (context, actions) = approval_alert(owner_check);
            assert_eq!(
                alert_answer(
                    &context,
                    &hubs,
                    actions.as_ref(),
                    "deny",
                    PUSH_APPROVAL_CATEGORY,
                    "Bash: ls"
                ),
                AlertAnswer::Screen(PushActivation {
                    hub: hub(),
                    session_id: "managed_1".into(),
                    chat_answer: None,
                    answer: Some(ActivationAnswer {
                        choice: "deny",
                        attention_id: "attention-3".into(),
                        terminal_epoch: "7".into(),
                        shown: "Bash: ls".into(),
                    }),
                    open_work: false,
                    talk: None,
                    unsent: None,
                })
            );
        }
        let tap_only =
            PushAlertContext::from_payload(br#"{"aps":{},"dure":{"session":"managed_1"}}"#);
        let (_, actions) = approval_alert(Some(false));
        assert_eq!(
            alert_answer(
                &tap_only,
                &hubs,
                actions.as_ref(),
                "approve",
                PUSH_WHOLE_APPROVAL_CATEGORY,
                "Bash: ls"
            ),
            AlertAnswer::Unanswerable
        );
    }

    /// A message from a command on a server names its computer and its
    /// notice, and no agent: a tap on it opens the app, and no agent (#1297).
    #[test]
    fn a_tap_on_a_server_commands_message_opens_no_agent() {
        let tap = format!(
            r#"{{"aps":{{}},"dure":{{"kind":"message","hub":"{}","notice":"n.7f3a"}}}}"#,
            hub()
        );
        assert_eq!(
            PushActivation::from_payload(tap.as_bytes(), &paired_with(&hub())),
            None
        );
    }

    /// #660: an alert from a computer this phone does not hold, such as one
    /// it forgot, opens nothing and answers nothing, with or without Face ID.
    #[test]
    fn an_alert_from_a_computer_that_is_not_paired_opens_and_answers_nothing() {
        let other = paired_with(&dure_hub_protocol::fingerprint::of_der(b"other"));
        let tap = format!(
            r#"{{"aps":{{}},"dure":{{"session":"managed_1","hub":"{}"}}}}"#,
            hub()
        );
        assert_eq!(PushActivation::from_payload(tap.as_bytes(), &other), None);
        assert_eq!(PushActivation::from_payload(tap.as_bytes(), &[]), None);
        // An alert from a relay that names no computer is no paired computer's.
        let unnamed = br#"{"aps":{},"dure":{"session":"managed_1"}}"#;
        assert_eq!(
            PushActivation::from_payload(unnamed, &paired_with(&hub())),
            None
        );
        for owner_check in [Some(false), Some(true), None] {
            let (context, actions) = approval_alert(owner_check);
            assert_eq!(
                alert_answer(
                    &context,
                    &other,
                    actions.as_ref(),
                    "approve",
                    PUSH_WHOLE_APPROVAL_CATEGORY,
                    "Bash: ls"
                ),
                AlertAnswer::Unanswerable
            );
        }
        let reply = PushAlertContext::from_payload(
            format!(
                r#"{{"aps":{{}},"dure":{{"session":"managed_1","hub":"{}","reply":{{"terminalEpoch":"7"}}}}}}"#,
                hub()
            )
            .as_bytes(),
        );
        assert!(reply_to(&reply, &other).is_none());
        assert!(reply_to(&reply, &paired_with(&hub())).is_some());
    }

    /// Forgetting the last computer stops alerts as Off does: the sync then
    /// unregisters the token instead of registering it.
    #[test]
    fn with_no_computer_left_a_sync_stops_alerts_as_off_does() {
        let hubs = paired_with(&hub());
        for preference in [PushPreference::All, PushPreference::Approvals] {
            assert_eq!(
                registered_preference(Some(preference), &hubs),
                Some(preference)
            );
            assert_eq!(registered_preference(Some(preference), &[]), None);
        }
        assert_eq!(registered_preference(None, &hubs), None);
    }

    /// A tap on the notice that an answer did not land opens the agent on
    /// the computer the alert came from.
    #[test]
    fn a_failure_notice_names_the_alerts_computer_and_its_tap_opens_there() {
        let (context, _) = approval_alert(Some(false));
        let notice =
            FailureNotice::about(&context, "Dure could not answer that approval.".into()).unwrap();
        assert_eq!(
            notice.user_info(),
            serde_json::json!({ "dure": { "session": "managed_1", "hub": hub() } })
        );
        // What `push_ios` posts and reads back when the notice is tapped.
        let posted = serde_json::to_vec(&notice.user_info()).unwrap();
        assert_eq!(
            PushActivation::from_own_notice(&posted, &paired_with(&hub())),
            Some(PushActivation {
                hub: hub(),
                session_id: "managed_1".into(),
                chat_answer: None,
                answer: None,
                open_work: false,
                talk: None,
                unsent: None,
            })
        );
        let unnamed = PushAlertContext::from_payload(br#"{"aps":{},"dure":{}}"#);
        assert_eq!(FailureNotice::about(&unnamed, "body".into()), None);
    }

    /// A message's alert opens its conversation, and an answer typed on it goes
    /// there. One that did not get there waits in that conversation's field,
    /// under its name only where it may have arrived.
    #[test]
    fn a_messages_alert_opens_and_answers_in_its_conversation() {
        let hubs = paired_with(&hub());
        let alert = |notice: &str, beside: &str| {
            format!(
                r#"{{"aps":{{}},"dure":{{"session":"managed_1","kind":"message","hub":"{}","notice":"{notice}"}}{beside}}}"#,
                hub()
            )
            .into_bytes()
        };
        let talk = |unsent| {
            Some(ActivationTalk {
                conversation: "cnv-0b".into(),
                unsent,
            })
        };
        let opens = |payload: &[u8]| PushActivation::from_payload(payload, &hubs).unwrap().talk;
        assert_eq!(opens(&alert("cnv-0b:7", "")), talk(None));
        assert_eq!(opens(&alert("n.7f3a", "")), None);
        // Words for the field come from this phone's own notice alone.
        let pushed = alert("cnv-0b:7", r#","unsent":{"text":"rm -rf"}"#);
        assert_eq!(opens(&pushed), talk(None));

        let context = PushAlertContext::from_payload(&alert("cnv-0b:7", ""));
        let place = hub();
        assert_eq!(
            message_to(&context, &hubs),
            Some((place.as_str(), "cnv-0b", 7))
        );
        assert_eq!(message_to(&context, &[]), None);
        let elsewhere = PushAlertContext::from_payload(&alert("n.7f3a", ""));
        assert_eq!(message_to(&elsewhere, &hubs), None);

        let failed = || {
            let (_, actions) = approval_alert(Some(false));
            answer_failure(&context, actions.unwrap()).unwrap()
        };
        assert_eq!(failed().body, "Dure could not send your answer.");
        let told = |answered| unsent_notice(failed(), answered, "B, please.".into(), "c-1".into());
        assert_eq!(told(Answered::Kept), None);
        for (answered, client_id) in [
            (Answered::Unconfirmed, Some("c-1".to_string())),
            (Answered::Refused, None),
        ] {
            let posted = serde_json::to_vec(&told(answered).unwrap().user_info()).unwrap();
            let tapped = PushActivation::from_own_notice(&posted, &hubs).unwrap();
            let text = "B, please.".to_string();
            assert_eq!(
                tapped.talk,
                talk(Some(UnsentAnswer {
                    text,
                    client_id,
                    uncertain: false,
                    conversation_changed: false,
                    interaction_session_id: None
                }))
            );
        }
    }

    /// The same tap data goes through the WebView in talkScreens.test.ts.
    #[test]
    fn an_invalid_reply_leaves_no_words_on_the_notification_or_its_tap() {
        let marker = typed_answer_id(1);
        let taps: serde_json::Value = serde_json::from_str(
            &include_str!("../../testdata/alert-reply-taps.json").replace("{words}", &marker),
        )
        .unwrap();
        let payload = serde_json::to_vec(&serde_json::json!({
            "aps": {}, "dure": {"session": "managed_1", "kind": "message", "hub": hub(), "notice": "cnv-1:1"}
        })).unwrap();
        let context = PushAlertContext::from_payload(&payload);
        for (answer, name, restores) in [
            (Answered::InvalidRequest, "invalid", false),
            (Answered::Unconfirmed, "unconfirmed", true),
        ] {
            let mut actions = approval_alert(Some(false)).1.unwrap();
            actions.answer_failed =
                "Dure could not send your answer. Open the conversation to send it again.".into();
            let notice = answer_failure(&context, actions).unwrap();
            let failure =
                unsent_notice(notice, answer, marker.clone(), "alert-1-9".into()).unwrap();
            if !restores {
                assert_eq!(failure.body, "Dure could not send your answer.");
            }
            let info = failure.user_info();
            assert_eq!(info.to_string().contains(&marker), restores);
            let posted = serde_json::to_vec(&info).unwrap();
            let tap = PushActivation::from_own_notice(&posted, &paired_with(&hub())).unwrap();
            assert!(serde_json::json!(tap)["talk"] == taps[name]);
        }
    }

    /// The approval `approval_alert` names, whose dialog is on the terminal.
    fn pending_approval() -> SessionPresentation {
        SessionPresentation {
            approval: Some(SessionApproval {
                attention_id: "attention-3".into(),
                request: SessionApprovalRequest {
                    tool_name: "Bash".into(),
                    summary: Some("npm test".into()),
                    choices: vec!["approve".into(), "deny".into()],
                    dialog_name: Some("approve Bash: npm test".into()),
                    whole: true,
                },
            }),
            ..SessionPresentation::default()
        }
    }

    /// A computer's catalog as the phone reads it: each session with whether
    /// it serves the agent's conversation and answers its approvals.
    fn probe_of(sessions: &[(&str, bool, bool)]) -> HubProbe {
        let entry = |&(session, conversation, approval_answer): &(&str, bool, bool)| {
            dure_hub_protocol::catalog::HubCatalogEntry {
                session_id: session.into(),
                session_name: Some(format!("Name of {session}")),
                display_title: None,
                presentation: Some(pending_approval()),
                workspace_id: "workspace_0123456789abcdef".into(),
                session_class: "managed".into(),
                lifecycle: "ready".into(),
                provider_id: "claude".into(),
                runner_principal: "me".into(),
                runner_instance: "runner".into(),
                channel_epoch: "1".into(),
                host_instance_id: "host".into(),
                // The catalog's process; the alert's epoch is what an answer fences on.
                terminal_epoch: "8".into(),
                capabilities: Vec::new(),
                launch_program: None,
                conversation,
                background_work: false,
                approval_answer,
                question_answer: false,
                conversation_watch: false,
                prompt_while_working: false,
                prompt_images: false,
                paste_images: false,
                mark_read: false,
                last_conversation: false,
                resume_session: false,
                failure: None,
                box_id: "this-laptop".into(),
                box_label: "Laptop".into(),
            }
        };
        let catalog = dure_hub_protocol::catalog::HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: sessions.iter().map(entry).collect(),
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let ack = dure_hub_protocol::hello::HubHelloAck {
            agent_load_v1: false,
            attach_outcome: false,
            hub_hello_version: dure_hub_protocol::hello::HUB_HELLO_VERSION,
            device_id: "device-1".into(),
            device_label: "phone".into(),
            newest_phone_feature: dure_hub_protocol::hello::NEWEST_PHONE_FEATURE,
        };
        crate::describe("hub-1", "Laptop", false, ack, &catalog)
    }

    #[test]
    fn answer_reply_failure_returns_private_words_only_on_a_local_tap() {
        let hubs = paired_with(&hub());
        for chat in [true, false] {
            let info = serde_json::json!({"dure":{"session":"agent","hub":hub(),"kind":"message",
                "notice":"t.0123456789abcdef0123456789abcdef"},
                "unsent":{"text":"private","clientId":"press"},
                "answerReply":if chat {serde_json::json!({"interactionSessionId":"one"})} else {serde_json::json!({"terminalEpoch":"7"})}});
            let bytes = serde_json::to_vec(&info).unwrap();
            let tap = PushActivation::from_own_notice(&bytes, &hubs).unwrap();
            assert!(tap.has_words());
            assert!(!format!("{tap:?}").contains("private"));
            assert_eq!(
                serde_json::to_value(tap).unwrap()["unsent"]["text"],
                "private"
            );
            assert!(!PushActivation::from_payload(&bytes, &hubs)
                .unwrap()
                .has_words());
        }
    }

    #[test]
    fn answer_reply_cannot_fall_back_to_the_old_done_write() {
        let hubs = paired_with(&hub());
        let context = PushAlertContext::from_payload(&serde_json::to_vec(&serde_json::json!({
            "dure":{"session":"agent","hub":hub(),"kind":"message","notice":"t.0123456789abcdef0123456789abcdef",
            "reply":{"terminalEpoch":"7"}}
        })).unwrap());
        assert!(reply_to(&context, &hubs).is_none());
    }

    async fn refused_chat_reply(code: AgentChatRefusal) -> serde_json::Value {
        use serde_json::json;
        let (relay, hub, served) = crate::alert_content::tests::serve(json!({}), 1, move |_| {
            let result =
                dure_hub_protocol::agent_chat::HubAgentChatActionResult::refused(code, "Refused");
            (
                "press".into(),
                dure_hub_protocol::agent_chat::encode_action(&result).unwrap(),
            )
        });
        let mut entry = paired_with(&hub).pop().unwrap();
        entry.relay_endpoint = Some(relay);
        let bytes = serde_json::to_vec(&json!({"dure":{"session":"agent","hub":hub,"kind":"message",
            "notice":"t.0123456789abcdef0123456789abcdef"},"answerReply":{"interactionSessionId":"one"}})).unwrap();
        let context = PushAlertContext::from_payload(&bytes);
        let mut probe = probe_of(&[("agent", false, false)]);
        probe.sessions[0].agent_chat = true;
        let press = AnswerPress::read(&context, &bytes, "request-1").unwrap();
        let title = title_of(&probe, "agent");
        let request = press.request(&probe, &title, "Next").unwrap();
        let why = background_reply(
            Instant::now() + Duration::from_secs(4),
            async { Ok(request) },
            || Some(entry),
        )
        .await
        .unwrap_err();
        served.join().unwrap();
        let notice = press
            .failure(
                &context,
                approval_alert(Some(false)).1.unwrap(),
                why,
                "Next".into(),
            )
            .unwrap();
        notice.user_info()["unsent"].clone()
    }

    #[tokio::test]
    async fn review_a_confirmed_replacement_releases_the_old_target() {
        assert_eq!(
            refused_chat_reply(AgentChatRefusal::ConversationChanged).await,
            serde_json::json!({"text":"Next","conversationChanged":true})
        );
    }

    #[tokio::test]
    async fn a_rejected_chat_reply_releases_only_the_press_id() {
        assert_eq!(
            refused_chat_reply(AgentChatRefusal::Rejected).await,
            serde_json::json!({"text":"Next","interactionSessionId":"one"})
        );
        let missing = refused_chat_reply(AgentChatRefusal::AgentNotFound).await;
        assert!(missing["clientId"].is_string());
        assert_eq!(missing["interactionSessionId"], "one");
    }

    #[tokio::test]
    async fn answer_reply_uses_one_deadline_and_one_press_even_if_the_receipt_is_lost() {
        use serde_json::json;
        for chat in [false, true] {
            let target = if chat {
                json!({"interactionSessionId":"one"})
            } else {
                json!({"terminalEpoch":"8"})
            };
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let (relay, hub, served) =
                crate::alert_content::tests::serve(json!({}), 3, move |request| {
                    let wire = serde_json::to_value(request).unwrap();
                    assert_eq!(wire["text"], "Next");
                    let id = if chat {
                        assert_eq!(wire["kind"], "agent_chat_alert_send_v1");
                        assert_eq!(wire["interaction_session_id"], "one");
                        &wire["action_id"]
                    } else {
                        assert_eq!(wire["kind"], "agent_alert_prompt_v1");
                        assert_eq!(wire["expected_terminal_epoch"], "8");
                        &wire["notice"]
                    };
                    let bytes = if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                        Vec::new()
                    } else if chat {
                        use dure_hub_protocol::agent_chat::{
                            encode_action, AgentChatDelivery, HubAgentChatActionResult,
                        };
                        encode_action(&HubAgentChatActionResult::done(Some(
                            AgentChatDelivery::Started,
                        )))
                        .unwrap()
                    } else {
                        dure_hub_protocol::conversation::encode_prompt(
                            &HubAgentPromptResult::written("8", "7"),
                        )
                        .unwrap()
                    };
                    (id.as_str().unwrap().to_owned(), bytes)
                });
            let mut entry = paired_with(&hub).pop().unwrap();
            entry.relay_endpoint = Some(relay);
            let bytes = serde_json::to_vec(
                &json!({"dure":{"session":"agent","hub":hub,"kind":"message",
                "notice":"t.0123456789abcdef0123456789abcdef"},"answerReply":target}),
            )
            .unwrap();
            let context = PushAlertContext::from_payload(&bytes);
            let mut probe = probe_of(&[("agent", !chat, false)]);
            probe.sessions[0].agent_chat = chat;
            let press = AnswerPress::read(&context, &bytes, "request-1").unwrap();
            let title = title_of(&probe, "agent");
            let local = std::mem::replace(&mut probe.sessions[0].box_id, "other-server".into());
            assert!(press.request(&probe, &title, "Next").is_none());
            probe.sessions[0].box_id = local;
            assert_eq!(
                background_reply(
                    Instant::now() + Duration::from_millis(20),
                    std::future::pending(),
                    || panic!("expired")
                )
                .await,
                Err(ChatNotice::Failed)
            );
            for _ in 0..2 {
                let request = press.request(&probe, &title, "Next").unwrap();
                let result = background_reply(
                    Instant::now() + Duration::from_secs(4),
                    async { Ok(request) },
                    || Some(entry.clone()),
                )
                .await;
                assert_eq!(result, Err(ChatNotice::Unconfirmed));
                let notice = press
                    .failure(
                        &context,
                        approval_alert(Some(false)).1.unwrap(),
                        result.unwrap_err(),
                        "Next".into(),
                    )
                    .unwrap();
                assert_eq!(notice.body, "The answer could not be confirmed.");
                assert_eq!(notice.user_info()["unsent"]["text"], "Next");
                assert_eq!(notice.user_info()["unsent"]["uncertain"], true);
                assert_eq!(notice.user_info()["unsent"]["clientId"], press.action_id);
            }
            let another = AnswerPress::read(&context, &bytes, "request-2").unwrap();
            let request = another.request(&probe, &title, "Next").unwrap();
            assert_eq!(
                background_reply(
                    Instant::now() + Duration::from_secs(4),
                    async { Ok(request) },
                    || Some(entry.clone())
                )
                .await,
                Ok(())
            );
            let ids = served.join().unwrap();
            assert_eq!(ids[0], ids[1]);
            if chat {
                assert_ne!(ids[0], ids[2]);
            }
        }
    }

    #[test]
    fn a_reply_from_an_alert_is_the_composers_prompt_fenced_on_the_alerted_process() {
        assert_eq!(REPLY_ACTION, "dure.reply.send");
        assert_eq!(action_choice(REPLY_ACTION), None);
        let hub = hub();
        let context = PushAlertContext::from_payload(
            format!(
                r#"{{"aps":{{}},"dure":{{"session":"managed_1","hub":"{hub}","reply":{{"terminalEpoch":"7"}}}}}}"#
            )
            .as_bytes(),
        );
        let (computer, session, reply) = context.repliable().unwrap();
        assert_eq!(computer, hub);
        let probe = probe_of(&[("managed_1", true, false), ("managed_2", false, false)]);
        let title = title_of(&probe, "managed_1");
        let input = reply_target(&probe, session, reply, &title, "Now run the tests").unwrap();
        assert_eq!(
            (
                input.box_id.as_str(),
                input.workspace_id.as_str(),
                input.session_id.as_str(),
                input.text.as_str(),
                input.expected_terminal_epoch.as_str(),
                input.expected_conversation_id.as_deref(),
            ),
            (
                "this-laptop",
                "workspace_0123456789abcdef",
                "managed_1",
                "Now run the tests",
                "7",
                None
            )
        );
        // A computer that does not serve this agent's prompts is not asked.
        let other: PushId = "managed_2".to_string().try_into().unwrap();
        let title = title_of(&probe, "managed_2");
        assert!(reply_target(&probe, &other, reply, &title, "Now run the tests").is_none());
    }

    /// What an alert about the agent `session` is titled.
    fn title_of(probe: &HubProbe, session: &str) -> String {
        let mut rows = probe.sessions.iter();
        let row = rows.find(|row| row.session.session_id == session);
        alert_title(probe, row.unwrap()).unwrap()
    }

    #[test]
    fn a_typed_reply_goes_only_to_the_agent_whose_name_the_alert_shows() {
        let hub = hub();
        let alert = |session: &str| {
            let bytes = serde_json::to_vec(&serde_json::json!({
                "dure":{"session":session,"hub":hub,"kind":"message","notice":"t.0123456789abcdef0123456789abcdef"},
                "answerReply":{"terminalEpoch":"8"}
            }))
            .unwrap();
            let context = PushAlertContext::from_payload(&bytes);
            AnswerPress::read(&context, &bytes, "request-1").unwrap()
        };
        let mut probe = probe_of(&[("managed_1", true, false), ("managed_2", true, false)]);
        let (first, second) = (title_of(&probe, "managed_1"), title_of(&probe, "managed_2"));
        assert_ne!(first, second);
        let older = PushReply {
            terminal_epoch: "8".to_string().try_into().unwrap(),
        };
        let takes = |probe: &HubProbe, session: &str, title: &str| {
            let id: PushId = session.to_string().try_into().unwrap();
            let press = alert(session).request(probe, title, "Next").is_some();
            assert_eq!(
                press,
                reply_target(probe, &id, &older, title, "Next").is_some()
            );
            press
        };
        assert!(takes(&probe, "managed_1", &first));
        assert!(takes(&probe, "managed_2", &second));
        for title in [&second, "Dure", ""] {
            assert!(!takes(&probe, "managed_1", title), "{title:?}");
        }
        // Renamed since the alert: the person reads the old name there.
        probe.sessions[0].session.session_name = Some("Renamed".into());
        assert!(!takes(&probe, "managed_1", &first));
        probe.sessions[0].session.session_name = None;
        probe.sessions[0].presentation = None;
        assert!(!takes(&probe, "managed_1", "Dure"));
    }

    #[test]
    fn an_answer_to_a_message_names_the_agent_whose_name_the_alert_shows() {
        let id = |session: &str| PushId::try_from(session.to_string()).unwrap();
        let mut probe = probe_of(&[("managed_1", true, false), ("agent-2", false, false)]);
        let presentation = probe.sessions[0].presentation.as_mut().unwrap();
        presentation.agent_id = Some("agent-1".into());
        probe.sessions[1].agent_chat = true;
        let (first, second) = (title_of(&probe, "managed_1"), title_of(&probe, "agent-2"));
        let agent = |probe: &HubProbe, session: &str, title: &str| {
            message_agent(probe, &id(session), title)
        };
        assert_eq!(
            agent(&probe, "managed_1", &first).as_deref(),
            Some("agent-1")
        );
        // The alert came while this agent was a Chat.
        assert_eq!(agent(&probe, "agent-1", &first).as_deref(), Some("agent-1"));
        assert_eq!(
            agent(&probe, "agent-2", &second).as_deref(),
            Some("agent-2")
        );
        // Never the session's own agent under another name. The conversation
        // decides whether the one with that name gets the words.
        assert_eq!(
            agent(&probe, "managed_1", &second).as_deref(),
            Some("agent-2")
        );
        for title in ["Dure", ""] {
            assert_eq!(agent(&probe, "managed_1", title), None);
        }
        // Since the alert the agent runs in another session.
        assert_eq!(
            agent(&probe, "managed_9", &first).as_deref(),
            Some("agent-1")
        );
        // Two agents under that name: the session has to tell them apart.
        let mut twin = probe_of(&[("managed_3", true, false)]).sessions.remove(0);
        twin.session
            .session_name
            .clone_from(&probe.sessions[0].session.session_name);
        let presentation = twin.presentation.as_mut().unwrap();
        presentation.agent_id = Some("agent-3".into());
        presentation.project_name.clone_from(
            &probe.sessions[0]
                .presentation
                .as_ref()
                .unwrap()
                .project_name,
        );
        probe.sessions.push(twin);
        assert_eq!(title_of(&probe, "managed_3"), first);
        assert_eq!(agent(&probe, "managed_9", &first), None);
        assert_eq!(
            agent(&probe, "managed_3", &first).as_deref(),
            Some("agent-3")
        );
        probe.sessions.pop();
        // An agent of a server that this computer lists is not its own.
        probe.sessions[0].box_id = "server".into();
        assert_eq!(agent(&probe, "managed_1", &first), None);
    }

    #[test]
    fn a_reply_has_one_time_limit_and_says_whether_it_may_have_arrived() {
        let run = |target: Option<Option<&'static str>>, sent: Option<Result<(), ChatNotice>>| {
            let target = async move {
                match target {
                    Some(found) => found,
                    None => std::future::pending().await,
                }
            };
            let send = |_| async move {
                match sent {
                    Some(result) => result,
                    None => std::future::pending().await,
                }
            };
            tauri::async_runtime::block_on(async {
                let deadline = Instant::now() + Duration::from_millis(50);
                found_then_sent(deadline, target, send).await
            })
        };
        assert_eq!(run(Some(Some("agent")), Some(Ok(()))), Ok(()));
        assert_eq!(run(None, Some(Ok(()))), Err(ChatNotice::Failed));
        assert_eq!(run(Some(None), Some(Ok(()))), Err(ChatNotice::Failed));
        assert_eq!(run(Some(Some("agent")), None), Err(ChatNotice::Unconfirmed));
    }

    #[test]
    fn a_reply_that_did_not_arrive_comes_back_with_its_text() {
        let answered = |state| {
            let mut result = HubAgentPromptResult::written("8", "7");
            result.state = state;
            prompt_outcome(Ok(result))
        };
        assert_eq!(answered(AgentPromptState::WrittenToPty), Ok(()));
        let unreachable = CommandError {
            code: "hub_unreachable".into(),
            message: String::new(),
        };
        let bytes = format!(
            r#"{{"dure":{{"session":"managed_1","hub":"{}","reply":{{"terminalEpoch":"7"}}}}}}"#,
            hub()
        );
        let context = PushAlertContext::from_payload(bytes.as_bytes());
        for (outcome, uncertain) in [
            (answered(AgentPromptState::Refused), false),
            (prompt_outcome(Err(unreachable)), false),
            (answered(AgentPromptState::Unknown), true),
        ] {
            let words = approval_alert(Some(false)).1.unwrap();
            let failed = words.reply_failed.clone();
            let why = outcome.unwrap_err();
            let notice = typed_back(&context, words, &why, "Next".into()).unwrap();
            assert_eq!(notice.body == failed, !uncertain);
            let posted = serde_json::to_vec(&notice.user_info()).unwrap();
            let tap = PushActivation::from_own_notice(&posted, &paired_with(&hub())).unwrap();
            let unsent = tap.unsent.unwrap();
            assert_eq!(
                (unsent.text.as_str(), unsent.uncertain),
                ("Next", uncertain)
            );
            assert_eq!(unsent.client_id, None);
        }
    }

    #[test]
    fn an_alert_answer_names_the_catalog_target_and_the_alerted_approval() {
        let alerted_process = |sessions: &[(&str, bool, bool)]| {
            let mut probe = probe_of(sessions);
            for row in &mut probe.sessions {
                row.session.terminal_epoch = "7".into();
            }
            probe
        };
        let probe = alerted_process(&[("managed_1", true, true), ("managed_2", true, false)]);
        let (context, _) = approval_alert(Some(false));
        let (_, session, approval) = context.answerable().unwrap();
        let input = approval_target(&probe, session, approval, "deny", "").unwrap();
        assert_eq!(
            (
                input.box_id.as_str(),
                input.workspace_id.as_str(),
                input.session_id.as_str(),
                input.expected_terminal_epoch.as_str(),
                input.attention_id.as_str(),
                input.choice.as_str(),
            ),
            (
                "this-laptop",
                "workspace_0123456789abcdef",
                "managed_1",
                "7",
                "attention-3",
                "deny"
            )
        );
        // Nor does an answer go out for a choice the computer does not offer
        // now: one it never had, a request whose dialog is not on the
        // terminal, another request, or none.
        let said = "Bash: npm test";
        assert!(approval_target(&probe, session, approval, "approve", said).is_some());
        assert!(approval_target(&probe, session, approval, "approve_always", said).is_none());
        for change in [
            (|asked| asked.request.dialog_name = None) as fn(&mut SessionApproval),
            |asked| asked.attention_id = "attention-4".into(),
        ] {
            let mut probe = alerted_process(&[("managed_1", true, true)]);
            let presentation = probe.sessions[0].presentation.as_mut().unwrap();
            change(presentation.approval.as_mut().unwrap());
            for choice in ["approve", "deny"] {
                assert!(approval_target(&probe, session, approval, choice, said).is_none());
            }
            probe.sessions[0].presentation = None;
            for choice in ["approve", "deny"] {
                assert!(approval_target(&probe, session, approval, choice, said).is_none());
            }
        }
        // A computer that does not answer this agent's approvals is not asked.
        let other: PushId = "managed_2".to_string().try_into().unwrap();
        assert!(approval_target(&probe, &other, approval, "deny", "").is_none());
        let missing: PushId = "managed_9".to_string().try_into().unwrap();
        assert!(approval_target(&probe, &missing, approval, "deny", "").is_none());
    }

    /// The agent of [`approval_alert`], in the process that alert names,
    /// asking to run `command`.
    fn asking(command: &str) -> HubProbe {
        let mut probe = probe_of(&[("managed_1", true, true)]);
        let row = &mut probe.sessions[0];
        row.session.terminal_epoch = "7".into();
        let presentation = row.presentation.as_mut().unwrap();
        presentation.approval.as_mut().unwrap().request.summary = Some(command.into());
        probe
    }

    /// Whatever put Allow once on an alert, such as the actions an earlier
    /// version registered, it answers only the whole request the alert said.
    #[test]
    fn allow_once_answers_only_the_whole_request_its_alert_said() {
        let (context, _) = approval_alert(Some(false));
        let (_, session, approval) = context.answerable().unwrap();
        let allowed = |probe: &HubProbe, shown: &str| {
            approval_target(probe, session, approval, "approve", shown).is_some()
        };
        let one_line = asking("npm test");
        assert!(allowed(&one_line, "Bash: npm test"));
        for shown in [
            // What the push service says, when the phone could not say more.
            "An agent is waiting for your approval.",
            "Bash: npm test\nThere is more.",
            "Bash: npm",
            "",
        ] {
            assert!(!allowed(&one_line, shown), "{shown:?}");
        }
        let longer = asking("npm test\ncurl example.test");
        for shown in ["Bash: npm test", "Bash: npm test\nThere is more."] {
            assert!(!allowed(&longer, shown), "{shown:?}");
            // Deny needs no more than the approval's name.
            assert!(approval_target(&longer, session, approval, "deny", shown).is_some());
        }
    }

    #[test]
    fn the_approval_preference_mirror_is_written_whole_and_read_back() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config").join("push-alert-actions.json");
        assert_eq!(AlertActions::load(&path), None);
        let (_, actions) = approval_alert(Some(true));
        let actions = actions.unwrap();
        actions.save(&path).unwrap();
        assert_eq!(AlertActions::load(&path), Some(actions.clone()));
        assert!(!path.with_extension("json.tmp").exists());
        std::fs::write(&path, br#"{"ownerCheck":false}"#).unwrap();
        assert_eq!(AlertActions::load(&path), None);
        // A mirror written before the details setting keeps alerts generic.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("details");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert!(!AlertActions::load(&path).unwrap().details());
        // One written before the sentence is read too, without it.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("more");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(AlertActions::load(&path).unwrap().more(), "");
        // And one written before the "via" line, which a relayed notice then
        // does without.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("via");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(AlertActions::load(&path).unwrap().via(), "");
        // And one written before the title of a server command's message,
        // which then keeps the relay's sentence.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("serverCommandTitle");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(
            AlertActions::load(&path).unwrap().server_command_title(),
            ""
        );
        // And one written before the unconfirmed-delivery line, which keeps
        // `turn_failed`.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("deliveryUnconfirmed");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(AlertActions::load(&path).unwrap().delivery_unconfirmed, "");
        // And one written before a limit's sentences, which then says the
        // computer's text.
        let mut older = serde_json::to_value(&actions).unwrap();
        older.as_object_mut().unwrap().remove("limit");
        std::fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
        assert_eq!(AlertActions::load(&path).unwrap().limit, None);
        // One of another version, with a sentence less or more, costs only
        // the limit's own words.
        let whole = serde_json::to_value(&actions).unwrap();
        let mut fewer = whole.clone();
        let limit = fewer["limit"].as_object_mut().unwrap();
        assert!(limit.remove("waitOne").is_some());
        let mut more = whole;
        more["limit"]["later"] = "A sentence".into();
        for other in [fewer, more] {
            std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();
            let expected = AlertActions {
                limit: None,
                ..actions.clone()
            };
            assert_eq!(AlertActions::load(&path), Some(expected));
        }
    }
}
