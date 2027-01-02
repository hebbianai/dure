//! What agents say to the person, from the computer that runs them (#2824):
//! the list, a conversation, the person's answer and what they read.
//!
//! The documents are the backend's own (`dure_hub_protocol::personal`), so this
//! module hands them to the screen unread. Asked only where the computer's
//! catalog says `personal`.

use crate::hub_conversation;
use crate::CommandError;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::{
    self, HubPersonalAnswer, PersonalCommand, PersonalFailure, PersonalKind, PersonalOutcome,
    PersonalQuery,
};
use serde::Deserialize;
use std::future::Future;
use std::io::{Read, Write};
use std::time::Duration;

fn query_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    input: PersonalQueryInput,
) -> Result<PersonalOutcome, CommandError> {
    let request = HubRequest::PersonalQueryV1 {
        box_id: input.box_id,
    };
    let framed = personal::encode_query(&input.query);
    hub_conversation::framed_ask_on_stream(stream, token, request, framed, personal::read_answer)
        .map(|answer| answer.outcome)
}

/// A lost answer reads as [`PersonalFailure::Unavailable`]: it isn't known
/// whether the command was done, and sending it again is safe.
fn command_on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    input: PersonalCommandInput,
) -> Result<PersonalOutcome, CommandError> {
    let request = HubRequest::PersonalCommandV1 {
        box_id: input.box_id,
    };
    let framed = personal::encode_command(&input.command);
    hub_conversation::framed_write_on_stream(
        stream,
        token,
        request,
        framed,
        personal::read_answer,
        |_| HubPersonalAnswer::failed(PersonalFailure::Unavailable),
    )
    .map(|answer| answer.outcome)
}

/// The computer's own box, whose agents' messages it keeps (`OWN_BOX` on the
/// screen).
pub(crate) const OWN_BOX: &str = "this-laptop";

/// How long an answer typed on an alert may take. The system ends the app about
/// half a minute after the press, and by then the phone has to have said what
/// became of the answer.
const ANSWER_BUDGET: Duration = Duration::from_secs(20);

/// What became of an answer sent without a screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    Kept,
    /// It may have arrived: sent again under its name, it posts once.
    Unconfirmed,
    /// The computer does not take replies here. Never put the words in a notice.
    InvalidRequest,
    Refused,
}

/// Send the person's answer `text`, named `client_id`, to what an agent said
/// in `conversation` as its message `seq`, which counts as read with it. `send`
/// is one exchange with the computer. An answer whose confirmation was lost is
/// sent once more under the same name.
async fn answer_with<F>(
    conversation: &str,
    seq: u64,
    text: &str,
    client_id: &str,
    mut send: impl FnMut(PersonalCommand) -> F,
) -> Answered
where
    F: Future<Output = Result<PersonalOutcome, CommandError>>,
{
    let mut unconfirmed = false;
    for _ in 0..2 {
        let post = PersonalCommand::Post {
            conversation: conversation.to_string(),
            body: text.to_string(),
            client_id: client_id.to_string(),
            read_through: Some(seq),
            attachments: Vec::new(),
            answers: None,
        };
        match send(post).await {
            Ok(PersonalOutcome::Result(document)) if document.get("reply").is_some() => {
                return Answered::Kept;
            }
            Ok(PersonalOutcome::Failed(
                PersonalFailure::Unavailable | PersonalFailure::Unknown,
            )) => unconfirmed = true,
            Ok(PersonalOutcome::Failed(PersonalFailure::InvalidRequest)) => {
                return Answered::InvalidRequest;
            }
            Ok(_) => return Answered::Refused,
            // This time nothing was sent. The time before may have arrived.
            Err(_) => break,
        }
    }
    if unconfirmed {
        Answered::Unconfirmed
    } else {
        Answered::Refused
    }
}

/// What became of it within `budget`, which `agent` and the answer share.
/// `agent` finds the one the alert names, and `open` asks the computer for
/// the person's conversation with it. Nothing is sent unless that is
/// `conversation`. Once the sending began, it may still arrive after the time
/// is up.
async fn within<F>(
    budget: Duration,
    conversation: &str,
    agent: impl Future<Output = Option<String>>,
    open: impl FnOnce(PersonalCommand) -> F,
    answering: impl Future<Output = Answered>,
) -> Answered
where
    F: Future<Output = Result<PersonalOutcome, CommandError>>,
{
    let deadline = tokio::time::Instant::now() + budget;
    let named = async {
        let agent_id = agent.await?;
        match open(PersonalCommand::Open { agent_id }).await.ok()? {
            PersonalOutcome::Result(document) => {
                (document.get("conversation")?.as_str()? == conversation).then_some(())
            }
            PersonalOutcome::Failed(_) => None,
        }
    };
    if !matches!(tokio::time::timeout_at(deadline, named).await, Ok(Some(()))) {
        return Answered::Refused;
    }
    tokio::time::timeout_at(deadline, answering)
        .await
        .unwrap_or(Answered::Unconfirmed)
}

/// [`answer_with`], to the paired computer `hub`, within [`ANSWER_BUDGET`]
/// and only in the conversation with `agent`.
pub(crate) async fn answer_message(
    app: &tauri::AppHandle,
    hub: &str,
    (conversation, seq): (&str, u64),
    agent: impl Future<Output = Option<String>>,
    text: &str,
    client_id: &str,
) -> Answered {
    let command = |command| {
        let input = PersonalCommandInput {
            box_id: OWN_BOX.to_string(),
            command,
        };
        send_command(app.clone(), hub.to_string(), input)
    };
    let answering = answer_with(conversation, seq, text, client_id, command);
    within(ANSWER_BUDGET, conversation, agent, command, answering).await
}

async fn send_command(
    app: tauri::AppHandle,
    id: String,
    input: PersonalCommandInput,
) -> Result<PersonalOutcome, CommandError> {
    hub_conversation::exchange(&app, &id, move |stream, token| {
        command_on_stream(stream, token, input)
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalQueryInput {
    box_id: String,
    query: PersonalQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalCommandInput {
    box_id: String,
    command: PersonalCommand,
}

/// Ask for the list, or for the messages of one conversation.
#[tauri::command]
pub async fn hub_personal_query(
    app: tauri::AppHandle,
    id: String,
    input: PersonalQueryInput,
) -> Result<PersonalOutcome, CommandError> {
    let recent_first_page = match &input.query {
        PersonalQuery::Recent { kinds, after, .. }
            if input.box_id == OWN_BOX && kinds.contains(&PersonalKind::Dm) =>
        {
            Some(after.is_none())
        }
        _ => None,
    };
    let asked_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let result = hub_conversation::exchange(&app, &id, move |stream, token| {
        query_on_stream(stream, token, input)
    })
    .await;
    if let (Some(first_page), Ok(PersonalOutcome::Result(document))) = (recent_first_page, &result)
    {
        crate::alert_withdrawal::reconcile_from_personal(id, document, first_page, asked_at_ms);
    }
    result
}

/// Marking a conversation read requires the app to be active in the foreground
/// and the device unlocked so a background launch or lock race cannot clear
/// unread state (#5689). Explicit replies/opens are not blocked here.
fn command_blocked_in_background(command: &PersonalCommand, app_in_front: bool) -> bool {
    !app_in_front && matches!(command, PersonalCommand::MarkRead { .. })
}

/// Answer, mark read, or open the conversation with an agent.
#[tauri::command]
pub async fn hub_personal_command(
    app: tauri::AppHandle,
    id: String,
    input: PersonalCommandInput,
) -> Result<PersonalOutcome, CommandError> {
    if matches!(input.command, PersonalCommand::MarkRead { .. }) {
        let in_front = crate::foreground::wait_until_active_for_mark(&app).await;
        if command_blocked_in_background(&input.command, in_front) {
            return Ok(PersonalOutcome::Failed(PersonalFailure::Unavailable));
        }
    }
    let reconciles_personal = input.box_id == OWN_BOX
        && matches!(
            input.command,
            PersonalCommand::MarkRead { .. } | PersonalCommand::Post { .. }
        );
    let result = send_command(app.clone(), id.clone(), input).await;
    if reconciles_personal {
        if let Ok(PersonalOutcome::Result(document)) = &result {
            if document.get("refused").is_none() {
                crate::alert_withdrawal::reconcile_personal_hub(&app, id);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_conversation::tests::{ack, Duplex, End};
    use serde_json::{json, Value};

    fn query() -> PersonalQueryInput {
        serde_json::from_value(json!({
            "boxId": "box-1",
            "query": { "read": "recent", "kinds": ["dm"], "limit": 50 },
        }))
        .expect("the screen's question reads")
    }

    fn command() -> PersonalCommandInput {
        serde_json::from_value(json!({
            "boxId": "box-1",
            "command": {
                "do": "post", "conversation": "cnv-1", "body": "Keep them.",
                "clientId": "c-1", "readThrough": 7,
            },
        }))
        .expect("the screen's command reads")
    }

    fn answered(document: &Value) -> Vec<u8> {
        let answer = HubPersonalAnswer::result(document.clone());
        [ack(), personal::encode_answer(&answer).expect("encodes")].concat()
    }

    #[test]
    fn a_question_follows_the_greeting_and_the_document_comes_back_unread() {
        let document = json!({ "answer": { "answer": "recent", "with": { "later": [1] } } });
        let mut stream = Duplex::new(answered(&document), End::Closed);
        let outcome = query_on_stream(&mut stream, "token", query()).expect("answered");
        assert_eq!(outcome, PersonalOutcome::Result(document));
        let sent = personal::encode_query(&query().query).expect("encodes");
        assert!(stream.written.ends_with(&sent));
        assert!(stream.written.len() > sent.len(), "the greeting went first");
    }

    #[test]
    fn a_question_without_an_answer_is_an_error() {
        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            let error = query_on_stream(&mut stream, "token", query()).expect_err("no answer");
            assert_eq!(error.code, hub_conversation::NO_ANSWER);
        }
    }

    #[test]
    fn a_command_whose_answer_is_lost_may_have_been_done() {
        let document = json!({ "reply": { "posted": 8 } });
        let whole = answered(&document);
        let mut stream = Duplex::new(whole.clone(), End::Closed);
        assert_eq!(
            command_on_stream(&mut stream, "token", command()).expect("answered"),
            PersonalOutcome::Result(document)
        );
        for heard in [ack(), whole[..whole.len() - 3].to_vec()] {
            for end in [End::Closed, End::Dropped, End::TimedOut] {
                let mut stream = Duplex::new(heard.clone(), end);
                assert_eq!(
                    command_on_stream(&mut stream, "token", command()).expect("sent"),
                    PersonalOutcome::Failed(PersonalFailure::Unavailable)
                );
            }
        }
    }

    /// An answer typed on an alert: the commands it sends while the computer
    /// answers each with the next of `says`, and what became of it.
    fn typed(says: Vec<Result<PersonalOutcome, CommandError>>) -> (Answered, Vec<Value>) {
        let (mut says, mut sent) = (says.into_iter(), Vec::new());
        let answered = tauri::async_runtime::block_on(answer_with(
            "cnv-1",
            7,
            "Keep them.",
            "c-1",
            |command| {
                sent.push(serde_json::to_value(command).expect("encodes"));
                std::future::ready(says.next().expect("no more is sent"))
            },
        ));
        (answered, sent)
    }

    #[test]
    fn an_answer_typed_on_an_alert_posts_once_and_reads_through_the_message() {
        let kept = || {
            Ok(PersonalOutcome::Result(
                json!({ "reply": { "reply": "posted" } }),
            ))
        };
        let lost = || Ok(PersonalOutcome::Failed(PersonalFailure::Unavailable));
        let newer = || Ok(PersonalOutcome::Failed(PersonalFailure::Unknown));
        let refused = || {
            Ok(PersonalOutcome::Result(
                json!({ "refused": { "refused": "not_found" } }),
            ))
        };
        let unreachable = || {
            Err(CommandError {
                code: "hub_unreachable".into(),
                message: String::new(),
            })
        };
        let post = json!({
            "do": "post", "conversation": "cnv-1", "body": "Keep them.", "clientId": "c-1",
            "readThrough": 7,
        });
        for (says, answered, sent) in [
            (vec![kept()], Answered::Kept, vec![&post]),
            // A lost confirmation: the same answer again, under its name.
            (vec![lost(), kept()], Answered::Kept, vec![&post, &post]),
            (vec![newer(), kept()], Answered::Kept, vec![&post, &post]),
            (
                vec![lost(), lost()],
                Answered::Unconfirmed,
                vec![&post, &post],
            ),
            (
                vec![lost(), unreachable()],
                Answered::Unconfirmed,
                vec![&post, &post],
            ),
            (
                vec![Ok(PersonalOutcome::Failed(PersonalFailure::InvalidRequest))],
                Answered::InvalidRequest,
                vec![&post],
            ),
            (vec![refused()], Answered::Refused, vec![&post]),
            (vec![unreachable()], Answered::Refused, vec![&post]),
        ] {
            let (became, commands) = typed(says);
            assert_eq!(became, answered);
            assert_eq!(commands.iter().collect::<Vec<_>>(), sent);
        }
    }

    fn opened(conversation: &str) -> Result<PersonalOutcome, CommandError> {
        Ok(PersonalOutcome::Result(
            json!({ "schemaVersion": 1, "conversation": conversation, "principal": "prn-1" }),
        ))
    }

    #[test]
    fn an_answer_goes_only_into_the_conversation_with_the_alerts_agent() {
        for (agent, opens, sends) in [
            (Some("agent-1"), opened("cnv-1"), true),
            (Some("agent-1"), opened("cnv-2"), false),
            (None, opened("cnv-1"), false),
            (
                Some("agent-1"),
                Ok(PersonalOutcome::Result(
                    json!({ "refused": { "refused": "not_found" } }),
                )),
                false,
            ),
            (
                Some("agent-1"),
                Ok(PersonalOutcome::Failed(PersonalFailure::Unavailable)),
                false,
            ),
        ] {
            let (sent, asked) = (std::cell::Cell::new(false), std::cell::RefCell::new(None));
            let answered = tauri::async_runtime::block_on(within(
                Duration::from_secs(5),
                "cnv-1",
                std::future::ready(agent.map(str::to_string)),
                |command| {
                    *asked.borrow_mut() = Some(serde_json::to_value(command).expect("encodes"));
                    std::future::ready(opens)
                },
                async {
                    sent.set(true);
                    Answered::Kept
                },
            ));
            assert_eq!(sent.get(), sends);
            assert_eq!(
                answered,
                if sends {
                    Answered::Kept
                } else {
                    Answered::Refused
                }
            );
            assert_eq!(
                asked.into_inner(),
                agent.map(|agent| json!({ "do": "open", "agentId": agent }))
            );
        }
    }

    /// The lookup and the answer share one limit. Before the sending began
    /// nothing can arrive; after it, the answer may.
    #[test]
    fn time_that_runs_out_before_the_sending_leaves_the_answer_unsent() {
        let soon = Duration::from_millis(20);
        let agent = || std::future::ready(Some("agent-1".to_string()));
        let unsent = || async { panic!("nothing is sent") };
        let slow_catalog = within(
            soon,
            "cnv-1",
            std::future::pending(),
            |_| std::future::ready(opened("cnv-1")),
            unsent(),
        );
        assert_eq!(
            tauri::async_runtime::block_on(slow_catalog),
            Answered::Refused
        );
        let slow_open = within(soon, "cnv-1", agent(), |_| std::future::pending(), unsent());
        assert_eq!(tauri::async_runtime::block_on(slow_open), Answered::Refused);
        let late = within(
            soon,
            "cnv-1",
            agent(),
            |_| std::future::ready(opened("cnv-1")),
            std::future::pending(),
        );
        assert_eq!(tauri::async_runtime::block_on(late), Answered::Unconfirmed);
        // The sending gets only the time the lookup left.
        let shared = within(
            Duration::from_secs(2),
            "cnv-1",
            async {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                Some("agent-1".to_string())
            },
            |_| std::future::ready(opened("cnv-1")),
            async {
                tokio::time::sleep(Duration::from_millis(1600)).await;
                Answered::Kept
            },
        );
        assert_eq!(
            tauri::async_runtime::block_on(shared),
            Answered::Unconfirmed
        );
    }

    /// The computer took nothing: the answer stays in the box.
    #[test]
    fn a_command_the_computer_never_took_is_an_error_and_is_not_sent() {
        let sent = personal::encode_command(&command().command).expect("encodes");
        for end in [End::Closed, End::Dropped, End::TimedOut] {
            let mut stream = Duplex::new(Vec::new(), end);
            assert!(command_on_stream(&mut stream, "token", command()).is_err());
            assert!(!stream.written.ends_with(&sent));
        }
    }

    #[test]
    fn mark_read_requires_foreground_while_post_and_open_do_not() {
        let mark_read = PersonalCommand::MarkRead {
            conversation: "cnv-1".into(),
            seq: 3,
        };
        let open = PersonalCommand::Open {
            agent_id: "agent-1".into(),
        };
        let post = command().command;
        assert!(command_blocked_in_background(&mark_read, false));
        assert!(!command_blocked_in_background(&mark_read, true));
        assert!(!command_blocked_in_background(&post, false));
        assert!(!command_blocked_in_background(&open, false));
    }
}
