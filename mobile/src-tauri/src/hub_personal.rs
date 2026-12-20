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
    self, HubPersonalAnswer, PersonalCommand, PersonalFailure, PersonalOutcome, PersonalQuery,
};
use serde::Deserialize;
use std::io::{Read, Write};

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
    hub_conversation::exchange(&app, &id, move |stream, token| {
        query_on_stream(stream, token, input)
    })
    .await
}

/// Answer, mark read, or open the conversation with an agent.
#[tauri::command]
pub async fn hub_personal_command(
    app: tauri::AppHandle,
    id: String,
    input: PersonalCommandInput,
) -> Result<PersonalOutcome, CommandError> {
    hub_conversation::exchange(&app, &id, move |stream, token| {
        command_on_stream(stream, token, input)
    })
    .await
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
}
