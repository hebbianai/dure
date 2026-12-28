//! One press on an open chat's load line. The phone only sends this command
//! after the computer offered it on that agent's watch.
use crate::{CommandError, hub_conversation};
use dure_hub_protocol::agent_context::{self, ContextOutcome, ContextRequest, ContextResult};
use dure_hub_protocol::hello::HubRequest;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Input {
    box_id: String,
    agent_id: String,
    request: ContextRequest,
}

#[tauri::command]
pub async fn hub_agent_context(
    app: tauri::AppHandle,
    id: String,
    input: Input,
) -> Result<ContextResult, CommandError> {
    let request = HubRequest::AgentContextV1 {
        box_id: input.box_id,
        agent_id: input.agent_id,
        request: input.request,
    };
    hub_conversation::exchange(&app, &id, move |stream, token| {
        hub_conversation::write_on_stream(stream, token, request, agent_context::read, |_| {
            ContextResult::new(ContextOutcome::Unknown)
        })
    })
    .await
}
