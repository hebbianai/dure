//! What a phone alert says about the agent it names, read from the paired
//! computer when the alert arrives (#625).
//!
//! The relay carries identifiers only: the agent, what happened and the
//! computer that raised it (`PushAlertContext`). The notification service
//! extension (`NotificationService.m`) hands each delivered alert to
//! [`dure_alert_content`], which asks that computer over the same pinned
//! channel the screen uses. Its catalog names the agent, its project and its
//! pending approval or question, and its transcript carries a finished turn's answer.
//! For an agent in a Chat, both come from the newest page of its timeline.
//! Anything missing, refused or late keeps the alert as the relay sent it.
//!
//! A message from a command on a server names its computer and its notice,
//! and no agent. Nothing lists a command, so that alert asks the computer for
//! the notice alone ([`command_alert`]).
//!
//! An alert offers Allow once only when it shows the whole request. The relay
//! sends every approval alert with Deny alone. This module moves one to the
//! category with Allow once when its text is the whole request
//! ([`whole_request`]), and takes Deny away too when the computer takes no
//! answer ([`category`]). `push::answer_from_alert` asks the same again when
//! an action is pressed.

use crate::{
    alert_line::{
        alert_title, allows_once, chat_line, chat_permission, first_line, notice_body,
        request_line, whole_request,
    },
    alert_withdrawal::{AlertMatter, DeliveredAlert, ProbeSnapshot, WaitKind, WireDeliveredAlert},
    hub_store,
    limit_alert::wall_time,
    push::{alerted_request, AlertActions},
    HubProbe, HubProbeSession,
};
use dure_hub_protocol::{
    agent_chat::{
        AgentChatItem, AgentChatPendingKind, AgentChatRole, AgentChatStatus, AgentChatTimeline,
    },
    hello::HubRequest,
    notice::{is_answer_notice, HubNoticeAnswer, NoticeReply, NoticeStatus},
    push::{
        PushAlertContext, PushApproval, PushId, PushKind, PUSH_APPROVAL_CATEGORY,
        PUSH_CHAT_APPROVAL_CATEGORY, PUSH_REPLY_CATEGORY, PUSH_WHOLE_APPROVAL_CATEGORY,
        PUSH_WHOLE_CHAT_APPROVAL_CATEGORY,
    },
};
use serde::Serialize;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The text an alert shows once its computer said who and what.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct AlertText {
    /// The agent and its project.
    pub title: String,
    /// What happened, in the relay's words, when the body says what the
    /// agent asks or said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub body: String,
    /// The category whose actions this text allows, for an alert about an
    /// approval or a message. Any other alert keeps its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<&'static str>,
    /// Kept by the extension beside the original identifiers, only with Reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<NoticeReply>,
    /// The conversation a message is in: the system puts its alerts in one
    /// stack, the newest on top with how many more there are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// Stored beside `dure` in `userInfo` so later reconciliation can judge
    /// whether this exact alert is settled (#5689).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matter: Option<AlertMatter>,
    /// Identifiers of previously delivered alerts from the same computer that
    /// this connection's fresh state proved settled (#5689).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdraw: Vec<String>,
}

/// The category of an alert with no actions: the system knows none by it.
const NO_ACTIONS: &str = "";

/// Past this, most of the extension's time is spent: a finished turn's
/// answer is not asked for, and a notice's words not waited for, so the name
/// still lands before the system gives up on the alert.
const ANSWER_BUDGET: Duration = Duration::from_secs(12);

/// At most this much extra time after the arriving alert's own text is ready
/// may go to fetching personal inbox or Chat pages for older delivered alerts,
/// and never past the alert's overall deadline (#5689).
const WITHDRAWAL_BUDGET: Duration = Duration::from_secs(3);

/// The code and words Dure writes before it closes a Chat turn whose start
/// nobody confirmed (`AGENT_INPUT_UNCONFIRMED_ERROR_CODE` and
/// `AGENT_INPUT_UNCONFIRMED_WORDS` in `crates/dure-app/src/agent_timeline.rs`).
const DELIVERY_UNCONFIRMED_CODE: &str = "agent_conversation_turn_unconfirmed";
const DELIVERY_UNCONFIRMED_WORDS: &str =
    "Message delivery could not be confirmed. Check the conversation before sending again.";

/// The new text for the alert whose whole JSON payload is `payload`, read
/// with the device configuration in `root`. None keeps the alert as it is:
/// an older relay, alerts kept generic, an unknown computer or agent, or a
/// computer that did not answer.
#[cfg(test)]
pub fn read(payload: &[u8], root: &Path) -> Option<AlertText> {
    read_with_delivered_before(payload, &[], root, Instant::now() + ANSWER_BUDGET)
}

#[cfg(test)]
fn read_before(payload: &[u8], root: &Path, deadline: Instant) -> Option<AlertText> {
    read_with_delivered_before(payload, &[], root, deadline)
}

/// Like [`read`], also judging previously `delivered` remote alerts from the
/// same computer against the fresh state already fetched for this alert.
pub fn read_with_delivered(
    payload: &[u8],
    delivered: &[DeliveredAlert],
    root: &Path,
) -> Option<AlertText> {
    read_with_delivered_before(payload, delivered, root, Instant::now() + ANSWER_BUDGET)
}

fn read_with_delivered_before(
    payload: &[u8],
    delivered: &[DeliveredAlert],
    root: &Path,
    deadline: Instant,
) -> Option<AlertText> {
    let context = PushAlertContext::from_payload(payload);
    let command = command_notice(&context);
    let hub = match command {
        Some((hub, _)) => hub,
        None => context.subject()?.0,
    };
    let generic = generic_body(payload)?;
    // A mirror never written by this version counts as generic, so a phone
    // that has not opened the app since the update shows nothing new.
    let actions = AlertActions::load(&AlertActions::path_in(root))?;
    if !actions.details() {
        return None;
    }
    let hubs = hub_store::load(&root.join(hub_store::HUB_STORE_FILE)).ok()?;
    let entry = hubs.hubs.iter().find(|entry| entry.id == hub)?;
    let notice_from_computer = |notice: &str| {
        let mut answer = ask_notice(entry, notice, deadline)?;
        if let NoticeStatus::Found {
            server: Some(name), ..
        } = &mut answer.status
        {
            if let Ok(servers) =
                crate::server_store::load(&root.join(crate::server_store::STORE_FILE))
            {
                if let Some(row) = notice_server(&servers, entry, name) {
                    *name = servers.display_label(row, &hubs.hubs).text;
                }
            }
        }
        Some(answer)
    };
    if let Some((_, notice)) = command {
        let answer = notice_from_computer(notice.as_str())?;
        return command_alert(answer, &actions);
    }
    let (_, session, kind) = context.subject()?;
    let probe = crate::connect_to(entry).ok()?;
    let row = probe
        .sessions
        .iter()
        .find(|row| row.session.session_id == session.as_str())?;
    let mut fetched_chat_pages = std::collections::HashMap::new();
    let mut text = if kind == PushKind::Message {
        let said = message_said(&context, &actions, notice_from_computer);
        message_alert(&probe, row, &context, generic, said)?
    } else if let Some(alerted) = &context.chat_approval {
        let page = row
            .agent_chat
            .then(|| chat_page(entry, row, deadline))
            .flatten();
        let permission = page
            .as_ref()
            .filter(|page| page.provider_id == row.session.provider_id)
            .and_then(|page| chat_permission(page, alerted));
        let line = permission.and_then(chat_line);
        let category = match permission {
            Some(p) if line.is_some() && allows_once(p) => PUSH_WHOLE_CHAT_APPROVAL_CATEGORY,
            Some(_) => PUSH_CHAT_APPROVAL_CATEGORY,
            // Without a page we still know as much as the original alert.
            // The app checks the pending permission again at the press.
            None if row.agent_chat && page.is_none() => PUSH_CHAT_APPROVAL_CATEGORY,
            None => NO_ACTIONS,
        };
        if let Some(page) = page {
            fetched_chat_pages.insert(row.session.session_id.clone(), page);
        }
        let mut text = compose(&probe, row, None, generic, line)?;
        text.category = Some(category);
        text
    } else if kind == PushKind::Failure {
        let turn_failed = first_line(&actions.turn_failed)?;
        let body = first_line(&actions.delivery_unconfirmed)
            .filter(|_| {
                row.agent_chat
                    && context.approval.is_none()
                    && context.reply.is_none()
                    && chat_delivery_unconfirmed(entry, row, deadline)
            })
            .unwrap_or(turn_failed);
        let mut text = alert_saying(&probe, row, None, None, body)?;
        if context.approval.is_none() {
            text.matter = wait_matter(row, PushKind::Failure, None);
        }
        text
    } else {
        let mut chat_question_id = None;
        let detail = match kind {
            // An alert of a terminal's request or turn, whose agent moved to a
            // Chat meanwhile, is not about what stands in the Chat now.
            PushKind::Approval | PushKind::Input | PushKind::Done
                if row.agent_chat && context.approval.is_none() && context.reply.is_none() =>
            {
                let page = chat_page(entry, row, deadline);
                let detail = page.as_ref().and_then(|page| {
                    if kind == PushKind::Input && page.provider_id == row.session.provider_id {
                        if let [pending] = page.pending.as_slice() {
                            if matches!(pending.kind, AgentChatPendingKind::Question { .. }) {
                                chat_question_id = Some(pending.request_id.clone());
                            }
                        }
                    }
                    chat_detail(row, kind, page)
                });
                if let Some(page) = page {
                    fetched_chat_pages.insert(row.session.session_id.clone(), page);
                }
                detail
            }
            PushKind::Approval => approval_detail(row, context.approval.as_ref(), actions.more()),
            PushKind::Done if row.conversation && Instant::now() < deadline => {
                final_response(entry, row).as_deref().and_then(answer_line)
            }
            PushKind::Input => question_line(row),
            PushKind::Done | PushKind::Failure | PushKind::Message => None,
        };
        let mut text = compose(&probe, row, context.approval.as_ref(), generic, detail)?;
        if context.approval.is_none() {
            text.matter = wait_matter(row, kind, chat_question_id);
        }
        text
    };
    if !delivered.is_empty() {
        if let Some(snapshot) = ProbeSnapshot::from_probe(&probe) {
            let withdraw_deadline = (Instant::now() + WITHDRAWAL_BUDGET).min(deadline);
            text.withdraw = crate::alert_withdrawal::reconcile_hub_with_probe(
                entry,
                &snapshot,
                delivered,
                fetched_chat_pages,
                withdraw_deadline,
            );
        }
    }
    Some(text)
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn wait_matter(
    row: &HubProbeSession,
    kind: PushKind,
    chat_question_id: Option<String>,
) -> Option<AlertMatter> {
    let presentation = row.presentation.as_ref();
    let terminal_epoch = (!row.agent_chat)
        .then(|| non_empty(&row.session.terminal_epoch))
        .flatten();
    match kind {
        PushKind::Approval => Some(AlertMatter::Wait {
            wait: WaitKind::Approval,
            terminal_epoch,
            attention_id: presentation
                .and_then(|p| p.approval.as_ref())
                .map(|a| a.attention_id.clone()),
        }),
        PushKind::Input => {
            if presentation.is_some_and(|p| p.signed_out == Some(true)) {
                Some(AlertMatter::Wait {
                    wait: WaitKind::SignIn,
                    terminal_epoch,
                    attention_id: None,
                })
            } else {
                Some(AlertMatter::Wait {
                    wait: WaitKind::Input,
                    terminal_epoch,
                    attention_id: chat_question_id.or_else(|| {
                        presentation
                            .and_then(|p| p.question.as_ref())
                            .map(|q| q.attention_id.clone())
                    }),
                })
            }
        }
        PushKind::Failure => Some(AlertMatter::Wait {
            wait: WaitKind::Failure,
            terminal_epoch,
            attention_id: None,
        }),
        PushKind::Done | PushKind::Message => None,
    }
}

/// Read only the newest page, with what remains of the alert's time after
/// the catalog. Keep the deadline on the stream through the last byte.
fn chat_page(
    entry: &hub_store::HubEntry,
    row: &HubProbeSession,
    deadline: Instant,
) -> Option<AgentChatTimeline> {
    crate::alert_withdrawal::fetch_chat_page_within(
        entry,
        &row.box_id,
        &row.session.session_id,
        deadline,
    )
}

fn chat_detail(row: &HubProbeSession, kind: PushKind, page: &AgentChatTimeline) -> Option<String> {
    if page.provider_id != row.session.provider_id {
        return None;
    }
    // If the catalog already saw a different state, the timeline may
    // describe a later turn that finished between the two reads.
    let state = row
        .presentation
        .as_ref()
        .and_then(|p| p.display_state.as_deref());
    match (kind, state) {
        (PushKind::Done, None | Some("waiting" | "exited")) => chat_answer(page),
        (PushKind::Approval, None | Some("blocked")) | (PushKind::Input, None | Some("input")) => {
            chat_request(page, kind)
        }
        _ => None,
    }
}

/// Whether this Chat agent's newest turn end is one Dure closed because nobody
/// confirmed its message (#4894). If the catalog already saw a non-failure
/// state or a limit stop, the timeline is not read: it may describe another
/// turn or a limit refusal.
fn chat_delivery_unconfirmed(
    entry: &hub_store::HubEntry,
    row: &HubProbeSession,
    deadline: Instant,
) -> bool {
    let presentation = row.presentation.as_ref();
    if presentation.is_some_and(|p| p.at_limit == Some(true)) {
        return false;
    }
    let state = presentation.and_then(|p| p.display_state.as_deref());
    matches!(state, None | Some("error" | "exited" | "unknown"))
        && chat_page(entry, row, deadline).is_some_and(|page| {
            page.provider_id == row.session.provider_id && chat_turn_unconfirmed(&page)
        })
}

/// An older push names no Chat request. Only one current wait of the right
/// kind can speak for it. A request whole only beside a file list cannot
/// be shown on one line.
fn chat_request(page: &AgentChatTimeline, kind: PushKind) -> Option<String> {
    let [pending] = page.pending.as_slice() else {
        return None;
    };
    match &pending.kind {
        permission @ AgentChatPendingKind::Permission { .. } if kind == PushKind::Approval => {
            chat_line(permission)
        }
        AgentChatPendingKind::Question { questions } if kind == PushKind::Input => {
            first_line(&questions.first()?.question)
        }
        _ => None,
    }
}

/// Items that can follow a finished or failed turn without starting newer work.
fn is_trailing_chat_meta(item: &AgentChatItem) -> bool {
    matches!(
        item,
        AgentChatItem::ConversationSummary { .. }
            | AgentChatItem::SkippedHooks { .. }
            | AgentChatItem::CloudChanges { .. }
            | AgentChatItem::MessageDeleted { .. }
            | AgentChatItem::Status {
                state: AgentChatStatus::SessionExited,
                ..
            }
    )
}

/// A done alert has no turn id. Only a message that ends the page can be the
/// answer: anything after it, a tool row too, is newer work.
fn chat_answer(page: &AgentChatTimeline) -> Option<String> {
    if page.turn.is_some()
        || page.live_text.is_some()
        || page.latest_failure.is_some()
        || !page.queued.is_empty()
        || !page.pending.is_empty()
    {
        return None;
    }
    for item in page.items.iter().rev() {
        if is_trailing_chat_meta(item) {
            continue;
        }
        return match item {
            AgentChatItem::Message {
                role: AgentChatRole::Agent,
                text,
                notice: None,
                held: false,
                ..
            } => answer_line(text),
            _ => None,
        };
    }
    None
}

/// Whether the page's newest turn end is a failure Dure wrote because nobody
/// confirmed its message (#4894). Matches `turnFailureCause` and `failureCopy`
/// (`src/lib/agents/chat/turnFailureCause.ts`): only a standing `provider_error`
/// failure with no provider cause of its own and Dure's own unconfirmed-delivery
/// row for the same message.
fn chat_turn_unconfirmed(page: &AgentChatTimeline) -> bool {
    if page.turn.is_some()
        || page.live_text.is_some()
        || !page.queued.is_empty()
        || !page.pending.is_empty()
    {
        return false;
    }
    let Some(latest) = &page.latest_failure else {
        return false;
    };
    let Some((failed_at, prompt)) = page
        .items
        .iter()
        .enumerate()
        .rev()
        .find(|(_, item)| !is_trailing_chat_meta(item))
        .and_then(|(index, item)| match item {
            AgentChatItem::Status {
                sequence,
                state: AgentChatStatus::TurnFailed,
                reason,
                client_message_id: Some(prompt),
            } if !prompt.is_empty()
                && *sequence == latest.sequence
                && reason.as_deref() == Some("provider_error") =>
            {
                Some((index, prompt.as_str()))
            }
            _ => None,
        })
    else {
        return false;
    };
    let before = &page.items[..failed_at];
    !before
        .iter()
        .any(|item| is_provider_failure_cause(item, prompt))
        && before
            .iter()
            .any(|item| is_dure_unconfirmed_row(item, prompt))
}

fn is_provider_failure_cause(item: &AgentChatItem, prompt: &str) -> bool {
    match item {
        AgentChatItem::TurnFailureCause {
            client_message_id, ..
        } => client_message_id.as_deref() == Some(prompt),
        AgentChatItem::Error {
            code: Some(code),
            client_message_id,
            ..
        } if client_message_id.as_deref() == Some(prompt) => {
            matches!(
                code.as_str(),
                "provider_assistant_error"
                    | "codex_app_server_error"
                    | "usage_limit"
                    | "rate_limit"
                    | "authentication_failed"
                    | "context_window_exceeded"
                    | "provider_error"
                    | "runtime_replaced"
            ) || code.starts_with("cloud_")
        }
        _ => false,
    }
}

fn is_dure_unconfirmed_row(item: &AgentChatItem, prompt: &str) -> bool {
    match item {
        AgentChatItem::Error {
            code: Some(code),
            message,
            client_message_id: Some(id),
            ..
        } => {
            id == prompt
                && code == DELIVERY_UNCONFIRMED_CODE
                && message == DELIVERY_UNCONFIRMED_WORDS
        }
        // The message was deleted since, and the row reads so (#5097).
        AgentChatItem::MessageDeleted {
            client_message_id,
            unconfirmed: true,
            ..
        } => client_message_id == prompt,
        _ => false,
    }
}

/// Notices carry a name alone. Only a unique match within the sender's
/// grants can identify the row, whose name may have changed on this phone.
fn notice_server<'a>(
    servers: &'a crate::server_store::ServerDocument,
    sender: &hub_store::HubEntry,
    name: &str,
) -> Option<&'a crate::server_store::ServerEntry> {
    let mut matches = servers.servers.iter().filter(|row| {
        row.granted_by.contains(&sender.id)
            && (row.label == name
                || sender
                    .boxes
                    .iter()
                    .any(|b| b.box_id == row.computer_id() && b.box_label.as_deref() == Some(name))
                || sender
                    .direct_hosts
                    .iter()
                    .flatten()
                    .any(|host| host.id == row.computer_id() && host.name == name))
    });
    let row = matches.next()?;
    matches.next().is_none().then_some(row)
}

/// The notice `notice` as the computer that keeps it answers, asked by its
/// exact id over the pinned link before `deadline`. None for no answer in
/// time, or a computer that keeps no notices.
fn ask_notice(
    entry: &hub_store::HubEntry,
    notice: &str,
    deadline: Instant,
) -> Option<HubNoticeAnswer> {
    let relay = entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref());
    crate::hub_client::read_notice(relay, &entry.fingerprint, &entry.token, notice, deadline).ok()
}

/// The computer and the notice of a message that names no agent: a command
/// on a server sent it, and that computer relayed it (#1297).
fn command_notice(context: &PushAlertContext) -> Option<(&str, &PushId)> {
    if context.kind != Some(PushKind::Message) || context.session.is_some() {
        return None;
    }
    context.hub.as_deref().zip(context.notice.as_ref())
}

/// The alert of a message from a command on a server: the line that says so
/// and names the server, over the notice's words, with nothing to press and
/// no agent to open. None keeps the relay's sentence: the notice is gone, is
/// an agent's, names no server, has no words left to show, or the mirror has
/// no line to put the server's name in.
fn command_alert(answer: HubNoticeAnswer, actions: &AlertActions) -> Option<AlertText> {
    let NoticeStatus::Found {
        text,
        server: Some(server),
        key: None,
    } = answer.status
    else {
        return None;
    };
    let line = actions.server_command_title();
    if !line.contains(SERVER_SLOT) {
        return None;
    }
    Some(AlertText {
        title: line.replacen(SERVER_SLOT, &first_line(&server)?, 1),
        subtitle: None,
        body: notice_body(&text)?,
        category: None,
        reply: None,
        thread: None,
        matter: None,
        withdraw: Vec::new(),
    })
}

#[derive(Debug, PartialEq, Eq)]
struct MessageText {
    reply: Option<NoticeReply>,
    takes_reply: bool,
    group_title: Option<String>,
    subtitle: Option<String>,
    body: String,
    matter: Option<AlertMatter>,
}

/// The text of a message alert: the words of the notice it
/// names, as `ask` gets them by that exact id. None keeps the relay's sentence.
fn message_said(
    context: &PushAlertContext,
    actions: &AlertActions,
    ask: impl FnOnce(&str) -> Option<HubNoticeAnswer>,
) -> Option<MessageText> {
    let (notice, session) = context.notice.as_ref().zip(context.session.as_ref())?;
    let mut answer = ask(notice.as_str())?;
    let is_direct = matches!(answer.status, NoticeStatus::Found { server: None, .. });
    let takes_reply = answer.summary_count.is_none()
        && answer.limit_count.is_none()
        && answer.limit_facts.is_none()
        && context.approval.is_none()
        && context.reply.is_none();
    let reply = answer
        .reply
        .take()
        .filter(|_| takes_reply && is_answer_notice(notice.as_str()) && is_direct);
    let matter = if !is_direct || context.opens_work() {
        None
    } else if let Some(turn) = answer.turn.take().filter(|_| {
        is_answer_notice(notice.as_str())
            && answer.summary_count.is_none()
            && answer.limit_count.is_none()
            && answer.limit_facts.is_none()
    }) {
        Some(AlertMatter::Answer {
            terminal_epoch: turn.terminal_epoch,
            turns: turn.turns,
            agent_id: None,
        })
    } else if let Some((conversation, seq)) = context.message() {
        if answer.summary_count.is_some_and(|n| n > 1) {
            Some(AlertMatter::Summary {
                conversation: conversation.to_string(),
                seq,
            })
        } else {
            Some(AlertMatter::Kept {
                conversation: conversation.to_string(),
                seq,
            })
        }
    } else if answer.limit_count.is_none() {
        answer.limit_facts.as_ref().map(|facts| AlertMatter::Limit {
            waiting: facts.waiting.unwrap_or(0) > 0,
        })
    } else {
        None
    };
    let group_title = if context.opens_work() {
        split_group_title(&mut answer, actions)
    } else {
        None
    };
    // A group's sentences are said only under the title that counts it.
    if answer.limit_count.is_none() || group_title.is_some() {
        word_limit(&mut answer, actions);
    }
    let (subtitle, body) = shown_notice(answer, actions, session.as_str())?;
    Some(MessageText {
        reply,
        takes_reply,
        group_title,
        subtitle,
        body,
        matter,
    })
}

/// Move the first sentence into the title only when the computer's count
/// agrees with its exact words. Otherwise show the complete original text.
fn split_group_title(answer: &mut HubNoticeAnswer, actions: &AlertActions) -> Option<String> {
    let count = answer.limit_count?;
    let NoticeStatus::Found { text, .. } = &mut answer.status else {
        return None;
    };
    let rest = dure_hub_protocol::notice::group_detail(text, count)?;
    let title = actions
        .stopped_agents
        .replace("{count}", &count.to_string());
    if title == actions.stopped_agents {
        return None;
    }
    let title = first_line(&title)?;
    *text = rest.to_owned();
    Some(title)
}

/// Say a limit's facts in the phone's language and by its clock now, in place
/// of the computer's English text. Without facts, or without the sentences for
/// them, the text stays.
fn word_limit(answer: &mut HubNoticeAnswer, actions: &AlertActions) -> Option<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let said = actions.limit.as_ref()?.body(
        answer.limit_facts.as_ref()?,
        answer.limit_count.unwrap_or(1),
        i64::try_from(now.as_millis()).ok()?,
        wall_time,
    )?;
    if let NoticeStatus::Found { text, .. } = &mut answer.status {
        *text = said;
    }
    Some(())
}

/// The alert of a message: its words, or the relay's sentence. One that shows
/// its words takes a typed answer where the computer keeps the conversation.
fn message_alert(
    probe: &HubProbe,
    row: &HubProbeSession,
    context: &PushAlertContext,
    generic: String,
    mut said: Option<MessageText>,
) -> Option<AlertText> {
    if context.opens_work() {
        let words = said?;
        return match words.group_title {
            Some(title) => Some(AlertText {
                title,
                subtitle: words.subtitle,
                body: words.body,
                category: None,
                reply: None,
                thread: None,
                matter: None,
                withdraw: Vec::new(),
            }),
            None => alert_saying(probe, row, None, words.subtitle, words.body),
        };
    }
    let talk = context.message().filter(|_| probe.personal);
    let reply = said
        .as_mut()
        .and_then(|words| words.reply.take())
        .filter(|target| crate::push::takes_answer_reply(row, target));
    let matter = said.as_mut().and_then(|words| match words.matter.take()? {
        AlertMatter::Answer {
            terminal_epoch,
            turns,
            ..
        } => {
            let agent_id = row
                .presentation
                .as_ref()
                .and_then(|p| p.agent_id.clone())
                .or_else(|| row.agent_chat.then(|| row.session.session_id.clone()));
            Some(AlertMatter::Answer {
                terminal_epoch,
                turns,
                agent_id,
            })
        }
        kept @ (AlertMatter::Kept { .. } | AlertMatter::Summary { .. }) => {
            talk.is_some().then_some(kept)
        }
        other => Some(other),
    });
    let category = (reply.is_some()
        || (talk.is_some() && said.as_ref().is_some_and(|words| words.takes_reply)))
    .then_some(PUSH_REPLY_CATEGORY);
    let (subtitle, body) = said.map_or((None, generic), |words| (words.subtitle, words.body));
    Some(AlertText {
        category,
        reply,
        thread: talk.map(|(conversation, _)| conversation.to_string()),
        matter,
        ..alert_saying(probe, row, None, subtitle, body)?
    })
}

/// What an alert about the agent `session` says for a notice the computer
/// found: its words, and for one relayed from a server, the line `via` names
/// that server in, by the name the computer cleaned. None keeps the relay's
/// sentence: the notice is gone, is another agent's, has no words left to
/// show, or names a server the mirror cannot say.
fn shown_notice(
    answer: HubNoticeAnswer,
    actions: &AlertActions,
    session: &str,
) -> Option<(Option<String>, String)> {
    let NoticeStatus::Found { text, server, key } = answer.status else {
        return None;
    };
    // An alert cannot put one agent's words under another's name.
    if key.as_deref() != Some(session) {
        return None;
    }
    let summary = answer.summary_count.and_then(|n| actions.notice_summary(n));
    let body = notice_body(summary.as_deref().unwrap_or(&text))?;
    let via = actions.via();
    let subtitle = match server {
        None => None,
        // A relayed notice never reads as this computer's.
        Some(server) if via.contains(SERVER_SLOT) => {
            Some(via.replacen(SERVER_SLOT, &first_line(&server)?, 1))
        }
        Some(_) => return None,
    };
    Some((subtitle, body))
}

/// Where a line of the mirror takes the server's name.
const SERVER_SLOT: &str = "{server}";

/// The relay's text, which says what happened in the phone's language.
fn generic_body(payload: &[u8]) -> Option<String> {
    let payload: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let body = payload.get("aps")?.get("alert")?.get("body")?.as_str()?;
    Some(body.to_string())
}

/// The agent's name and project over the relay's text, and what it asks or
/// said when there is a `detail`. An alert about the approval `alerted` gets
/// the actions that text allows ([`category`]). An agent with neither a name
/// nor a project keeps the alert as it is.
fn compose(
    probe: &HubProbe,
    row: &HubProbeSession,
    alerted: Option<&PushApproval>,
    generic: String,
    detail: Option<String>,
) -> Option<AlertText> {
    let (subtitle, body) = match detail {
        Some(detail) => (Some(generic), detail),
        None => (None, generic),
    };
    alert_saying(probe, row, alerted, subtitle, body)
}

/// The alert under the agent's name and project, saying `body` under
/// `subtitle`.
fn alert_saying(
    probe: &HubProbe,
    row: &HubProbeSession,
    alerted: Option<&PushApproval>,
    subtitle: Option<String>,
    body: String,
) -> Option<AlertText> {
    let title = alert_title(probe, row)?;
    let category = alerted.map(|approval| category(row, approval, &body));
    Some(AlertText {
        title,
        subtitle,
        body,
        category,
        reply: None,
        thread: None,
        matter: None,
        withdraw: Vec::new(),
    })
}

/// The category whose actions an alert about the approval `alerted` gets when
/// it says `body`: Allow once only beside the whole request, and no actions
/// when the computer takes no answer now, because another approval is pending
/// or this one is answered in the terminal.
fn category(row: &HubProbeSession, alerted: &PushApproval, body: &str) -> &'static str {
    let takes_an_answer = row.approval_answer
        && alerted_request(row, alerted)
            .is_some_and(|asked| asked.offers("approve") && asked.offers("deny"));
    if !takes_an_answer {
        NO_ACTIONS
    } else if whole_request(row, alerted).as_deref() == Some(body) {
        PUSH_WHOLE_APPROVAL_CATEGORY
    } else {
        PUSH_APPROVAL_CATEGORY
    }
}

/// The tool and the first line of its input, for the approval the alert's
/// actions answer, and `more` under it when that is not the whole request. A
/// newer approval than the alerted one is not shown: the alert's actions
/// would not answer it.
fn approval_detail(
    row: &HubProbeSession,
    alerted: Option<&PushApproval>,
    more: &str,
) -> Option<String> {
    let request = match alerted {
        Some(alerted) => alerted_request(row, alerted)?,
        None => &row.presentation.as_ref()?.approval.as_ref()?.request,
    };
    let (line, whole) = request_line(request)?;
    Some(if whole || more.is_empty() {
        line
    } else {
        format!("{line}\n{more}")
    })
}

/// The first line of the question the computer last read the agent waiting on,
/// at most half a minute ago. The alert does not name the one that raised it,
/// and has no answer to give, so a late alert says the current one. None when it waits on no question, or its computer
/// does not carry it: the alert then keeps the relay's sentence.
fn question_line(row: &HubProbeSession) -> Option<String> {
    let question = row.presentation.as_ref()?.question.as_ref()?;
    first_line(&question.request.questions.first()?.question)
}

/// The agent's last answer, as home's finished card reads it: the
/// transcript's `final_response`, asked with `limit: 0` so the computer
/// sends no messages.
fn final_response(entry: &hub_store::HubEntry, row: &HubProbeSession) -> Option<String> {
    let mut stream = crate::hub_client::dial(entry).ok()?;
    let request = HubRequest::ConversationTranscriptV1 {
        box_id: row.box_id.clone(),
        workspace_id: row.session.workspace_id.clone(),
        session_id: row.session.session_id.clone(),
        limit: Some(0),
        after: None,
        person_views: Some(false),
    };
    crate::hub_conversation::transcript_on_stream(&mut stream, &entry.token, request)
        .ok()?
        .final_response
}

/// An answer's first line without the Markdown that only formats it: a
/// heading, quote or list marker, emphasis and code ticks. A code fence is
/// not a line of the answer.
fn answer_line(text: &str) -> Option<String> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .find_map(|line| {
            let mut line = line.trim_start();
            line = line.trim_start_matches('#').trim_start();
            line = line.trim_start_matches('>').trim_start();
            for marker in ["- ", "* ", "+ "] {
                line = line.strip_prefix(marker).unwrap_or(line);
            }
            if let Some((number, rest)) = line.split_once(". ") {
                if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
                    line = rest;
                }
            }
            first_line(&line.replace("**", "").replace("__", "").replace('`', ""))
        })
}

fn parse_wire_delivered(bytes: &[u8]) -> Option<Vec<DeliveredAlert>> {
    let items: Vec<serde_json::Value> = serde_json::from_slice(bytes).ok()?;
    Some(
        items
            .into_iter()
            .filter_map(|item| {
                serde_json::from_value::<WireDeliveredAlert>(item)
                    .ok()?
                    .into_delivered()
            })
            .collect(),
    )
}

/// The notification service extension's call (`NotificationService.m`), on a
/// background queue for each alert that arrives: the arriving alert's whole
/// JSON payload plus an optional JSON array of previously delivered remote
/// alerts in, its new text and settled alert identifiers out as a JSON
/// [`AlertText`] released with [`dure_alert_text_free`], or null to keep the
/// alert as delivered.
///
/// # Safety
/// `payload` is null or points to `length` readable bytes; `delivered` is null
/// or points to `delivered_length` readable bytes.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn dure_alert_content(
    payload: *const u8,
    length: usize,
    delivered: *const u8,
    delivered_length: usize,
) -> *mut std::ffi::c_char {
    if payload.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the caller passes `length` readable bytes at `payload`.
    let payload = unsafe { std::slice::from_raw_parts(payload, length) };
    let delivered_bytes = if delivered.is_null() || delivered_length == 0 {
        None
    } else {
        // SAFETY: the caller passes `delivered_length` readable bytes at `delivered`.
        Some(unsafe { std::slice::from_raw_parts(delivered, delivered_length) })
    };
    // Nothing unwinds into the extension: a panic keeps the alert as it is.
    std::panic::catch_unwind(|| {
        let existing = delivered_bytes
            .and_then(parse_wire_delivered)
            .unwrap_or_default();
        let text = read_with_delivered(payload, &existing, &crate::shared_config::shared_root()?)?;
        std::ffi::CString::new(serde_json::to_string(&text).ok()?).ok()
    })
    .ok()
    .flatten()
    .map_or(std::ptr::null_mut(), std::ffi::CString::into_raw)
}

/// Releases a text [`dure_alert_content`] returned.
///
/// # Safety
/// `text` is null or a pointer [`dure_alert_content`] returned, released once.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn dure_alert_text_free(text: *mut std::ffi::c_char) {
    if !text.is_null() {
        // SAFETY: `text` came from `CString::into_raw` in `dure_alert_content`.
        drop(unsafe { std::ffi::CString::from_raw(text) });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use dure_hub_protocol::agent_chat::{self, AgentChatRefusal, HubAgentChatTimelineResult};
    use dure_hub_protocol::catalog::{
        HubCatalog, HubCatalogEntry, SessionApproval, SessionApprovalRequest, SessionPresentation,
        HUB_CATALOG_VERSION,
    };
    use serde_json::{json, Value};

    fn entry(
        session: &str,
        name: Option<&str>,
        presentation: SessionPresentation,
    ) -> HubCatalogEntry {
        HubCatalogEntry {
            session_id: session.into(),
            session_name: Some("hmux-name".into()),
            display_title: name.map(str::to_string),
            presentation: Some(presentation),
            workspace_id: "workspace_0123456789abcdef".into(),
            session_class: "managed".into(),
            lifecycle: "ready".into(),
            provider_id: "claude".into(),
            runner_principal: "me".into(),
            runner_instance: "runner".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host".into(),
            terminal_epoch: "7".into(),
            capabilities: Vec::new(),
            launch_program: None,
            conversation: true,
            background_work: false,
            approval_answer: true,
            question_answer: true,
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
    }

    fn probe(entries: Vec<HubCatalogEntry>) -> HubProbe {
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: entries,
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
        crate::describe("hub-1", "Laptop", true, ack, &catalog)
    }

    fn pending(attention: &str, tool: &str, summary: Option<&str>) -> SessionPresentation {
        SessionPresentation {
            project_name: Some("dure".into()),
            approval: Some(SessionApproval {
                attention_id: attention.into(),
                request: SessionApprovalRequest {
                    tool_name: tool.into(),
                    summary: summary.map(str::to_string),
                    choices: vec!["approve".into(), "deny".into()],
                    dialog_name: Some("approve Bash: npm test".into()),
                    whole: true,
                },
            }),
            ..SessionPresentation::default()
        }
    }

    fn alerted(attention: &str) -> PushApproval {
        PushApproval {
            attention_id: attention.to_string().try_into().unwrap(),
            terminal_epoch: "7".to_string().try_into().unwrap(),
        }
    }

    #[test]
    fn an_approval_alert_names_the_agent_its_project_and_the_alerted_request() {
        let probe = probe(vec![entry(
            "managed_1",
            Some("Fix the login"),
            pending("attention-3", "Bash", Some("npm test\n  -- --watch=false")),
        )]);
        let row = &probe.sessions[0];
        let detail = approval_detail(row, Some(&alerted("attention-3")), "");
        assert_eq!(detail.as_deref(), Some("Bash: npm test"));
        assert_eq!(
            compose(
                &probe,
                row,
                None,
                "An agent is waiting for your approval.".into(),
                detail
            ),
            Some(AlertText {
                title: "Fix the login · dure".into(),
                subtitle: Some("An agent is waiting for your approval.".into()),
                body: "Bash: npm test".into(),
                category: None,
                reply: None,
                thread: None,
                matter: None,
                withdraw: Vec::new(),
            })
        );
        // A newer approval than the alerted one is not what its actions answer.
        assert_eq!(
            approval_detail(row, Some(&alerted("attention-4")), MORE),
            None
        );
        // Nor is one of the agent's next terminal, whose ids begin anew.
        let mut next = self::probe(vec![entry(
            "managed_1",
            None,
            pending("attention-3", "Bash", Some("npm run deploy")),
        )]);
        next.sessions[0].session.terminal_epoch = "8".into();
        let next = &next.sessions[0];
        assert_eq!(
            approval_detail(next, Some(&alerted("attention-3")), MORE),
            None
        );
        // An alert that offers no answer shows what the agent waits on.
        assert_eq!(
            approval_detail(row, None, "").as_deref(),
            Some("Bash: npm test")
        );
    }

    const MORE: &str = "There is more.";

    /// What an alert about `alerted` says of `presentation`'s approval, and
    /// the category that gives it its actions.
    fn said(
        presentation: SessionPresentation,
        alerted: &PushApproval,
        answers: bool,
    ) -> (String, &'static str) {
        let mut entry = entry("managed_1", Some("Fix the login"), presentation);
        entry.approval_answer = answers;
        let probe = probe(vec![entry]);
        let row = &probe.sessions[0];
        let detail = approval_detail(row, Some(alerted), MORE);
        let text = compose(&probe, row, Some(alerted), "x".into(), detail).unwrap();
        (text.body, text.category.unwrap())
    }

    #[test]
    fn an_approval_alert_offers_allow_once_only_with_the_whole_request() {
        let about = alerted("attention-3");
        assert_eq!(
            said(
                pending("attention-3", "Bash", Some("npm test")),
                &about,
                true
            ),
            ("Bash: npm test".into(), PUSH_WHOLE_APPROVAL_CATEGORY)
        );
        // More than one line: the first, that there is more, and Deny alone.
        assert_eq!(
            said(
                pending("attention-3", "Bash", Some("npm test\ncurl example.test")),
                &about,
                true
            ),
            (format!("Bash: npm test\n{MORE}"), PUSH_APPROVAL_CATEGORY)
        );
        // A tool whose input the computer did not say.
        assert_eq!(
            said(pending("attention-3", "Bash", None), &about, true),
            (format!("Bash\n{MORE}"), PUSH_APPROVAL_CATEGORY)
        );
        // An input the computer says is not all of it, such as a file's path.
        let mut path = pending("attention-3", "Write", Some("/tmp/a"));
        path.approval.as_mut().unwrap().request.whole = false;
        assert_eq!(
            said(path, &about, true),
            (format!("Write: /tmp/a\n{MORE}"), PUSH_APPROVAL_CATEGORY)
        );
    }

    /// The extension reads these names (`NotificationService.m`).
    #[test]
    fn the_extension_gets_the_category_only_when_the_text_decides_it() {
        let text = |category| AlertText {
            title: "Fix the login".into(),
            subtitle: None,
            body: "Bash: npm test".into(),
            category,
            reply: None,
            thread: None,
            matter: None,
            withdraw: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(text(Some(PUSH_WHOLE_APPROVAL_CATEGORY))).unwrap(),
            serde_json::json!({
                "title": "Fix the login", "body": "Bash: npm test",
                "category": "dure.request.whole",
            })
        );
        let none = serde_json::to_value(text(Some(NO_ACTIONS))).unwrap();
        assert_eq!(none["category"], "");
        assert_eq!(
            serde_json::to_value(text(None)).unwrap(),
            serde_json::json!({ "title": "Fix the login", "body": "Bash: npm test" })
        );
    }

    /// An alert has actions only for a request the computer takes an answer to
    /// now. One older than the request's dialog says nothing of it.
    #[test]
    fn an_alert_offers_only_an_answer_the_computer_takes() {
        let about = alerted("attention-3");
        let asks = |change: fn(&mut SessionApprovalRequest)| {
            let mut presentation = pending("attention-3", "Bash", Some("npm test"));
            change(&mut presentation.approval.as_mut().unwrap().request);
            presentation
        };
        // The request in the terminal alone, or offered with no way to refuse:
        // still said, with no action beside it.
        for change in [
            (|asked| asked.dialog_name = None) as fn(&mut SessionApprovalRequest),
            |asked| asked.choices.truncate(1),
            |asked| asked.choices.clear(),
        ] {
            assert_eq!(
                said(asks(change), &about, true),
                ("Bash: npm test".into(), NO_ACTIONS)
            );
        }
        // A computer that answers no approvals of this agent.
        assert_eq!(said(asks(|_| ()), &about, false).1, NO_ACTIONS);
        // Another approval than the alerted one, one of an earlier process of
        // the agent, or none: the service's own words.
        let earlier = PushApproval {
            terminal_epoch: "6".to_string().try_into().unwrap(),
            ..alerted("attention-3")
        };
        for (presentation, alerted) in [
            (asks(|_| ()), &alerted("attention-4")),
            (asks(|_| ()), &earlier),
            (SessionPresentation::default(), &about),
        ] {
            assert_eq!(said(presentation, alerted, true), ("x".into(), NO_ACTIONS));
        }
    }

    fn found(text: &str, server: Option<&str>) -> HubNoticeAnswer {
        HubNoticeAnswer::found(text.into(), server.map(str::to_string), "managed_1".into())
    }

    fn message_actions(via: &str) -> AlertActions {
        serde_json::from_value(serde_json::json!({
            "ownerCheck": false, "details": true, "approve": "Allow once", "deny": "Deny",
            "failed": "Failed", "reply": "Reply", "send": "Send", "placeholder": "Message",
            "replyFailed": "Failed", "via": via, "summaryOne": "작업에 새 메시지 1개",
            "summaryMany": "작업에 새 메시지 {count}개"
        }))
        .unwrap()
    }

    #[test]
    fn a_summary_uses_the_phones_language_and_checks_the_sender() {
        let actions = message_actions("");
        let mut answer = found("2 new messages in Work", None);
        answer.summary_count = Some(2);
        assert_eq!(shown_notice(answer.clone(), &actions, "other"), None);
        assert_eq!(
            shown_notice(answer, &actions, "managed_1"),
            Some((None, "작업에 새 메시지 2개".into()))
        );
    }

    /// A notice the computer found says its words under the agent's name, and
    /// one relayed from a server names it only in the fixed "via" line, never
    /// in the title (the leads' decisions on #1246).
    #[test]
    fn a_notice_says_its_words_and_a_relayed_one_names_its_server_beneath() {
        let via = "via {server}";
        let shown = |answer, via| shown_notice(answer, &message_actions(via), "managed_1");
        assert_eq!(
            shown(found("Tests pass.\n\nShip it?", None), via),
            Some((None, "Tests pass.\n\nShip it?".into()))
        );
        assert_eq!(
            shown(found("Tests pass.", Some("Build box")), via),
            Some((Some("via Build box".into()), "Tests pass.".into()))
        );
        assert_eq!(
            shown(found("Tests pass.", Some("빌드 서버")), "{server}에서"),
            Some((Some("빌드 서버에서".into()), "Tests pass.".into()))
        );
        // Gone, nothing left to show, a relayed one under a mirror that
        // cannot name its server, another agent's, or a computer that does
        // not say whose it is: the relay's sentence.
        let unnamed = HubNoticeAnswer {
            hub_notice_version: dure_hub_protocol::notice::HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            limit_facts: None,
            reply: None,
            turn: None,
            status: NoticeStatus::Found {
                text: "Tests pass.".into(),
                server: None,
                key: None,
            },
        };
        for (answer, via) in [
            (HubNoticeAnswer::gone(), via),
            (found("\u{200B}", None), via),
            (found("Tests pass.", Some("Build box")), ""),
            (
                HubNoticeAnswer::found("Tests pass.".into(), None, "managed_2".into()),
                via,
            ),
            (unnamed, via),
        ] {
            assert_eq!(shown(answer, via), None);
        }

        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            ..SessionPresentation::default()
        };
        let probe = probe(vec![entry(
            "managed_1",
            Some("Fix the login"),
            presentation,
        )]);
        let (subtitle, body) = shown(found("Tests pass.", Some("Build box")), via).unwrap();
        assert_eq!(
            alert_saying(&probe, &probe.sessions[0], None, subtitle, body),
            Some(AlertText {
                title: "Fix the login · dure".into(),
                subtitle: Some("via Build box".into()),
                body: "Tests pass.".into(),
                category: None,
                reply: None,
                thread: None,
                matter: None,
                withdraw: Vec::new(),
            })
        );
    }

    /// The mirror with `title` as the line that titles a message from a
    /// command on a server, or one from before that line.
    fn command_actions(title: Option<&str>) -> AlertActions {
        let mut mirror = serde_json::json!({
            "ownerCheck": false, "details": true, "approve": "Allow once", "deny": "Deny",
            "failed": "Failed", "reply": "Reply", "send": "Send", "placeholder": "Message",
            "replyFailed": "Failed", "via": "via {server}",
        });
        if let Some(title) = title {
            mirror["serverCommandTitle"] = title.into();
        }
        serde_json::from_value(mirror).unwrap()
    }

    /// A message from a command on a server is titled with the fixed line
    /// that says so and names the server, over its words, with no subtitle
    /// and nothing to press (the leads' decisions on #1297). Any miss keeps
    /// the relay's sentence: the words are never shown under the bare name,
    /// or under none.
    #[test]
    fn a_server_commands_message_is_titled_with_the_command_and_its_server() {
        let words = "Tests pass.\n\nShip it?";
        let said = || HubNoticeAnswer::from_server_command(words.into(), "build box".into());
        for (line, title) in [
            ("Command on {server}", "Command on build box"),
            ("{server}의 명령", "build box의 명령"),
        ] {
            assert_eq!(
                command_alert(said(), &command_actions(Some(line))),
                Some(AlertText {
                    title: title.into(),
                    subtitle: None,
                    body: words.into(),
                    category: None,
                    reply: None,
                    thread: None,
                    matter: None,
                    withdraw: Vec::new(),
                })
            );
        }
        // A mirror from before the line, an empty line, and a line with
        // nowhere to put the name.
        for line in [None, Some(""), Some("Command on a server")] {
            assert_eq!(
                command_alert(said(), &command_actions(line)),
                None,
                "{line:?}"
            );
        }
        // Gone, an agent's notice, one that names neither a sender nor a
        // server, and one with no words left to show.
        let unnamed = HubNoticeAnswer {
            hub_notice_version: dure_hub_protocol::notice::HUB_NOTICE_VERSION,
            summary_count: None,
            limit_count: None,
            limit_facts: None,
            reply: None,
            turn: None,
            status: NoticeStatus::Found {
                text: "Tests pass.".into(),
                server: None,
                key: None,
            },
        };
        let actions = command_actions(Some("Command on {server}"));
        for answer in [
            HubNoticeAnswer::gone(),
            found("Tests pass.", Some("build box")),
            unnamed,
            HubNoticeAnswer::from_server_command("\u{200B}".into(), "build box".into()),
        ] {
            assert_eq!(command_alert(answer, &actions), None);
        }
    }

    /// A message alert asks for exactly the notice it names, and keeps the
    /// relay's sentence when it names none or the computer does not answer.
    #[test]
    fn a_message_alert_asks_for_the_notice_it_names() {
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub certificate");
        let context = |notice: &str| {
            PushAlertContext::from_payload(
                format!(
                    r#"{{"aps":{{}},"dure":{{"session":"managed_1","kind":"message","hub":"{hub}"{notice}}}}}"#
                )
                .as_bytes(),
            )
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let ask = |id: &str| {
            asked.borrow_mut().push(id.to_string());
            Some(found("Tests pass.", None))
        };
        assert_eq!(
            message_said(&context(r#","notice":"n.7f3a""#), &message_actions(""), ask),
            Some(MessageText {
                reply: None,
                takes_reply: true,
                group_title: None,
                subtitle: None,
                body: "Tests pass.".into(),
                matter: None,
            })
        );
        assert_eq!(asked.borrow().as_slice(), ["n.7f3a".to_string()]);
        assert_eq!(
            message_said(&context(""), &message_actions(""), |_| {
                panic!("no notice to ask for")
            }),
            None
        );
        assert_eq!(
            message_said(
                &context(r#","notice":"n.7f3a""#),
                &message_actions(""),
                |_| None
            ),
            None
        );
    }

    #[test]
    fn answer_reply_requires_the_matching_direct_words_and_a_capable_row() {
        let id = "t.0123456789abcdef0123456789abcdef";
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub");
        for (chat, target) in [
            (false, json!({"terminalEpoch":"7"})),
            (true, json!({"interactionSessionId":"i-1"})),
        ] {
            let show = |kind, notice, changes: Value, capable: bool| {
                // An unchanged service sends only the ordinary message identifiers.
                let payload =
                    json!({"dure":{"session":"managed_1","hub":hub,"kind":kind,"notice":notice}});
                let context =
                    PushAlertContext::from_payload(&serde_json::to_vec(&payload).unwrap());
                let mut wire = json!({"hub_notice_version":1,"status":"found","key":"managed_1","text":"Done","reply":target});
                wire.as_object_mut()
                    .unwrap()
                    .extend(changes.as_object().unwrap().clone());
                let said = message_said(&context, &message_actions("via {server}"), |asked| {
                    assert_eq!(asked, notice);
                    serde_json::from_value(wire).ok()
                });
                let mut probe = probe(vec![entry(
                    "managed_1",
                    Some("Build"),
                    SessionPresentation::default(),
                )]);
                probe.sessions[0].agent_chat = chat && capable;
                probe.sessions[0].conversation = !chat && capable;
                let text = message_alert(
                    &probe,
                    &probe.sessions[0],
                    &context,
                    "Fixed sentence".into(),
                    said,
                );
                serde_json::to_value(text).unwrap()
            };
            for changes in [
                json!({"reply":null}),
                json!({"key":"other"}),
                json!({"status":"gone"}),
                json!({"server":"remote"}),
                json!({"summary_count":2}),
                json!({"limit_count":3}),
                json!({"reply":{"terminalEpoch":"bad id"}}),
                json!({"text":"  "}),
            ] {
                let text = show("message", id, changes, true);
                assert!(text["category"].is_null() && text["reply"].is_null());
            }
            for kind in ["done", "failure", "input", "approval"] {
                assert!(show(kind, id, json!({}), true)["category"].is_null());
            }
            for notice in ["n.1", "w.0123456789abcdef0123456789abcdef"] {
                assert!(show("message", notice, json!({}), true)["category"].is_null());
            }
            assert!(show("message", id, json!({}), false)["category"].is_null());
            let shown = show("message", id, json!({}), true);
            assert_eq!(shown["body"], "Done");
            assert_eq!(shown["category"], "dure.reply");
            assert_eq!(shown["reply"], target);
        }
    }

    #[test]
    fn answer_reply_on_an_old_service_push_needs_details_and_this_computers_words() {
        let id = "t.0123456789abcdef0123456789abcdef";
        for (catalog, key, target) in [
            (
                chat_catalog("waiting"),
                "agent-1",
                json!({"interactionSessionId":"session"}),
            ),
            (
                catalog_asking(Value::Null),
                "managed_1",
                json!({"terminalEpoch":"7"}),
            ),
        ] {
            for current in [false, true] {
                let mut notice =
                    json!({"hub_notice_version":1,"status":"found","text":"Tests pass.","key":key});
                if current {
                    notice["reply"] = target.clone();
                }
                let (relay, hub, served) = computer_storing(catalog.clone(), notice, 2);
                let payload = serde_json::to_vec(&json!({
                    "aps":{"alert":{"title":"Dure","body":"An agent sent you a message."},"mutable-content":1},
                    "dure":{"session":key,"kind":"message","notice":id,"hub":hub},
                })).unwrap();
                let root = tempfile::tempdir().unwrap();
                paired_with(root.path(), &relay, &hub, false);
                assert_eq!(read(&payload, root.path()), None);
                paired_with(root.path(), &relay, &hub, true);
                let shown = read(&payload, root.path()).unwrap();
                assert_eq!(shown.body, "Tests pass.");
                assert_eq!(shown.category, current.then_some(PUSH_REPLY_CATEGORY));
                assert_eq!(
                    serde_json::to_value(shown.reply).unwrap(),
                    if current { target.clone() } else { Value::Null }
                );
                assert_eq!(
                    served.join().unwrap(),
                    ["catalog".to_owned(), format!("notice {id}")]
                );
            }
        }
    }

    #[test]
    fn answer_reply_extension_keeps_the_original_on_expiry_and_strips_actions_without_previews() {
        let source = include_str!("../gen/apple/NotificationService/NotificationService.m");
        assert!(source.contains("[self finish:delivered]"));
        assert!(source.contains("BOOL answersRequest = [category hasSuffix:@\".request\"] || [category hasSuffix:@\".request.whole\"]"));
        assert!(source
            .contains("BOOL answersTurn = [text[@\"reply\"] isKindOfClass:[NSDictionary class]]"));
        assert!(source.contains("!previews && (answersRequest || answersTurn) ? @\"\" : category"));
        assert!(source.contains("content.userInfo =") && source.contains("info[@\"answerReply\"]"));
    }

    /// A message kept in a conversation joins that conversation's alerts, and
    /// takes a typed answer once its words are shown, where the computer still
    /// keeps it. Any other message is an alert of its own, with no action.
    #[test]
    fn a_kept_messages_alert_takes_an_answer_beside_its_words() {
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub certificate");
        let alert = |personal: bool, notice: &str, said: Option<&str>| {
            let presentation = SessionPresentation::default();
            let mut probe = probe(vec![entry(
                "managed_1",
                Some("Fix the login"),
                presentation,
            )]);
            probe.personal = personal;
            let payload = format!(
                r#"{{"aps":{{}},"dure":{{"session":"managed_1","kind":"message","hub":"{hub}","notice":"{notice}"}}}}"#
            );
            let context = PushAlertContext::from_payload(payload.as_bytes());
            let generic = "An agent sent you a message.".to_string();
            let said = said.map(|words| MessageText {
                reply: None,
                takes_reply: true,
                group_title: None,
                subtitle: None,
                body: words.to_string(),
                matter: None,
            });
            let text = message_alert(&probe, &probe.sessions[0], &context, generic, said).unwrap();
            assert_eq!(text.title, "Fix the login");
            (text.body, text.category, text.thread)
        };
        let (words, generic) = ("A or B?", "An agent sent you a message.");
        let thread = || Some("cnv-0b".to_string());
        for (personal, notice, said, shown) in [
            (
                true,
                "cnv-0b:7",
                Some(words),
                (words, Some("dure.reply"), thread()),
            ),
            (true, "cnv-0b:7", None, (generic, None, thread())),
            (true, "n.7f3a", Some(words), (words, None, None)),
            (false, "cnv-0b:7", Some(words), (words, None, None)),
        ] {
            let (body, category, thread) = alert(personal, notice, said);
            assert_eq!(
                (body.as_str(), category, thread),
                shown,
                "{notice} {personal}"
            );
        }
    }

    /// A secret card keeps its place and answers Gone on the notice read.
    /// An ordinary message in the same conversation still takes a reply.
    #[test]
    fn secret_alert_opens_the_conversation_without_offering_reply() {
        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            ..SessionPresentation::default()
        };
        let mut probe = probe(vec![entry(
            "managed_1",
            Some("Fix the login"),
            presentation,
        )]);
        probe.personal = true;
        let generic = "An agent sent you a message.";
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub");
        let payload = serde_json::to_vec(&serde_json::json!({
            "aps": { "alert": { "title": "Dure", "body": generic }, "mutable-content": 1 },
            "dure": { "session": "managed_1", "kind": "message", "notice": "cnv-0b:7", "hub": hub },
        }))
        .unwrap();
        let context = PushAlertContext::from_payload(&payload);
        for (answer, body, category, matter) in [
            (HubNoticeAnswer::gone(), generic, None, None),
            (
                found("A or B?", None),
                "A or B?",
                Some(PUSH_REPLY_CATEGORY),
                Some(AlertMatter::Kept {
                    conversation: "cnv-0b".into(),
                    seq: 7,
                }),
            ),
        ] {
            let said = message_said(&context, &message_actions(""), |id| {
                assert_eq!(id, "cnv-0b:7");
                let frame = dure_hub_protocol::notice::encode(&answer).unwrap();
                Some(dure_hub_protocol::notice::read(&mut frame.as_slice()).unwrap())
            });
            let sentence = generic_body(&payload).unwrap();
            assert_eq!(
                message_alert(&probe, &probe.sessions[0], &context, sentence, said),
                Some(AlertText {
                    title: "Fix the login · dure".into(),
                    subtitle: None,
                    body: body.into(),
                    category,
                    reply: None,
                    thread: Some("cnv-0b".into()),
                    matter,
                    withdraw: Vec::new(),
                })
            );
        }
        crate::push::tests::assert_opens_conversation(&payload, &hub, "cnv-0b");
    }

    #[test]
    fn without_a_detail_the_alert_keeps_its_text_under_the_agents_name() {
        let presentation = SessionPresentation::default();
        let probe = probe(vec![
            entry("managed_1", Some("Fix the login"), presentation.clone()),
            entry("managed_2", None, presentation),
        ]);
        let text = compose(
            &probe,
            &probe.sessions[0],
            None,
            "An agent finished its turn.".into(),
            None,
        );
        assert_eq!(
            text,
            Some(AlertText {
                title: "Fix the login".into(),
                subtitle: None,
                body: "An agent finished its turn.".into(),
                category: None,
                reply: None,
                thread: None,
                matter: None,
                withdraw: Vec::new(),
            })
        );
        assert_eq!(approval_detail(&probe.sessions[0], None, MORE), None);
        // No desktop title: the agent's Hmux name, as home lists it.
        assert_eq!(
            compose(&probe, &probe.sessions[1], None, "x".into(), None).map(|text| text.title),
            Some("hmux-name".into())
        );
    }

    #[test]
    fn an_answer_line_drops_the_markdown_that_only_formats_it() {
        for (answer, line) in [
            (
                "## **Done.** All tests pass.\n\nDetails…",
                "Done. All tests pass.",
            ),
            ("```rust\nfn main() {}\n```", "fn main() {}"),
            ("> Note\n", "Note"),
            ("- Fixed `login`\n- Added tests", "Fixed login"),
            ("1. Ran the suite", "Ran the suite"),
            ("2026. A year", "A year"),
        ] {
            assert_eq!(answer_line(answer).as_deref(), Some(line), "{answer}");
        }
        assert_eq!(answer_line("```\n```"), None);
    }

    #[test]
    fn the_relays_text_is_the_alert_body_and_an_older_relay_has_no_subject() {
        let payload = br#"{"aps":{"alert":{"title":"Dure","body":"An agent finished its turn."}},"dure":{"session":"managed_1"}}"#;
        assert_eq!(
            generic_body(payload).as_deref(),
            Some("An agent finished its turn.")
        );
        let root = tempfile::tempdir().unwrap();
        assert_eq!(read(payload, root.path()), None);
    }

    #[test]
    fn alerts_stay_generic_until_the_screen_allows_details() {
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub");
        let payload = format!(
            r#"{{"aps":{{"alert":{{"title":"Dure","body":"x"}}}},"dure":{{"session":"managed_1","kind":"done","hub":"{hub}"}}}}"#
        );
        let root = tempfile::tempdir().unwrap();
        // Never mirrored, then mirrored off: no computer is asked, as no
        // paired computer is stored.
        assert_eq!(read(payload.as_bytes(), root.path()), None);
        let mirror = |details: bool| {
            serde_json::json!({
                "ownerCheck": false, "details": details, "approve": "Allow once",
                "deny": "Deny", "failed": "f", "reply": "Reply", "send": "Send",
                "placeholder": "p", "replyFailed": "r",
            })
        };
        for details in [false, true] {
            std::fs::write(
                AlertActions::path_in(root.path()),
                serde_json::to_vec(&mirror(details)).unwrap(),
            )
            .unwrap();
            assert!(AlertActions::load(&AlertActions::path_in(root.path()))
                .is_some_and(|actions| actions.details() == details));
            // On, but this computer is not paired: still the relay's text.
            assert_eq!(read(payload.as_bytes(), root.path()), None);
        }
    }

    /// Every file under `root`, with its bytes.
    fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        files.sort();
        files
    }

    /// A computer behind a relay on one port, for an alert's `connections`:
    /// the session list that names the agent, then a message's notice. Its
    /// thread returns what each connection asked.
    fn computer_behind_a_relay(
        catalog: serde_json::Value,
        notice: HubNoticeAnswer,
        connections: usize,
    ) -> (String, String, std::thread::JoinHandle<Vec<String>>) {
        computer_storing(catalog, serde_json::to_value(notice).unwrap(), connections)
    }

    /// The same, answering `notice` as that computer's version stored it.
    fn computer_storing(
        catalog: Value,
        notice: Value,
        connections: usize,
    ) -> (String, String, std::thread::JoinHandle<Vec<String>>) {
        serve(catalog, connections, move |request| match request {
            HubRequest::NoticeV1 { notice: id } => (
                format!("notice {id}"),
                dure_hub_protocol::frame::encode(
                    &notice,
                    dure_hub_protocol::notice::MAX_NOTICE_ANSWER_BYTES,
                )
                .unwrap(),
            ),
            _ => ("other".into(), Vec::new()),
        })
    }

    pub(crate) fn serve(
        catalog: Value,
        connections: usize,
        answer: impl Fn(HubRequest) -> (String, Vec<u8>) + Send + 'static,
    ) -> (String, String, std::thread::JoinHandle<Vec<String>>) {
        use dure_hub_protocol::{frame, hello, relay};
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use std::io::Write as _;
        let certified = rcgen::generate_simple_self_signed(vec!["hub.invalid".into()]).unwrap();
        let der = CertificateDer::from(certified.cert.der().to_vec());
        let fingerprint = dure_hub_protocol::fingerprint::of_der(&der);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            certified.signing_key.serialize_der(),
        ));
        let config = std::sync::Arc::new(
            rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap(),
        );
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay_endpoint = listener.local_addr().unwrap().to_string();
        let served = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..connections {
                let (mut stream, _) = listener.accept().unwrap();
                let _: relay::RelayHello =
                    frame::read(&mut stream, relay::MAX_RELAY_FRAME_BYTES).unwrap();
                let paired =
                    frame::encode(&relay::RelayAnswer::Paired, relay::MAX_RELAY_FRAME_BYTES);
                stream.write_all(&paired.unwrap()).unwrap();
                let connection = rustls::ServerConnection::new(std::sync::Arc::clone(&config));
                let mut tls = rustls::StreamOwned::new(connection.unwrap(), stream);
                let greeting = hello::read_hello(&mut tls).unwrap();
                tls.write_all(&hello::encode_ack("device-1", "phone").unwrap())
                    .unwrap();
                match greeting.request {
                    HubRequest::Catalog => {
                        asked.push("catalog".to_string());
                        let list = frame::encode(&catalog, frame::MAX_CATALOG_BYTES);
                        tls.write_all(&list.unwrap()).unwrap();
                        tls.flush().unwrap();
                    }
                    request => {
                        let (name, bytes) = answer(request);
                        asked.push(name);
                        if let Err(error) = tls.write_all(&bytes).and_then(|()| tls.flush()) {
                            assert!(
                                matches!(
                                    error.kind(),
                                    std::io::ErrorKind::BrokenPipe
                                        | std::io::ErrorKind::ConnectionReset
                                        | std::io::ErrorKind::ConnectionAborted
                                ),
                                "unexpected mock write error: {error}"
                            );
                        }
                    }
                }
            }
            asked
        });
        (relay_endpoint, fingerprint, served)
    }

    /// The phone's configuration in `root`, paired with the computer behind
    /// `relay_endpoint`, whose alerts say what an agent asks or said where
    /// `details` are on.
    fn paired_with(root: &Path, relay_endpoint: &str, fingerprint: &str, details: bool) {
        std::fs::write(
            root.join(hub_store::HUB_STORE_FILE),
            serde_json::to_vec(&serde_json::json!({
                "version": hub_store::HUB_STORE_VERSION,
                "hubs": [{
                    "id": fingerprint,
                    "box_label": "Laptop",
                    "endpoint": "127.0.0.1:1",
                    "fingerprint": fingerprint,
                    "token": "device-token",
                    "relay_endpoint": relay_endpoint,
                    "server_id": "server-1",
                }],
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            AlertActions::path_in(root),
            serde_json::to_vec(&serde_json::json!({
                "ownerCheck": false,
                "details": details,
                "approve": "Allow once",
                "deny": "Deny",
                "failed": "Dure could not answer that approval.",
                "reply": "Reply",
                "send": "Send",
                "placeholder": "Message the agent",
                "replyFailed": "Dure could not send that reply.",
                "via": "via {server}",
                "serverCommandTitle": "Command on {server}",
            }))
            .unwrap(),
        )
        .unwrap();
    }

    fn timeline(mut page: Value) -> Vec<u8> {
        page["provider_id"] = "codex".into();
        page["latest"] = 9.into();
        let result = HubAgentChatTimelineResult::timeline(serde_json::from_value(page).unwrap());
        agent_chat::encode_timeline(&result).unwrap()
    }

    fn chat_alert(kind: &str, answer: Vec<u8>, expected: Option<&str>) {
        check_chat(kind, answer, expected, Duration::ZERO, None);
    }

    fn chat_catalog(state: &str) -> Value {
        json!({
            "hub_catalog_version": HUB_CATALOG_VERSION, "sessions": [], "unreachable": [],
            "chat_sessions": [{
                "agent_id": "agent-1", "provider_id": "codex", "display_title": "Fix the login",
                "box_id": "this-laptop", "box_label": "Laptop",
                "presentation": { "projectName": "dure", "displayState": state },
            }],
        })
    }

    fn check_chat(
        kind: &str,
        answer: Vec<u8>,
        expected: Option<&str>,
        delay: Duration,
        catalog_state: Option<&str>,
    ) {
        let (state, generic) = match kind {
            "approval" => ("blocked", "An agent is waiting for your approval."),
            "input" => ("input", ANSWER_WANTED),
            "done" => ("waiting", "An agent finished its turn."),
            _ => unreachable!(),
        };
        let catalog = chat_catalog(catalog_state.unwrap_or(state));
        let (send, asked) = std::sync::mpsc::channel();
        let (relay, hub, served) = serve(catalog, 2, move |request| {
            send.send(request).unwrap();
            std::thread::sleep(delay);
            ("timeline".into(), answer.clone())
        });
        let payload = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": generic }, "mutable-content": 1 },
            "dure": { "session": "agent-1", "kind": kind, "hub": hub },
        }))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, false);
        assert_eq!(read(&payload, root.path()), None);
        paired_with(root.path(), &relay, &hub, true);
        let before = snapshot(root.path());
        let started = Instant::now();
        let text = if delay.is_zero() {
            read(&payload, root.path())
        } else {
            read_before(&payload, root.path(), started + Duration::from_secs(3))
        }
        .expect("a named Chat agent");
        if !delay.is_zero() {
            assert!(started.elapsed() < delay, "waited for a late answer");
        }
        assert_eq!(text.title, "Fix the login · dure");
        assert_eq!((text.category, text.thread), (None, None));
        assert_eq!(text.body, expected.unwrap_or(generic));
        assert_eq!(text.subtitle.as_deref(), expected.map(|_| generic));
        assert_eq!(snapshot(root.path()), before);
        let HubRequest::AgentChatTimelineV1 {
            box_id,
            agent_id,
            before: None,
            limit: Some(1..=8),
            person_views: Some(false),
        } = asked.try_recv().expect("one bounded timeline read")
        else {
            panic!("expected the newest page of the Chat timeline");
        };
        assert_eq!(
            (box_id.as_str(), agent_id.as_str()),
            ("this-laptop", "agent-1")
        );
        assert_eq!(served.join().unwrap(), ["catalog", "timeline"]);
    }

    fn permission(mut fields: Value) -> Vec<u8> {
        fields["kind"] = "permission".into();
        fields["request_id"] = "ask-1".into();
        timeline(json!({ "pending": [fields] }))
    }

    #[test]
    fn chat_approval_actions_follow_only_the_named_permission() {
        let ask = json!({"request_id":"ask-1","kind":"permission","summary":"ls","whole":true});
        let other = json!({"request_id":"ask-2","kind":"permission","summary":"pwd","whole":true});
        let deny = "dure.chat.request";
        let whole = "dure.chat.request.whole";
        for (session, pending, category, body) in [
            ("chat-1", json!([ask]), whole, "ls"),
            ("chat-1", json!([other, ask]), whole, "ls"),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"permission","summary":"edit","whole":true,
                "files":[{"path":"src/login.ts","change":"update"}]}]),
                deny,
                "edit",
            ),
            ("chat-2", json!([ask]), "", "generic"),
            ("chat-1", json!([other]), "", "generic"),
            ("chat-1", json!([]), "", "generic"),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"permission","whole":false}]),
                deny,
                "generic",
            ),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"permission","summary":"ls","whole":true,"allow_scope":"turn"}]),
                deny,
                "ls",
            ),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"permission","whole_with_files":true}]),
                deny,
                "generic",
            ),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"question","questions":[]}]),
                "",
                "generic",
            ),
            (
                "chat-1",
                json!([{"request_id":"ask-1","kind":"reconnect","connector":"test","url":"https://example.org"}]),
                "",
                "generic",
            ),
        ] {
            let page = timeline(json!({"interaction_session_id":session,"pending":pending}));
            let (relay, hub, served) = serve(chat_catalog("blocked"), 2, move |_| {
                ("timeline".into(), page.clone())
            });
            let payload = serde_json::to_vec(&json!({
                "aps":{"alert":{"body":"generic"},"category":deny},
                "dure":{"session":"agent-1","kind":"approval","hub":hub,
                    "chatApproval":{"interactionSessionId":"chat-1","requestId":"ask-1"}}
            }))
            .unwrap();
            let root = tempfile::tempdir().unwrap();
            paired_with(root.path(), &relay, &hub, true);
            let text = read(&payload, root.path()).unwrap();
            assert_eq!(
                (text.category, text.body.as_str()),
                (Some(category), body),
                "{pending}"
            );
            assert_eq!(served.join().unwrap(), ["catalog", "timeline"]);
        }
    }

    #[test]
    fn an_unreadable_chat_page_keeps_deny_after_the_catalog() {
        let changed = timeline(json!({"interaction_session_id":"chat-1", "pending":[
            {"request_id":"ask-1","kind":"permission","summary":"ls","whole":true}
        ]}));
        for (page, category) in [(Vec::new(), "dure.chat.request"), (changed, "")] {
            let mut catalog = chat_catalog("blocked");
            catalog["chat_sessions"][0]["provider_id"] = json!("claude");
            let (relay, hub, served) =
                serve(catalog, 2, move |_| ("timeline".into(), page.clone()));
            let payload = serde_json::to_vec(&json!({
                "aps":{"alert":{"body":"generic"},"category":"dure.chat.request"},
                "dure":{"session":"agent-1","kind":"approval","hub":hub,
                    "chatApproval":{"interactionSessionId":"chat-1","requestId":"ask-1"}}
            }))
            .unwrap();
            let root = tempfile::tempdir().unwrap();
            paired_with(root.path(), &relay, &hub, true);
            let text = read(&payload, root.path()).unwrap();
            assert_eq!(text.category, Some(category));
            assert_eq!(text.body, "generic");
            assert_eq!(served.join().unwrap(), ["catalog", "timeline"]);
        }
    }

    #[test]
    fn chat_approval_uses_the_tool_then_its_display_name() {
        for (tool, shown) in [("Bash", "Bash: npm test"), ("", "Run: npm test")] {
            let request = permission(json!({
                "tool_name": tool, "display_name": "Run", "summary": "npm test", "whole": true,
            }));
            chat_alert("approval", request, Some(shown));
        }
    }

    #[test]
    fn chat_command_without_a_tool_name_shows_the_command() {
        chat_alert(
            "approval",
            permission(json!({
                "summary": "cargo test", "whole": true,
            })),
            Some("cargo test"),
        );
    }

    #[test]
    fn chat_file_request_shows_the_whole_summary_only() {
        let request = permission(json!({
            "tool_name": "Edit", "summary": "src/login.ts", "whole": true,
            "files": [{ "path": "src/login.ts", "change": "update" }],
        }));
        chat_alert("approval", request, Some("Edit: src/login.ts"));
        let outside = permission(json!({
            "summary": "[]", "whole_with_files": true,
            "files": [{ "path": "/outside", "change": "add", "outside_workspace": true }],
        }));
        chat_alert("approval", outside, None);
    }

    #[test]
    fn chat_incomplete_or_changed_request_keeps_the_sentence() {
        for fields in [
            json!({"tool_name": "Write", "summary": "file", "whole": false}),
            json!({"tool_name": "Bash", "summary": "ls"}),
            json!({"tool_name": "Bash", "whole": true}),
            json!({"summary": "ls\nwhoami", "whole": true}),
            json!({"summary": "ls\u{200b} -l", "whole": true}),
            json!({"summary": "x".repeat(281), "whole": true}),
        ] {
            chat_alert("approval", permission(fields), None);
        }
    }

    #[test]
    fn chat_question_says_its_first_line_only_for_input() {
        let page = timeline(json!({"pending": [{
            "request_id": "ask-2", "kind": "question",
            "questions": [{"id": "db", "question": "Which\u{200b} database?\nPick one."}],
        }]}));
        chat_alert("input", page.clone(), Some("Which database?"));
        chat_alert("approval", page, None);
    }

    /// The agent moved from its terminal to a Chat before the alert was read.
    /// The Chat isn't even asked: what stands there is something else.
    #[test]
    fn chat_never_speaks_for_a_terminal_request_or_turn() {
        for (kind, state, field, value) in [
            (
                "approval",
                "blocked",
                "approval",
                json!({ "terminalEpoch": "7", "attentionId": "attention-3" }),
            ),
            ("done", "waiting", "reply", json!({ "terminalEpoch": "7" })),
        ] {
            let (relay, hub, served) =
                serve(chat_catalog(state), 1, |_| ("other".into(), Vec::new()));
            let mut payload = json!({
                "aps": { "alert": { "title": "Dure", "body": "Generic." }, "mutable-content": 1 },
                "dure": { "session": "agent-1", "kind": kind, "hub": hub },
            });
            payload["dure"][field] = value;
            let context = PushAlertContext::from_payload(&serde_json::to_vec(&payload).unwrap());
            assert!(context.approval.is_some() || context.reply.is_some());
            let root = tempfile::tempdir().unwrap();
            paired_with(root.path(), &relay, &hub, true);
            let text = read(&serde_json::to_vec(&payload).unwrap(), root.path()).unwrap();
            assert_eq!((text.body.as_str(), text.subtitle), ("Generic.", None));
            assert_eq!(served.join().unwrap(), ["catalog"]);
        }
    }

    #[test]
    fn chat_answered_request_keeps_the_sentence() {
        let page = timeline(json!({"pending": [], "turn": {"turn_id": "turn-1"}}));
        chat_alert("approval", page.clone(), None);
        chat_alert("input", page, None);
    }

    #[test]
    fn chat_does_not_guess_between_pending_approvals() {
        let page = timeline(json!({"pending": [
            {"request_id": "one", "kind": "permission", "summary": "ls", "whole": true},
            {"request_id": "two", "kind": "permission", "summary": "pwd", "whole": true},
        ]}));
        chat_alert("approval", page, None);
    }

    #[test]
    fn chat_does_not_show_a_request_the_card_cannot_recognize() {
        let request = permission(json!({"summary": "pwd", "whole": true, "allow_scope": "week"}));
        chat_alert("approval", request, None);
    }

    fn finished(text: &str) -> Value {
        json!({"items": [
            {"sequence": 1, "kind": "message", "role": "agent", "text": "An older answer"},
            {"sequence": 3, "kind": "message", "role": "user", "text": "Fix the login"},
            {"sequence": 6, "kind": "message", "role": "agent", "text": "Working on it"},
            {"sequence": 8, "kind": "message", "role": "agent", "text": text},
        ]})
    }

    #[test]
    fn chat_finished_turn_says_the_last_answer() {
        chat_alert("done", timeline(finished("Fixed.")), Some("Fixed."));
    }

    /// A message its sender deleted crosses without its words (#5097). The
    /// turn it opened ended without an answer, and the one before it is not
    /// that turn's.
    #[test]
    fn chat_turn_a_deleted_message_opened_says_no_earlier_answer() {
        let page = timeline(json!({"items": [
            {"sequence": 1, "kind": "message", "role": "agent", "text": "An older answer"},
            {"sequence": 3, "kind": "message", "role": "user", "text": "", "client_message_id": "m-1"},
        ]}));
        chat_alert("done", page, None);
    }

    #[test]
    fn chat_answer_stands_before_a_row_that_says_a_message_was_deleted() {
        let mut page = finished("Fixed the login");
        page["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind": "message_deleted", "sequence": 9, "client_message_id": "m-1"}));
        chat_alert("done", timeline(page), Some("Fixed the login"));
    }

    #[test]
    fn chat_finished_answer_survives_a_summary_or_session_exit() {
        let page = timeline(json!({"items": [
            {"sequence": 5, "kind": "message", "role": "agent", "text": "Fixed."},
            {"sequence": 6, "kind": "conversation_summary", "text": "History"},
            {"sequence": 7, "kind": "status", "state": "session_exited"},
        ]}));
        chat_alert("done", page, Some("Fixed."));
    }

    #[test]
    fn chat_answer_drops_markdown_controls_and_following_lines() {
        let page = finished("\n## **Fi\u{202e}xed** \u{0007}the \t `login`\nDetails");
        chat_alert("done", timeline(page), Some("Fixed the login"));
    }

    #[test]
    fn chat_answer_stands_before_where_a_cloud_agent_left_its_changes() {
        let mut page = finished("Fixed the login");
        page["items"].as_array_mut().unwrap().push(
            json!({"kind": "cloud_changes", "sequence": 9, "place": "waiting", "branch": "a"}),
        );
        chat_alert("done", timeline(page), Some("Fixed the login"));
    }

    #[test]
    fn chat_long_answer_is_clipped_at_the_alert_limit() {
        let page = finished(&"é".repeat(300));
        chat_alert(
            "done",
            timeline(page),
            Some(&format!("{}…", "é".repeat(279))),
        );
    }

    #[test]
    fn chat_empty_answer_never_reaches_back_to_an_earlier_message() {
        chat_alert("done", timeline(finished("\n \u{200b}")), None);
    }

    #[test]
    fn chat_newer_work_never_shows_the_previous_answer() {
        for (field, value) in [
            ("turn", json!({"turn_id": "newer"})),
            ("live_text", json!("Still typing")),
            ("queued", json!([{"preview": "Next"}])),
            (
                "pending",
                json!([{"request_id": "new", "kind": "permission"}]),
            ),
            ("latest_failure", json!({"sequence": 9})),
        ] {
            let mut page = finished("Old.");
            page[field] = value;
            chat_alert("done", timeline(page), None);
        }
        for mut item in [
            json!({"kind": "message", "role": "user", "text": "Newer"}),
            json!({"kind": "tool", "name": "Read", "state": "running"}),
            json!({"kind": "status", "state": "turn_failed"}),
            json!({"kind": "status", "state": "turn_canceled"}),
            json!({"kind": "error", "message": "Do not show"}),
        ] {
            let mut page = finished("Old.");
            item["sequence"] = 9.into();
            page["items"].as_array_mut().unwrap().push(item);
            chat_alert("done", timeline(page), None);
        }
    }

    #[test]
    fn chat_done_is_stale_if_the_catalog_already_saw_another_turn_running() {
        // The new turn finished between the two reads. Its answer is not
        // the one the alert was about.
        check_chat(
            "done",
            timeline(finished("New answer")),
            None,
            Duration::ZERO,
            Some("working"),
        );
    }

    #[test]
    fn chat_refusal_keeps_the_sentence_even_with_a_timeline() {
        let mut refused =
            HubAgentChatTimelineResult::refused(AgentChatRefusal::Rejected, "Private");
        refused.timeline = agent_chat::read_timeline(&mut timeline(finished("Private")).as_slice())
            .unwrap()
            .timeline;
        chat_alert("done", agent_chat::encode_timeline(&refused).unwrap(), None);
    }

    #[test]
    fn chat_older_computer_closing_after_the_ack_keeps_the_sentence() {
        chat_alert("done", Vec::new(), None);
    }

    #[test]
    fn chat_silent_computer_does_not_get_a_second_budget() {
        check_chat("done", Vec::new(), None, Duration::from_secs(6), None);
    }

    #[test]
    fn chat_details_off_leaves_the_connection_for_when_enabled() {
        chat_alert("done", timeline(finished("Private.")), Some("Private."));
    }

    fn unconfirmed_page() -> Value {
        json!({
            "items": [
                {"sequence": 4, "kind": "message", "role": "user", "text": "Fix the login", "client_message_id": "m-1"},
                {
                    "sequence": 5,
                    "kind": "error",
                    "code": "agent_conversation_turn_unconfirmed",
                    "message": "Message delivery could not be confirmed. Check the conversation before sending again.",
                    "client_message_id": "m-1",
                },
                {"sequence": 6, "kind": "status", "state": "turn_failed", "reason": "provider_error", "client_message_id": "m-1"},
            ],
            "latest_failure": {"sequence": 6, "user_input": "Fix the login"},
        })
    }

    fn write_failure_copy(root: &Path, turn_failed: &str, delivery_unconfirmed: &str) {
        let path = AlertActions::path_in(root);
        let mut actions = AlertActions::load(&path).unwrap();
        actions.turn_failed = turn_failed.into();
        actions.delivery_unconfirmed = delivery_unconfirmed.into();
        std::fs::write(path, serde_json::to_vec(&actions).unwrap()).unwrap();
    }

    fn check_chat_failure(
        answer: Vec<u8>,
        expected: &str,
        delay: Duration,
        catalog_state: Option<&str>,
        copy: (&str, &str, &str),
    ) {
        let (generic, turn_failed, delivery_unconfirmed) = copy;
        let mut catalog = chat_catalog(catalog_state.unwrap_or("error"));
        if catalog_state.is_none() {
            catalog["chat_sessions"][0]["presentation"]
                .as_object_mut()
                .unwrap()
                .remove("displayState");
        }
        let (send, asked) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (relay, hub, served) = serve(catalog, 2, move |request| {
            send.send(request).unwrap();
            if !delay.is_zero() {
                let _ = release_rx.recv_timeout(delay);
            }
            ("timeline".into(), answer.clone())
        });
        let payload = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": generic }, "mutable-content": 1 },
            "dure": { "session": "agent-1", "kind": "failure", "hub": hub },
        }))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, false);
        write_failure_copy(root.path(), turn_failed, delivery_unconfirmed);
        assert_eq!(read(&payload, root.path()), None);
        paired_with(root.path(), &relay, &hub, true);
        write_failure_copy(root.path(), turn_failed, delivery_unconfirmed);
        let before = snapshot(root.path());
        let started = Instant::now();
        let text = if delay.is_zero() {
            read(&payload, root.path())
        } else {
            read_before(&payload, root.path(), started + Duration::from_secs(3))
        }
        .expect("a named Chat agent");
        if !delay.is_zero() {
            assert!(started.elapsed() < delay, "waited for a late answer");
        }
        drop(release_tx);
        assert_eq!(text.title, "Fix the login · dure");
        assert_eq!(text.body, expected);
        assert_eq!(
            (text.subtitle, text.category, text.thread),
            (None, None, None)
        );
        assert_eq!(snapshot(root.path()), before);
        let HubRequest::AgentChatTimelineV1 {
            box_id,
            agent_id,
            before: None,
            limit: Some(1..=8),
            person_views: Some(false),
        } = asked.try_recv().expect("one bounded timeline read")
        else {
            panic!("expected the newest page of the Chat timeline");
        };
        assert_eq!(
            (box_id.as_str(), agent_id.as_str()),
            ("this-laptop", "agent-1")
        );
        assert_eq!(served.join().unwrap(), ["catalog", "timeline"]);
    }

    fn assert_failure_without_timeline(
        catalog: Value,
        session: &str,
        extra_dure: Option<(&str, Value)>,
        delivery_unconfirmed: &str,
        label: &str,
    ) {
        let (relay, hub, served) = serve(catalog, 1, |_| ("other".into(), Vec::new()));
        let mut payload = json!({
            "aps": { "alert": { "title": "Dure", "body": "An agent's turn failed." }, "mutable-content": 1 },
            "dure": { "session": session, "kind": "failure", "hub": hub },
        });
        if let Some((field, value)) = extra_dure {
            payload["dure"][field] = value;
        }
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, true);
        write_failure_copy(root.path(), "Turn failed", delivery_unconfirmed);
        let text = read(&serde_json::to_vec(&payload).unwrap(), root.path()).unwrap();
        assert_eq!(text.title, "Fix the login · dure", "{label}");
        assert_eq!(text.body, "Turn failed", "{label}");
        assert_eq!(
            (text.subtitle, text.category, text.thread),
            (None, None, None),
            "{label}"
        );
        assert_eq!(served.join().unwrap(), ["catalog"], "{label}");
    }

    #[test]
    fn chat_unconfirmed_delivery_says_so_in_english_and_korean() {
        let en = (
            "An agent's turn failed.",
            "Turn failed",
            "Delivery not confirmed",
        );
        for (generic, turn_failed, unconfirmed) in [
            en,
            (
                "에이전트의 작업이 실패했습니다.",
                "응답 실패",
                "전달 확인 안 됨",
            ),
        ] {
            check_chat_failure(
                timeline(unconfirmed_page()),
                unconfirmed,
                Duration::ZERO,
                Some("error"),
                (generic, turn_failed, unconfirmed),
            );
        }
        // Catalogs with absent or unobserved ("unknown") displayState still
        // check the timeline.
        for state in [None, Some("unknown")] {
            check_chat_failure(
                timeline(unconfirmed_page()),
                "Delivery not confirmed",
                Duration::ZERO,
                state,
                en,
            );
        }
        // Non-cause errors before the end and trailing meta after the end do
        // not hide an unconfirmed start.
        let mut with_meta = unconfirmed_page();
        let items = with_meta["items"].as_array_mut().unwrap();
        items[2]["sequence"] = 8.into();
        items.insert(
            2,
            json!({"sequence": 6, "kind": "error", "code": "approval_closed", "message": "Closed", "client_message_id": "m-1"}),
        );
        items.insert(
            3,
            json!({"sequence": 7, "kind": "error", "message": "Note", "client_message_id": "m-1"}),
        );
        items.extend([
            json!({"sequence": 9, "kind": "conversation_summary", "text": "History"}),
            json!({"sequence": 10, "kind": "skipped_hooks", "count": 0}),
            json!({"sequence": 11, "kind": "cloud_changes", "place": "waiting", "branch": "a"}),
            json!({"sequence": 12, "kind": "status", "state": "session_exited"}),
        ]);
        with_meta["latest_failure"]["sequence"] = 8.into();
        check_chat_failure(
            timeline(with_meta),
            "Delivery not confirmed",
            Duration::ZERO,
            Some("exited"),
            en,
        );
        // The message was deleted since (#5097): its rows read so, and the
        // turn still failed because nobody confirmed it.
        let mut deleted = unconfirmed_page();
        let items = deleted["items"].as_array_mut().unwrap();
        items[0]["text"] = "".into();
        items[1] = json!({"sequence": 5, "kind": "message_deleted", "client_message_id": "m-1", "unconfirmed": true});
        items.push(json!({"sequence": 7, "kind": "message_deleted", "client_message_id": "m-1"}));
        check_chat_failure(
            timeline(deleted),
            "Delivery not confirmed",
            Duration::ZERO,
            Some("error"),
            en,
        );
    }

    #[test]
    fn chat_real_failures_and_cloud_words_keep_turn_failed() {
        let en = (
            "An agent's turn failed.",
            "Turn failed",
            "Delivery not confirmed",
        );
        // Real provider_error without an unconfirmed row.
        let plain_failure = json!({
            "items": [
                {"sequence": 4, "kind": "message", "role": "user", "text": "Fix the login", "client_message_id": "m-1"},
                {"sequence": 6, "kind": "status", "state": "turn_failed", "reason": "provider_error", "client_message_id": "m-1"},
            ],
            "latest_failure": {"sequence": 6},
        });
        // Another reason (e.g. usage limit) or no reason, even with an unconfirmed row.
        let mut usage_limit = unconfirmed_page();
        usage_limit["items"][2]["reason"] = "usage_limit".into();
        let mut no_reason = unconfirmed_page();
        no_reason["items"][2]
            .as_object_mut()
            .unwrap()
            .remove("reason");
        // Provider failure cause alongside the unconfirmed row.
        let with_extra_before_end = |extra: Value| {
            let mut page = unconfirmed_page();
            let items = page["items"].as_array_mut().unwrap();
            items[2]["sequence"] = 7.into();
            items.insert(2, extra);
            page["latest_failure"]["sequence"] = 7.into();
            page
        };
        let with_cause = with_extra_before_end(json!({
            "sequence": 6, "kind": "turn_failure_cause", "client_message_id": "m-1",
            "error": "server_error", "status": 500,
        }));
        let with_provider_error = with_extra_before_end(json!({
            "sequence": 6, "kind": "error", "code": "provider_assistant_error",
            "message": "Overloaded", "client_message_id": "m-1",
        }));
        let with_codex_error = with_extra_before_end(json!({
            "sequence": 6, "kind": "error", "code": "codex_app_server_error",
            "message": "Overloaded", "client_message_id": "m-1",
        }));
        let with_reason_error = with_extra_before_end(json!({
            "sequence": 6, "kind": "error", "code": "provider_error",
            "message": "Failed", "client_message_id": "m-1",
        }));
        let with_cloud_error = with_extra_before_end(json!({
            "sequence": 6, "kind": "error", "code": "cloud_turn_failed",
            "message": "Cloud failed", "client_message_id": "m-1",
        }));
        // Unconfirmed row for a different message.
        let mut other_message = unconfirmed_page();
        other_message["items"][1]["client_message_id"] = "m-0".into();
        // Missing or empty message id on the unconfirmed row or turn end.
        let mut no_id_on_error = unconfirmed_page();
        no_id_on_error["items"][1]
            .as_object_mut()
            .unwrap()
            .remove("client_message_id");
        let mut no_id_on_status = unconfirmed_page();
        no_id_on_status["items"][2]
            .as_object_mut()
            .unwrap()
            .remove("client_message_id");
        let mut empty_id = unconfirmed_page();
        empty_id["items"][1]["client_message_id"] = "".into();
        empty_id["items"][2]["client_message_id"] = "".into();
        // Cloud's own words on the same code.
        let mut codex_cloud = unconfirmed_page();
        codex_cloud["items"][1]["message"] = "Codex Cloud did not confirm the turn.".into();
        let mut claude_cloud = unconfirmed_page();
        claude_cloud["items"][1]["message"] =
            "Claude did not confirm delivery. Check Claude before sending again.".into();
        for page in [
            plain_failure,
            usage_limit,
            no_reason,
            with_cause,
            with_provider_error,
            with_codex_error,
            with_reason_error,
            with_cloud_error,
            other_message,
            no_id_on_error,
            no_id_on_status,
            empty_id,
            codex_cloud,
            claude_cloud,
        ] {
            check_chat_failure(
                timeline(page),
                "Turn failed",
                Duration::ZERO,
                Some("error"),
                en,
            );
        }
        // Refusal (even carrying a timeline), silent close, and wrong provider.
        let mut refused =
            HubAgentChatTimelineResult::refused(AgentChatRefusal::Rejected, "Private");
        refused.timeline = agent_chat::read_timeline(&mut timeline(unconfirmed_page()).as_slice())
            .unwrap()
            .timeline;
        let mut wrong_provider =
            agent_chat::read_timeline(&mut timeline(unconfirmed_page()).as_slice()).unwrap();
        wrong_provider.timeline.as_mut().unwrap().provider_id = "claude".into();
        for answer in [
            agent_chat::encode_timeline(&refused).unwrap(),
            Vec::new(),
            agent_chat::encode_timeline(&wrong_provider).unwrap(),
        ] {
            check_chat_failure(answer, "Turn failed", Duration::ZERO, Some("error"), en);
        }
    }

    #[test]
    fn chat_unconfirmed_delivery_must_be_the_newest_turn_end() {
        let en = (
            "An agent's turn failed.",
            "Turn failed",
            "Delivery not confirmed",
        );
        for (field, value) in [
            ("turn", json!({"turn_id": "newer"})),
            ("live_text", json!("Still typing")),
            ("queued", json!([{"preview": "Next"}])),
            (
                "pending",
                json!([{"request_id": "new", "kind": "permission"}]),
            ),
            ("latest_failure", Value::Null),
            ("latest_failure", json!({"sequence": 9})),
        ] {
            let mut page = unconfirmed_page();
            page[field] = value;
            check_chat_failure(
                timeline(page),
                "Turn failed",
                Duration::ZERO,
                Some("error"),
                en,
            );
        }
        for mut item in [
            json!({"kind": "message", "role": "user", "text": "Newer"}),
            json!({"kind": "message", "role": "agent", "text": "Done."}),
            json!({"kind": "tool", "name": "Read", "state": "running"}),
            json!({"kind": "status", "state": "turn_canceled"}),
            json!({"kind": "status", "state": "session_failed"}),
            json!({"kind": "error", "message": "Later error"}),
        ] {
            let mut page = unconfirmed_page();
            item["sequence"] = 7.into();
            page["items"].as_array_mut().unwrap().push(item);
            check_chat_failure(
                timeline(page),
                "Turn failed",
                Duration::ZERO,
                Some("error"),
                en,
            );
        }
        // Catalog already saw a non-failure state or a limit stop: keep "Turn
        // failed" without reading the timeline.
        for state in ["working", "waiting", "blocked", "input", "connecting"] {
            assert_failure_without_timeline(chat_catalog(state), "agent-1", None, en.2, state);
        }
        let mut at_limit = chat_catalog("error");
        at_limit["chat_sessions"][0]["presentation"]["atLimit"] = true.into();
        assert_failure_without_timeline(at_limit, "agent-1", None, en.2, "atLimit");
    }

    #[test]
    fn chat_failure_keeps_turn_failed_when_computer_answers_too_late() {
        check_chat_failure(
            timeline(unconfirmed_page()),
            "Turn failed",
            Duration::from_secs(6),
            Some("error"),
            (
                "An agent's turn failed.",
                "Turn failed",
                "Delivery not confirmed",
            ),
        );
    }

    #[test]
    fn chat_failure_without_delivery_unconfirmed_copy_or_on_terminal_keeps_turn_failed() {
        // Older mirror with turnFailed but without deliveryUnconfirmed.
        assert_failure_without_timeline(chat_catalog("error"), "agent-1", None, "", "older mirror");
        // Terminal agent with both strings in the mirror: timeline is never asked.
        assert_failure_without_timeline(
            catalog_asking(Value::Null),
            "managed_1",
            None,
            "Delivery not confirmed",
            "terminal",
        );
        // Chat agent carrying a terminal approval or reply field: timeline is never asked.
        for (field, value) in [
            (
                "approval",
                json!({ "terminalEpoch": "7", "attentionId": "attention-3" }),
            ),
            ("reply", json!({ "terminalEpoch": "7" })),
        ] {
            assert_failure_without_timeline(
                chat_catalog("error"),
                "agent-1",
                Some((field, value)),
                "Delivery not confirmed",
                field,
            );
        }
    }

    #[test]
    fn provider_failure_cause_recognizes_every_failure_code_and_rejects_others() {
        for code in [
            "provider_assistant_error",
            "codex_app_server_error",
            "usage_limit",
            "rate_limit",
            "authentication_failed",
            "context_window_exceeded",
            "provider_error",
            "runtime_replaced",
            "cloud_any",
        ] {
            let row = AgentChatItem::Error {
                sequence: 1,
                message: "x".into(),
                code: Some(code.into()),
                client_message_id: Some("m-1".into()),
            };
            assert!(is_provider_failure_cause(&row, "m-1"), "{code}");
            assert!(!is_provider_failure_cause(&row, "m-2"), "{code}");
        }
        for code in [
            None,
            Some("approval_closed"),
            Some(DELIVERY_UNCONFIRMED_CODE),
        ] {
            let row = AgentChatItem::Error {
                sequence: 1,
                message: "x".into(),
                code: code.map(str::to_owned),
                client_message_id: Some("m-1".into()),
            };
            assert!(!is_provider_failure_cause(&row, "m-1"), "{code:?}");
        }
    }

    #[test]
    fn an_alert_finds_a_phone_rename_by_the_computers_name_for_the_box() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("servers.json");
        let mut hub: hub_store::HubEntry = serde_json::from_value(json!({
            "id":"one", "box_label":"Laptop", "endpoint":"example:1", "fingerprint":"one"
        }))
        .unwrap();
        let entry = serde_json::from_value(json!({
            "id":"build", "label":"Mine", "label_given":true, "host":"example", "port":22,
            "username":"dev", "paired":true, "granted_by":["one"]
        }))
        .unwrap();
        let servers = crate::server_store::adopt(&path, vec![entry]).unwrap();
        let boxed = dure_hub_protocol::catalog::HubBox {
            box_id: "build".into(),
            box_label: Some("Build box".into()),
            account: dure_hub_protocol::offer::HostMachine {
                user: "dev".into(),
                host_key_fingerprints: vec![],
            },
        };
        hub.boxes.push(boxed);
        assert_eq!(
            notice_server(&servers, &hub, "Build box").unwrap().label,
            "Mine"
        );
        assert!(notice_server(&servers, &hub, "Unknown").is_none());
    }

    #[test]
    fn a_relayed_command_names_the_computer_that_granted_this_build() {
        let answer = HubNoticeAnswer::from_server_command("Ready".into(), "build".into());
        let (endpoint, hub, served) = computer_behind_a_relay(serde_json::Value::Null, answer, 1);
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &endpoint, &hub, true);
        for computer in ["other", &hub] {
            let row = serde_json::from_value(json!({
                "id":"build","label":"build","host":"example","port":22,
                "username":computer,"paired":true,"granted_by":[computer]
            }))
            .unwrap();
            crate::server_store::adopt(&root.path().join("servers.json"), vec![row]).unwrap();
        }
        let payload = serde_json::to_vec(&json!({
            "aps":{"alert":{"title":"Dure","body":"A command sent you a message."},"mutable-content":1},
            "dure":{"kind":"message","hub":hub,"notice":"n.7f3a"}
        })).unwrap();
        assert_eq!(
            read(&payload, root.path()).unwrap().title,
            "Command on build · Laptop"
        );
        assert_eq!(served.join().unwrap(), ["notice n.7f3a"]);
    }

    /// The alert of a message from a command on a server asks its computer
    /// for that notice alone: nothing lists a command, so no session list is
    /// read. With details off the computer is not asked at all.
    #[test]
    fn a_server_commands_alert_asks_its_computer_for_the_notice_alone() {
        let payload = |hub: &str| {
            serde_json::to_vec(&serde_json::json!({
                "aps": {
                    "alert": { "title": "Dure", "body": "A command sent you a message." },
                    "mutable-content": 1,
                },
                "dure": { "kind": "message", "hub": hub, "notice": "n.7f3a" },
            }))
            .unwrap()
        };
        let relayed =
            HubNoticeAnswer::from_server_command("Tests pass.".into(), "build box".into());
        for (answer, shown) in [(relayed, true), (HubNoticeAnswer::gone(), false)] {
            let (relay_endpoint, fingerprint, served) =
                computer_behind_a_relay(serde_json::Value::Null, answer, 1);
            let root = tempfile::tempdir().unwrap();
            paired_with(root.path(), &relay_endpoint, &fingerprint, true);
            assert_eq!(
                read(&payload(&fingerprint), root.path()),
                shown.then(|| AlertText {
                    title: "Command on build box".into(),
                    subtitle: None,
                    body: "Tests pass.".into(),
                    category: None,
                    reply: None,
                    thread: None,
                    matter: None,
                    withdraw: Vec::new(),
                })
            );
            assert_eq!(served.join().unwrap(), ["notice n.7f3a".to_string()]);
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let relay_endpoint = listener.local_addr().unwrap().to_string();
        let fingerprint = dure_hub_protocol::fingerprint::of_der(b"hub");
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay_endpoint, &fingerprint, false);
        assert_eq!(read(&payload(&fingerprint), root.path()), None);
        assert!(listener.accept().is_err(), "the computer was asked");
    }

    /// The list of a computer whose one agent waits on `question`, as it is on
    /// the wire.
    fn catalog_asking(question: serde_json::Value) -> serde_json::Value {
        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            display_state: Some("input".into()),
            ..SessionPresentation::default()
        };
        let mut row =
            serde_json::to_value(entry("managed_1", Some("Fix the login"), presentation)).unwrap();
        row["presentation"]["question"] = question;
        serde_json::json!({
            "hub_catalog_version": HUB_CATALOG_VERSION,
            "sessions": [row],
            "unreachable": [],
        })
    }

    /// What the alert that an agent waits for an answer says, from a computer
    /// whose list is `catalog`.
    fn input_alert(catalog: serde_json::Value) -> (Option<String>, String) {
        let (relay_endpoint, fingerprint, served) =
            computer_behind_a_relay(catalog, HubNoticeAnswer::gone(), 1);
        let payload = serde_json::to_vec(&serde_json::json!({
            "aps": { "alert": { "title": "Dure", "body": ANSWER_WANTED }, "mutable-content": 1 },
            "dure": { "session": "managed_1", "kind": "input", "hub": fingerprint },
        }))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        // With details off the computer is not asked: its one connection is
        // still there for the read that follows.
        paired_with(root.path(), &relay_endpoint, &fingerprint, false);
        assert_eq!(read(&payload, root.path()), None);
        paired_with(root.path(), &relay_endpoint, &fingerprint, true);
        let text = read(&payload, root.path()).expect("the list was read");
        assert_eq!(served.join().unwrap(), ["catalog".to_string()]);
        assert_eq!(text.title, "Fix the login · dure");
        assert_eq!((text.category, text.thread), (None, None));
        (text.subtitle, text.body)
    }

    #[test]
    fn a_failure_names_the_agent_without_buttons_only_when_details_are_available() {
        for (generic, body) in [
            ("An agent's turn failed.", "Turn failed"),
            ("에이전트의 작업이 실패했습니다.", "작업 실패"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (relay, hub, served) = computer_behind_a_relay(
                catalog_asking(serde_json::Value::Null),
                HubNoticeAnswer::gone(),
                2,
            );
            let payload = serde_json::to_vec(&serde_json::json!({
                "aps": { "alert": { "title": "Dure", "body": generic }, "mutable-content": 1 },
                "dure": { "session": "managed_1", "kind": "failure", "hub": hub },
            }))
            .unwrap();
            let read_alert = || read(&payload, root.path());
            paired_with(root.path(), &relay, &hub, false);
            assert_eq!(read_alert(), None);
            paired_with(root.path(), &relay, &hub, true);
            assert_eq!(read_alert(), None, "older mirror");
            let path = AlertActions::path_in(root.path());
            let mut actions = AlertActions::load(&path).unwrap();
            actions.turn_failed = body.into();
            std::fs::write(path, serde_json::to_vec(&actions).unwrap()).unwrap();
            let text = read_alert().unwrap();
            assert_eq!(text.title, "Fix the login · dure");
            assert_eq!(text.body, body);
            assert_eq!(
                (text.subtitle, text.category, text.thread),
                (None, None, None)
            );
            assert_eq!(served.join().unwrap(), ["catalog", "catalog"]);
            assert_eq!(read_alert(), None, "computer unavailable");
        }
    }

    const ANSWER_WANTED: &str = "An agent is waiting for your answer.";

    /// The alert of a question says its first line, under the sentence that
    /// says the agent waits for an answer (#2011).
    #[test]
    fn a_question_alert_says_the_first_line_of_the_question() {
        let options = serde_json::json!([{ "label": "PostgreSQL" }, { "label": "SQLite" }]);
        let question = serde_json::json!({
            "attentionId": "attention-4",
            "request": { "questions": [
                { "question": "Which database?\nFor the image.", "options": options },
                { "question": "Deploy now?", "options": options },
            ] },
        });
        assert_eq!(
            input_alert(catalog_asking(question)),
            (Some(ANSWER_WANTED.into()), "Which database?".into())
        );
    }

    /// An agent that waits on no question now, one whose question is over the
    /// Host's bounds and one of a wrong type: the list still loads, and the
    /// alert names the agent over today's sentence.
    #[test]
    fn a_question_alert_without_a_readable_question_keeps_its_sentence() {
        let asking = |text: String| {
            serde_json::json!({
                "attentionId": "attention-4",
                "request": { "questions": [{ "question": text, "options": [{ "label": "Yes" }] }] },
            })
        };
        for question in [
            serde_json::Value::Null,
            asking("Which? ".repeat(1_500)),
            serde_json::json!({ "attentionId": 4, "request": "Which database?" }),
        ] {
            assert_eq!(
                input_alert(catalog_asking(question)),
                (None, ANSWER_WANTED.into())
            );
        }
    }

    /// Whether to trust a folder is asked in the app. No alert says the folder,
    /// the provider or the account, with details on, or off, where
    /// [`input_alert`] has it say nothing of its own (#3460).
    #[test]
    fn a_folder_question_is_in_no_alert() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/folder-question-v1.json"
        ))
        .unwrap();
        let mut catalog = catalog_asking(serde_json::Value::Null);
        catalog["folder_questions"] = vector["catalog"]["folder_questions"].clone();
        catalog["folder_answer"] = true.into();
        assert_eq!(input_alert(catalog), (None, ANSWER_WANTED.into()));
    }

    #[test]
    fn a_limits_alert_says_its_facts_in_the_phones_language_or_the_text() {
        let detail = "Studio is at its weekly limit for Fable. It resets in 4 days. ";
        let one = format!("It stopped. {detail}It goes on when the limit resets.");
        let two = format!("2 agents stopped. {detail}They go on when it resets.");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let ahead = now + 4 * 86_400_000;
        let facts = |window: &str, resets_at_ms: i64, waiting: u16| {
            json!({
                "account": "Studio", "window": window, "scope": { "name": "Fable" },
                "resets_at_ms": resets_at_ms, "waiting": waiting,
            })
        };
        let worded = |facts: &Value, count| {
            let facts = serde_json::from_value(facts.clone()).unwrap();
            let copy = crate::limit_alert::tests::copy("ko");
            let body = copy.body(&facts, count, now, crate::limit_alert::wall_time);
            body.unwrap()
        };
        let (weekly, weekly_two) = (facts("weekly", ahead, 1), facts("weekly", ahead, 2));
        assert!(
            worded(&weekly, 1).starts_with("작업이 멈췄습니다. Studio 계정이 Fable의 주간 한도에")
        );
        let agent = "Fix the login · dure";
        let group = "에이전트 2개가 멈췄습니다";
        let rest = two.strip_prefix("2 agents stopped. ").unwrap();
        let phone = Some("ko");
        // The answer as the computer stored it, what the phone's mirror has,
        // and the alert: `None` for a mirror from before the sentences.
        for (why, text, count, facts, mirror, title, body) in [
            (
                "one",
                &one,
                None,
                Some(weekly.clone()),
                phone,
                agent,
                worded(&weekly, 1),
            ),
            (
                "a group",
                &two,
                Some(2),
                Some(weekly_two.clone()),
                phone,
                group,
                worded(&weekly_two, 2),
            ),
            (
                "read after the reset",
                &one,
                None,
                Some(facts("weekly", now - 1, 1)),
                phone,
                agent,
                "작업이 멈췄습니다.".into(),
            ),
            (
                "an older computer",
                &one,
                None,
                None,
                phone,
                agent,
                one.clone(),
            ),
            (
                "an older computer's group",
                &two,
                Some(2),
                None,
                phone,
                group,
                rest.into(),
            ),
            (
                "an unknown limit",
                &one,
                None,
                Some(facts("monthly", ahead, 1)),
                phone,
                agent,
                one.clone(),
            ),
            (
                "an unknown limit of a group",
                &two,
                Some(2),
                Some(facts("monthly", ahead, 2)),
                phone,
                group,
                rest.into(),
            ),
            (
                "an older mirror",
                &one,
                None,
                Some(weekly.clone()),
                None,
                agent,
                one.clone(),
            ),
            (
                "an older mirror's group",
                &two,
                Some(2),
                Some(weekly_two.clone()),
                None,
                agent,
                two.clone(),
            ),
        ] {
            let mut stored = json!({
                "hub_notice_version": 1, "status": "found", "text": text, "key": "managed_1",
                "server": "Build box",
            });
            if let Some(count) = count {
                stored["limit_count"] = json!(count);
            }
            if let Some(facts) = facts {
                stored["limit_facts"] = facts;
            }
            let (relay, hub, served) = computer_storing(catalog_asking(Value::Null), stored, 2);
            let root = tempfile::tempdir().unwrap();
            paired_with(root.path(), &relay, &hub, true);
            let path = AlertActions::path_in(root.path());
            let mut actions = AlertActions::load(&path).unwrap();
            if let Some(language) = mirror {
                actions.stopped_agents = "에이전트 {count}개가 멈췄습니다".into();
                actions.limit = Some(crate::limit_alert::tests::copy(language));
            }
            std::fs::write(path, serde_json::to_vec(&actions).unwrap()).unwrap();
            let kind = if count.is_some() { "w" } else { "n" };
            let payload = serde_json::to_vec(&json!({
                "aps": { "alert": { "title": "Dure", "body": "An agent sent you a message." }, "mutable-content": 1 },
                "dure": { "session": "managed_1", "kind": "message", "hub": hub,
                    "notice": format!("{kind}.{}", "f".repeat(32)) },
            }))
            .unwrap();
            let said = read(&payload, root.path()).unwrap();
            served.join().unwrap();
            assert_eq!(said.title, title, "{why}");
            assert_eq!(said.subtitle.as_deref(), Some("via Build box"), "{why}");
            assert_eq!(said.body, body, "{why}");
        }
    }

    #[test]
    fn group_titles_use_the_phones_language_and_only_a_matching_private_count() {
        let body = "Studio is at its weekly limit for Fable. It resets in 4 days. They wait until you give them work.";
        let full = format!("2 agents stopped. {body}");
        for (count, template, server, title, shown) in [
            (
                Some(2),
                "{count} agents stopped",
                None,
                "2 agents stopped",
                body,
            ),
            (
                Some(2),
                "에이전트 {count}개가 멈췄습니다",
                Some("Build box"),
                "에이전트 2개가 멈췄습니다",
                body,
            ),
            (
                Some(3),
                "{count} agents stopped",
                None,
                "Fix the login · dure",
                full.as_str(),
            ),
            (
                None,
                "{count} agents stopped",
                None,
                "Fix the login · dure",
                full.as_str(),
            ),
            (Some(2), "", None, "Fix the login · dure", full.as_str()),
        ] {
            let mut answer = found(&full, server);
            answer.limit_count = count;
            let (relay, hub, served) =
                computer_behind_a_relay(catalog_asking(serde_json::Value::Null), answer, 2);
            let root = tempfile::tempdir().unwrap();
            let id = format!("w.{}", "f".repeat(32));
            let payload = serde_json::to_vec(&serde_json::json!({
                "aps": { "alert": { "title": "Dure", "body": "An agent sent you a message." }, "mutable-content": 1 },
                "dure": { "session": "managed_1", "kind": "message", "notice": id, "hub": hub },
            })).unwrap();
            let read_alert = || read(&payload, root.path());
            paired_with(root.path(), &relay, &hub, false);
            assert_eq!(read_alert(), None);
            paired_with(root.path(), &relay, &hub, true);
            let path = AlertActions::path_in(root.path());
            let mut actions = AlertActions::load(&path).unwrap();
            actions.stopped_agents = template.into();
            std::fs::write(path, serde_json::to_vec(&actions).unwrap()).unwrap();
            assert_eq!(
                read_alert(),
                Some(AlertText {
                    title: title.into(),
                    subtitle: server.map(|name| format!("via {name}")),
                    body: shown.into(),
                    category: None,
                    reply: None,
                    thread: None,
                    matter: None,
                    withdraw: Vec::new(),
                })
            );
            assert_eq!(
                served.join().unwrap(),
                ["catalog".to_owned(), format!("notice {id}")]
            );
            assert_eq!(read_alert(), None, "computer unavailable");
        }
    }

    /// The extension writes nothing while it reads a notice: not the words,
    /// nor anything else, in the shared folder it reads its configuration
    /// from (the Dure lead's condition on #2160).
    #[test]
    fn reading_a_notice_for_an_alert_leaves_the_shared_folder_as_it_was() {
        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            ..SessionPresentation::default()
        };
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: vec![entry("managed_1", Some("Fix the login"), presentation)],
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
        let canary = "canary-9e1b: tests pass.";
        let (relay_endpoint, fingerprint, served) = computer_behind_a_relay(
            serde_json::to_value(catalog).unwrap(),
            HubNoticeAnswer::found(canary.into(), None, "managed_1".into()),
            2,
        );
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay_endpoint, &fingerprint, true);
        let before = snapshot(root.path());
        let payload = serde_json::json!({
            "aps": {
                "alert": { "title": "Dure", "body": "An agent sent you a message." },
                "mutable-content": 1,
            },
            "dure": {
                "session": "managed_1",
                "kind": "message",
                "hub": fingerprint,
                "notice": "n.7f3a",
            },
        });
        let text = read(&serde_json::to_vec(&payload).unwrap(), root.path());
        assert_eq!(
            text,
            Some(AlertText {
                title: "Fix the login · dure".into(),
                subtitle: None,
                body: canary.into(),
                category: None,
                reply: None,
                thread: None,
                matter: None,
                withdraw: Vec::new(),
            })
        );
        assert_eq!(
            served.join().unwrap(),
            ["catalog".to_string(), "notice n.7f3a".to_string()]
        );
        let after = snapshot(root.path());
        assert_eq!(after, before, "the extension wrote to its shared folder");
        assert!(after.iter().all(|(_, bytes)| !bytes
            .windows(canary.len())
            .any(|window| window == canary.as_bytes())));
    }

    #[test]
    fn done_terminal_alert_reads_final_response_with_person_views_false() {
        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            ..SessionPresentation::default()
        };
        let mut session = entry("managed_1", Some("Fix the login"), presentation);
        session.conversation = true;
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: vec![session],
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
        let answer = dure_hub_protocol::conversation::encode_transcript(
            &dure_hub_protocol::conversation::HubConversationTranscriptResult::transcript(
                dure_hub_protocol::conversation::TranscriptParts {
                    provider: "claude".into(),
                    conversation_id: "conv-1".into(),
                    entries: Vec::new(),
                    tools: Vec::new(),
                    tool_results: Vec::new(),
                    final_response: Some("All green.".into()),
                    history_complete: true,
                    cursor: dure_hub_protocol::conversation::ConversationCursor {
                        terminal_epoch: "epoch-1".into(),
                        conversation_id: "conv-1".into(),
                        turn_completed_count: 1,
                        turn_open: false,
                        runtime_revision: 1,
                        transcript: None,
                    },
                },
                Some(0),
            ),
        )
        .unwrap();
        let (send, asked) = std::sync::mpsc::channel();
        let (relay, hub, served) = serve(serde_json::to_value(catalog).unwrap(), 2, move |req| {
            send.send(req).unwrap();
            ("transcript".into(), answer.clone())
        });
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, true);
        let payload = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": "An agent finished its turn." }, "mutable-content": 1 },
            "dure": { "session": "managed_1", "kind": "done", "hub": hub },
        }))
        .unwrap();
        let text = read(&payload, root.path()).expect("named agent");
        assert_eq!(text.body, "All green.");
        assert!(matches!(
            asked.try_recv().expect("transcript read"),
            HubRequest::ConversationTranscriptV1 {
                limit: Some(0),
                after: None,
                person_views: Some(false),
                ..
            }
        ));
        assert_eq!(served.join().unwrap(), ["catalog", "transcript"]);
    }

    #[test]
    fn alert_matter_covers_answer_turns_kept_summary_limit_and_waits() {
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub");
        let answer_id = format!("t.{}", "a".repeat(32));

        // Direct answer notice with turn records Answer matter + agent_id.
        let mut presentation = SessionPresentation {
            project_name: Some("dure".into()),
            agent_id: Some("agent-term".into()),
            ..SessionPresentation::default()
        };
        let mut p = probe(vec![entry(
            "managed_1",
            Some("Build"),
            presentation.clone(),
        )]);
        p.personal = true;
        let payload = serde_json::to_vec(&json!({
            "dure": { "session": "managed_1", "kind": "message", "hub": hub, "notice": answer_id }
        }))
        .unwrap();
        let context = PushAlertContext::from_payload(&payload);
        let answer =
            found("All green.", None).with_turn(Some(dure_hub_protocol::notice::NoticeTurn {
                terminal_epoch: "epoch-7".into(),
                turns: 3,
            }));
        let said = message_said(&context, &message_actions("via {server}"), |_| Some(answer));
        let text = message_alert(&p, &p.sessions[0], &context, "Generic".into(), said).unwrap();
        assert_eq!(
            text.matter,
            Some(AlertMatter::Answer {
                terminal_epoch: "epoch-7".into(),
                turns: 3,
                agent_id: Some("agent-term".into()),
            })
        );

        // Relayed notice never emits Answer matter.
        let relayed = found("All green.", Some("Build box")).with_turn(Some(
            dure_hub_protocol::notice::NoticeTurn {
                terminal_epoch: "epoch-7".into(),
                turns: 3,
            },
        ));
        let said = message_said(&context, &message_actions("via {server}"), |_| {
            Some(relayed)
        });
        let text = message_alert(&p, &p.sessions[0], &context, "Generic".into(), said).unwrap();
        assert_eq!(text.matter, None);

        // Work summary (> 1) records Summary matter.
        let msg_payload = serde_json::to_vec(&json!({
            "dure": { "session": "managed_1", "kind": "message", "hub": hub, "notice": "cnv-1:4" }
        }))
        .unwrap();
        let msg_ctx = PushAlertContext::from_payload(&msg_payload);
        let mut summary = found("2 new messages in Work", None);
        summary.summary_count = Some(2);
        let said = message_said(&msg_ctx, &message_actions(""), |_| Some(summary));
        let text = message_alert(&p, &p.sessions[0], &msg_ctx, "Generic".into(), said).unwrap();
        assert_eq!(
            text.matter,
            Some(AlertMatter::Summary {
                conversation: "cnv-1".into(),
                seq: 4,
            })
        );

        // Single-agent direct limit records Limit matter (waiting true/false).
        let lim_payload = serde_json::to_vec(&json!({
            "dure": { "session": "managed_1", "kind": "message", "hub": hub, "notice": format!("n.{}", "b".repeat(32)) }
        }))
        .unwrap();
        let lim_ctx = PushAlertContext::from_payload(&lim_payload);
        let mut lim = found("This agent stopped. Weekly limit.", None);
        lim.limit_facts = dure_hub_protocol::notice::LimitFacts::new(
            "Work",
            "weekly",
            None,
            Some(1_800_000_000_000),
            Some(1),
        );
        let said = message_said(&lim_ctx, &message_actions(""), |_| Some(lim));
        let text = message_alert(&p, &p.sessions[0], &lim_ctx, "Generic".into(), said).unwrap();
        assert_eq!(text.matter, Some(AlertMatter::Limit { waiting: true }));

        // Non-structured waits produce Wait matter (Input vs SignIn vs Failure).
        presentation.signed_out = Some(true);
        let signed_out_probe = probe(vec![entry("managed_1", Some("Build"), presentation)]);
        assert_eq!(
            wait_matter(&signed_out_probe.sessions[0], PushKind::Input, None),
            Some(AlertMatter::Wait {
                wait: WaitKind::SignIn,
                terminal_epoch: Some("7".into()),
                attention_id: None,
            })
        );
        assert_eq!(
            wait_matter(&signed_out_probe.sessions[0], PushKind::Failure, None),
            Some(AlertMatter::Wait {
                wait: WaitKind::Failure,
                terminal_epoch: Some("7".into()),
                attention_id: None,
            })
        );
    }

    #[test]
    fn read_with_delivered_withdraws_settled_alerts_on_same_hub_only() {
        let presentation = SessionPresentation {
            project_name: Some("dure".into()),
            display_state: Some("waiting".into()),
            read: Some(dure_hub_protocol::catalog::SessionRead {
                terminal_epoch: "7".into(),
                turns: 2,
                read_through: Some(1),
            }),
            ..SessionPresentation::default()
        };
        let row = entry("managed_1", Some("Fix the login"), presentation);
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: vec![row],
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
        let notice_id = format!("t.{}", "e".repeat(32));
        let answer =
            found("Turn two done.", None).with_turn(Some(dure_hub_protocol::notice::NoticeTurn {
                terminal_epoch: "7".into(),
                turns: 2,
            }));
        let (relay, hub, served) =
            computer_behind_a_relay(serde_json::to_value(catalog).unwrap(), answer, 2);
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, true);
        let other_hub = dure_hub_protocol::fingerprint::of_der(b"other-hub");

        let wire = serde_json::to_vec(&json!([
            {
                "identifier": "settled-turn-1",
                "userInfo": {
                    "dure": { "hub": hub, "session": "managed_1", "kind": "message", "notice": format!("t.{}", "1".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "7", "turns": 1 }
                }
            },
            {
                "identifier": "unread-turn-2",
                "userInfo": {
                    "dure": { "hub": hub, "session": "managed_1", "kind": "message", "notice": format!("t.{}", "2".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "7", "turns": 2 }
                }
            },
            {
                "identifier": "other-hub-alert",
                "userInfo": {
                    "dure": { "hub": other_hub, "session": "managed_1", "kind": "message", "notice": format!("t.{}", "3".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "7", "turns": 1 }
                }
            },
            {
                "identifier": "dure.notice.99",
                "userInfo": {
                    "dure": { "hub": hub, "session": "managed_1", "kind": "message", "notice": format!("t.{}", "4".repeat(32)) },
                    "alertMatter": { "kind": "answer", "terminalEpoch": "7", "turns": 1 }
                }
            }
        ]))
        .unwrap();
        let delivered = parse_wire_delivered(&wire).unwrap();
        assert_eq!(delivered.len(), 3, "dure.notice.* skipped on wire parse");

        let incoming = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": "An agent sent you a message." }, "mutable-content": 1 },
            "dure": { "session": "managed_1", "kind": "message", "hub": hub, "notice": notice_id }
        }))
        .unwrap();
        let text = read_with_delivered(&incoming, &delivered, root.path()).unwrap();
        assert_eq!(text.withdraw, vec!["settled-turn-1"]);
        assert_eq!(
            text.matter,
            Some(AlertMatter::Answer {
                terminal_epoch: "7".into(),
                turns: 2,
                agent_id: None,
            })
        );
        assert_eq!(
            served.join().unwrap(),
            ["catalog".to_owned(), format!("notice {notice_id}")]
        );
    }

    #[test]
    fn read_with_delivered_does_not_dial_when_details_are_off() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let relay = listener.local_addr().unwrap().to_string();
        let hub = dure_hub_protocol::fingerprint::of_der(b"hub");
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, false);
        let delivered = vec![DeliveredAlert {
            identifier: "old-1".into(),
            payload: serde_json::to_vec(&json!({
                "dure": { "hub": hub, "session": "managed_1", "kind": "approval",
                    "approval": { "attentionId": "att-1", "terminalEpoch": "7" } }
            }))
            .unwrap(),
            delivered_at_ms: None,
        }];
        let incoming = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": "An agent finished its turn." }, "mutable-content": 1 },
            "dure": { "session": "managed_1", "kind": "done", "hub": hub }
        }))
        .unwrap();
        assert_eq!(
            read_with_delivered(&incoming, &delivered, root.path()),
            None
        );
        assert!(
            listener.accept().is_err(),
            "computer dialed with details off"
        );
    }

    #[test]
    fn withdrawal_uses_its_own_budget_when_computer_goes_silent_after_catalog() {
        let mut catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            sessions: vec![entry(
                "managed_1",
                Some("Fix the login"),
                pending("attention-3", "Bash", Some("npm test")),
            )],
            unreachable: Vec::new(),
            layout: None,
            push_registration: None,
            chat_sessions: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: Some(dure_hub_protocol::personal::HubPersonal::SERVED),
            agent_spawn: None,
        };
        catalog.sessions[0].approval_answer = true;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_server = std::sync::Arc::clone(&stop);
        let (relay, hub, served) = serve(serde_json::to_value(catalog).unwrap(), 2, move |_req| {
            // Stay silent on the follow-up personal query well past WITHDRAWAL_BUDGET.
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until && !stop_server.load(std::sync::atomic::Ordering::Relaxed)
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            ("silent".into(), Vec::new())
        });
        let root = tempfile::tempdir().unwrap();
        paired_with(root.path(), &relay, &hub, true);

        let delivered = vec![DeliveredAlert {
            identifier: "old-msg".into(),
            payload: serde_json::to_vec(&json!({
                "dure": { "hub": hub, "session": "managed_1", "kind": "message", "notice": "cnv-1:4" },
                "alertMatter": { "kind": "kept", "conversation": "cnv-1", "seq": 4 }
            }))
            .unwrap(),
            delivered_at_ms: None,
        }];
        let incoming = serde_json::to_vec(&json!({
            "aps": { "alert": { "title": "Dure", "body": "An agent is waiting for your approval." }, "mutable-content": 1 },
            "dure": {
                "session": "managed_1",
                "kind": "approval",
                "hub": hub,
                "approval": { "attentionId": "attention-3", "terminalEpoch": "7" }
            }
        }))
        .unwrap();

        let started = Instant::now();
        let text =
            read_with_delivered_before(&incoming, &delivered, root.path(), started + ANSWER_BUDGET)
                .expect("new approval alert still arrives on time");
        let elapsed = started.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = served.join();

        assert_eq!(text.title, "Fix the login · dure");
        assert_eq!(text.body, "Bash: npm test");
        assert!(
            text.withdraw.is_empty(),
            "silent computer withdraws nothing"
        );
        assert!(
            elapsed >= Duration::from_millis(2500) && elapsed < Duration::from_secs(6),
            "expected withdrawal to time out around WITHDRAWAL_BUDGET (3s), took {elapsed:?}"
        );
    }

    #[test]
    fn extension_records_alert_matter_without_previews_and_withdraws_settled_ids() {
        let source = include_str!("../gen/apple/NotificationService/NotificationService.m");
        assert!(source.contains("dure_alert_content("));
        assert!(source.contains("getDeliveredNotificationsWithCompletionHandler:"));
        assert!(source.contains("removeDeliveredNotificationsWithIdentifiers:withdraw"));
        assert!(source.contains("dispatch_after("));
        assert!(source.contains("info[@\"alertMatter\"] = text[@\"matter\"]"));
        assert!(source.contains("[identifier hasPrefix:@\"dure.notice.\"]"));
        assert!(source.contains("[identifier isEqualToString:incomingId]"));
    }
}
