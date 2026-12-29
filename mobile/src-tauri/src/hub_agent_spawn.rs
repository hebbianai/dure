//! The phone's closed New requests, through its paired hub only.
use crate::{hub_conversation, CommandError};
use dure_hub_protocol::agent_spawn::{self as wire, Answer, Ask};
use dure_hub_protocol::hello::HubRequest;
use serde_json::Value;
use std::io::{Read, Write};

async fn exchange(
    app: tauri::AppHandle,
    id: String,
    input: Value,
    ask: Ask,
) -> Result<Answer, CommandError> {
    hub_conversation::exchange(&app, &id, move |stream, token| {
        on_stream(stream, token, input, ask)
    })
    .await
}

fn on_stream<S: Read + Write>(
    stream: &mut S,
    token: &str,
    input: Value,
    ask: Ask,
) -> Result<Answer, CommandError> {
    let request = match ask {
        Ask::Offer => HubRequest::AgentSpawnOfferV1,
        Ask::Start => HubRequest::AgentSpawnStartV1,
        Ask::Status => HubRequest::AgentSpawnStatusV1,
        Ask::QueueList => HubRequest::AgentSpawnQueueListV1,
        Ask::QueueGet => HubRequest::AgentSpawnQueueGetV1,
        Ask::QueueStartNow => HubRequest::AgentSpawnQueueStartNowV1,
        Ask::QueueReorder => HubRequest::AgentSpawnQueueReorderV1,
        Ask::QueueRemove => HubRequest::AgentSpawnQueueRemoveV1,
        Ask::QueueUndo => HubRequest::AgentSpawnQueueUndoV1,
    };
    // Transport loss stays an error: it is never rewritten as a refusal
    // or a fresh request. The screen reconciles its saved identity.
    hub_conversation::framed_ask_on_stream(
        stream,
        token,
        request,
        wire::encode_request(&input, ask),
        wire::read_answer,
    )
}

#[tauri::command]
pub async fn hub_agent_spawn_offer(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::Offer).await
}
#[tauri::command]
pub async fn hub_agent_spawn_start(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::Start).await
}
#[tauri::command]
pub async fn hub_agent_spawn_status(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::Status).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_list(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueList).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_get(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueGet).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_start_now(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueStartNow).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_reorder(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueReorder).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_remove(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueRemove).await
}
#[tauri::command]
pub async fn hub_agent_spawn_queue_undo(
    app: tauri::AppHandle,
    id: String,
    input: Value,
) -> Result<Answer, CommandError> {
    exchange(app, id, input, Ask::QueueUndo).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_conversation::tests::{ack, Duplex, End};
    use serde_json::json;

    fn input() -> Value {
        json!({"schemaVersion":1,"idempotencyKey":"same-attempt","note":"  Exact note\n", "providerId":"codex", "place":{"kind":"no_project"}})
    }

    #[test]
    fn start_crosses_the_paired_hub_with_the_exact_note_and_key() {
        let answer = Answer::result(
            json!({"schemaVersion":1,"receipt":null,"place":null,"conversation":null}),
        );
        let response = [ack(), wire::encode_answer(&answer).unwrap()].concat();
        let mut stream = Duplex::new(response, End::Closed);
        assert_eq!(
            on_stream(&mut stream, "paired-phone", input(), Ask::Start).unwrap(),
            answer
        );
        let mut sent = stream.written.as_slice();
        let hello = dure_hub_protocol::hello::read_hello(&mut sent).unwrap();
        assert_eq!(hello.request, HubRequest::AgentSpawnStartV1);
        assert_eq!(wire::read_request(&mut sent, Ask::Start).unwrap(), input());
        assert!(sent.is_empty());
    }

    #[test]
    fn a_missing_start_reply_is_unknown_and_does_not_send_a_fallback() {
        for end in [End::Closed, End::Dropped] {
            let mut stream = Duplex::new(ack(), end);
            assert!(on_stream(&mut stream, "paired-phone", input(), Ask::Start).is_err());
            let mut sent = stream.written.as_slice();
            assert_eq!(
                dure_hub_protocol::hello::read_hello(&mut sent)
                    .unwrap()
                    .request,
                HubRequest::AgentSpawnStartV1
            );
            assert_eq!(wire::read_request(&mut sent, Ask::Start).unwrap(), input());
            assert!(sent.is_empty(), "no replacement key or old launch request");
        }
    }

    #[test]
    fn queue_requests_frame_cleanly_and_keep_lost_replies_as_errors() {
        let cases = [
            (
                Ask::QueueList,
                HubRequest::AgentSpawnQueueListV1,
                json!({"schemaVersion": 1}),
            ),
            (
                Ask::QueueGet,
                HubRequest::AgentSpawnQueueGetV1,
                json!({"schemaVersion": 1, "queueId": "queue-abc"}),
            ),
            (
                Ask::QueueStartNow,
                HubRequest::AgentSpawnQueueStartNowV1,
                json!({"schemaVersion": 1, "queueId": "queue-abc"}),
            ),
            (
                Ask::QueueReorder,
                HubRequest::AgentSpawnQueueReorderV1,
                json!({"schemaVersion": 1, "queueId": "queue-abc", "move": "first"}),
            ),
            (
                Ask::QueueRemove,
                HubRequest::AgentSpawnQueueRemoveV1,
                json!({"schemaVersion": 1, "queueId": "queue-abc"}),
            ),
            (
                Ask::QueueUndo,
                HubRequest::AgentSpawnQueueUndoV1,
                json!({"schemaVersion": 1, "idempotencyKey": "undo-1", "undoToken": "undo-tok"}),
            ),
        ];
        for (ask, expected_request, body) in cases {
            let answer = Answer::result(json!({"schemaVersion": 1}));
            let response = [ack(), wire::encode_answer(&answer).unwrap()].concat();
            let mut stream = Duplex::new(response, End::Closed);
            assert_eq!(
                on_stream(&mut stream, "paired-phone", body.clone(), ask).unwrap(),
                answer
            );
            let mut sent = stream.written.as_slice();
            let hello = dure_hub_protocol::hello::read_hello(&mut sent).unwrap();
            assert_eq!(hello.request, expected_request);
            assert_eq!(wire::read_request(&mut sent, ask).unwrap(), body);
            assert!(sent.is_empty());

            let mut dropped = Duplex::new(ack(), End::Dropped);
            assert!(on_stream(&mut dropped, "paired-phone", body, ask).is_err());
        }
    }
}
