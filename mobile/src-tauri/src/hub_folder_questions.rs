//! Whether a provider may trust the folder an agent waits to start in,
//! answered from this phone (#3460).
//!
//! The computer lists the questions in its catalog
//! (`HubProbe::folder_questions`) and takes an answer where it says
//! `folder_answer`. The screen checks the owner before it trusts; this only
//! carries the answer and its result.

use crate::hub_conversation::with_stream;
use crate::hub_key_asks::answer_on_stream;
use crate::CommandError;
use dure_hub_protocol::folder_question::{
    self, FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult,
};
use dure_hub_protocol::hello::HubRequest;
use serde::Deserialize;

/// The question an answer is for, as the screen showed it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderAnswerInput {
    operation_id: String,
    folder: String,
    provider_id: String,
    account: Option<String>,
    /// The server the start waits on, by the ID the computer gave it.
    server: Option<String>,
    trust: bool,
}

fn folder_answer_request(input: FolderAnswerInput) -> HubRequest {
    HubRequest::FolderAnswerV1 {
        answer: FolderAnswer {
            operation_id: input.operation_id,
            folder: input.folder,
            provider_id: input.provider_id,
            account: input.account,
            server: input.server,
            trust: input.trust,
        },
    }
}

/// Trust the folder, or end the start, on the computer behind `id`. The screen
/// has checked the owner for a Trust before it calls this.
#[tauri::command]
pub async fn hub_folder_answer(
    app: tauri::AppHandle,
    id: String,
    input: FolderAnswerInput,
) -> Result<HubFolderAnswerResult, CommandError> {
    let request = folder_answer_request(input);
    with_stream(&app, &id, move |mut stream, token| {
        let heard = answer_on_stream(&mut stream, token, request, folder_question::read)?;
        Ok(heard.unwrap_or_else(|| HubFolderAnswerResult::new(FolderAnswerOutcome::Unknown)))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What the screen sends is the shared vector's request.
    #[test]
    fn the_answer_is_the_shared_vectors_request() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/folder-question-v1.json"
        ))
        .unwrap();
        for (questions, request) in [
            ("folder_questions", "request"),
            ("server_folder_questions", "server_request"),
        ] {
            let asked = &vector["catalog"][questions][0];
            let input = serde_json::from_value(json!({
                "operationId": asked["operation_id"], "folder": asked["folder"],
                "providerId": asked["provider_id"], "account": asked["account"],
                "server": asked["server"]["id"], "trust": true,
            }))
            .unwrap();
            assert_eq!(
                serde_json::to_value(folder_answer_request(input)).unwrap(),
                vector[request]
            );
        }
    }
}
