//! What a phone alert says about the agent it names, read from the paired
//! computer when the alert arrives (#625).
//!
//! The relay carries identifiers only: the agent, what happened and the
//! computer that raised it (`PushAlertContext`). The notification service
//! extension (`NotificationService.m`) hands each delivered alert to
//! [`dure_alert_text`], which asks that computer over the same pinned
//! channel the screen uses. Its catalog names the agent, its project and its
//! pending approval or question, and its transcript carries a finished turn's answer.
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
    alert_line::{first_line, notice_body, request_line, whole_request},
    hub_store,
    push::{alerted_request, AlertActions},
    HubProbe, HubProbeSession,
};
use dure_hub_protocol::{
    hello::HubRequest,
    notice::{HubNoticeAnswer, NoticeStatus},
    push::{
        PushAlertContext, PushApproval, PushId, PushKind, PUSH_APPROVAL_CATEGORY,
        PUSH_REPLY_CATEGORY, PUSH_WHOLE_APPROVAL_CATEGORY,
    },
};
use serde::Serialize;
use std::path::Path;
use std::time::{Duration, Instant};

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
    /// The conversation a message is in: the system puts its alerts in one
    /// stack, the newest on top with how many more there are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// The category of an alert with no actions: the system knows none by it.
const NO_ACTIONS: &str = "";

/// Past this, most of the extension's time is spent: a finished turn's
/// answer is not asked for, and a notice's words not waited for, so the name
/// still lands before the system gives up on the alert.
const ANSWER_BUDGET: Duration = Duration::from_secs(12);

/// The new text for the alert whose whole JSON payload is `payload`, read
/// with the device configuration in `root`. None keeps the alert as it is:
/// an older relay, alerts kept generic, an unknown computer or agent, or a
/// computer that did not answer.
pub fn read(payload: &[u8], root: &Path) -> Option<AlertText> {
    let started = Instant::now();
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
    let entry = hub_store::load(&root.join(hub_store::HUB_STORE_FILE))
        .ok()?
        .hubs
        .into_iter()
        .find(|entry| entry.id == hub)?;
    let deadline = started + ANSWER_BUDGET;
    if let Some((_, notice)) = command {
        let answer = ask_notice(&entry, notice.as_str(), deadline)?;
        return command_alert(answer, &actions);
    }
    let (_, session, kind) = context.subject()?;
    let probe = crate::connect_to(&entry).ok()?;
    let row = probe
        .sessions
        .iter()
        .find(|row| row.session.session_id == session.as_str())?;
    if kind == PushKind::Message {
        let said = message_said(&context, &actions, |notice| {
            ask_notice(&entry, notice, deadline)
        });
        return message_alert(&probe, row, &context, generic, said);
    }
    let detail = match kind {
        PushKind::Approval => approval_detail(row, context.approval.as_ref(), actions.more()),
        PushKind::Done if row.conversation && started.elapsed() < ANSWER_BUDGET => {
            final_response(&entry, row).as_deref().and_then(answer_line)
        }
        PushKind::Failure => {
            return alert_saying(&probe, row, None, None, first_line(&actions.turn_failed)?);
        }
        PushKind::Input => question_line(row),
        PushKind::Done | PushKind::Message => None,
    };
    compose(&probe, row, context.approval.as_ref(), generic, detail)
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
        thread: None,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct MessageText {
    group_title: Option<String>,
    subtitle: Option<String>,
    body: String,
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
    let group_title = if context.opens_work() {
        split_group_title(&mut answer, actions)
    } else {
        None
    };
    let (subtitle, body) = shown_notice(answer, actions, session.as_str())?;
    Some(MessageText {
        group_title,
        subtitle,
        body,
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

/// The alert of a message: its words, or the relay's sentence. One that shows
/// its words takes a typed answer where the computer keeps the conversation.
fn message_alert(
    probe: &HubProbe,
    row: &HubProbeSession,
    context: &PushAlertContext,
    generic: String,
    said: Option<MessageText>,
) -> Option<AlertText> {
    if context.opens_work() {
        let words = said?;
        return match words.group_title {
            Some(title) => Some(AlertText {
                title,
                subtitle: words.subtitle,
                body: words.body,
                category: None,
                thread: None,
            }),
            None => alert_saying(probe, row, None, words.subtitle, words.body),
        };
    }
    let talk = context.message().filter(|_| probe.personal);
    let category = said.as_ref().and(talk).map(|_| PUSH_REPLY_CATEGORY);
    let (subtitle, body) = said.map_or((None, generic), |words| (words.subtitle, words.body));
    Some(AlertText {
        category,
        thread: talk.map(|(conversation, _)| conversation.to_string()),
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
    let name = row.session.session_name.as_deref().and_then(first_line);
    let project = row
        .presentation
        .as_ref()
        .and_then(|presentation| presentation.project_name.as_deref())
        .or_else(|| {
            let seat = probe
                .layout
                .as_ref()?
                .placements
                .get(&row.session.session_id)?;
            Some(seat.project.as_str())
        })
        .and_then(first_line);
    let title = match (name, project) {
        (Some(name), Some(project)) if name != project => format!("{name} · {project}"),
        (Some(name), _) => name,
        (None, Some(project)) => project,
        (None, None) => return None,
    };
    let category = alerted.map(|approval| category(row, approval, &body));
    Some(AlertText {
        title,
        subtitle,
        body,
        category,
        thread: None,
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

/// The notification service extension's one call (`NotificationService.m`),
/// on a background queue for each alert that arrives: the alert's whole
/// JSON payload in, its new text out as a JSON [`AlertText`] the caller
/// releases with [`dure_alert_text_free`], or null to keep the alert as
/// delivered.
///
/// # Safety
/// `payload` is null or points to `length` readable bytes.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn dure_alert_text(
    payload: *const u8,
    length: usize,
) -> *mut std::ffi::c_char {
    if payload.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: the caller passes `length` readable bytes at `payload`.
    let payload = unsafe { std::slice::from_raw_parts(payload, length) };
    // Nothing unwinds into the extension: a panic keeps the alert as it is.
    std::panic::catch_unwind(|| {
        let text = read(payload, &crate::shared_config::shared_root()?)?;
        std::ffi::CString::new(serde_json::to_string(&text).ok()?).ok()
    })
    .ok()
    .flatten()
    .map_or(std::ptr::null_mut(), std::ffi::CString::into_raw)
}

/// Releases a text [`dure_alert_text`] returned.
///
/// # Safety
/// `text` is null or a pointer [`dure_alert_text`] returned, released once.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn dure_alert_text_free(text: *mut std::ffi::c_char) {
    if !text.is_null() {
        // SAFETY: `text` came from `CString::into_raw` in `dure_alert_text`.
        drop(unsafe { std::ffi::CString::from_raw(text) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::{
        HubCatalog, HubCatalogEntry, SessionApproval, SessionApprovalRequest, SessionPresentation,
        HUB_CATALOG_VERSION,
    };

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
            failure: None,
            box_id: "this-laptop".into(),
            box_label: "Laptop".into(),
        }
    }

    fn probe(entries: Vec<HubCatalogEntry>) -> HubProbe {
        let catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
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
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        let ack = dure_hub_protocol::hello::HubHelloAck {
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
                thread: None,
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
            thread: None,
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
                thread: None,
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
                    thread: None,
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
                group_title: None,
                subtitle: None,
                body: "Tests pass.".into()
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
                group_title: None,
                subtitle: None,
                body: words.to_string(),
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
        for (answer, body, category) in [
            (HubNoticeAnswer::gone(), generic, None),
            (found("A or B?", None), "A or B?", Some(PUSH_REPLY_CATEGORY)),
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
                    thread: Some("cnv-0b".into()),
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
                thread: None,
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
        use dure_hub_protocol::{frame, hello, notice as said, relay};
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
                    }
                    HubRequest::NoticeV1 { notice: id } => {
                        asked.push(format!("notice {id}"));
                        tls.write_all(&said::encode(&notice).unwrap()).unwrap();
                    }
                    _ => asked.push("other".to_string()),
                }
                tls.flush().unwrap();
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
                    thread: None,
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
                    thread: None,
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
                thread: None,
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
}
