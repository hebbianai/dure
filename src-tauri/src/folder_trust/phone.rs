//! The person's answer from their own paired phone (#3460).
//!
//! What a phone shows is what the backend holds; the main window adds only the
//! names the person knows the provider, the account and the asking Agent by
//! ([`folder_question_names`]). The hub serves the questions to this home's
//! paired phones and brings an answer back here, with no window in between.
//! It counts only for the start that waits now, and trust is written as for
//! the card's own answer, once the phone is still allowed to.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult, HubFolderQuestion,
};
use dure_phone_hub::agent_chat::BackendFailure;
use dure_phone_hub::folder_questions::{AnsweringPhone, FolderAnswers};
use dure_phone_hub::permission::{PhonePermission, ENDED};
use dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE;
use dure_provider_profile::TrustAnsweredOn;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager as _, Runtime};

use super::{give, held_questions, main_window_only, FolderQuestion};
use crate::dure_backend_transport::DureBackendTransportState;
use crate::hub::commands::HubState;
use crate::hub::desktop_host::wait_for;

/// The most questions the main window names at once: more than a phone is ever
/// shown.
const MAX_NAMED: usize = 64;

/// What the person calls the provider, the account and the Agent that asked.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QuestionNames {
    operation_id: String,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    asked_by: Option<String>,
}

/// What the main window said last, by operation. Nothing until it has said
/// anything, and then no phone is asked.
static NAMED: Mutex<BTreeMap<String, QuestionNames>> = Mutex::new(BTreeMap::new());

/// Held while the questions are read and handed to the hub, so an older read
/// never lands after a newer one.
static PUBLISHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The main window's names for the questions that wait, each time they change.
#[tauri::command]
pub(crate) async fn folder_question_names<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    names: Vec<QuestionNames>,
) -> Result<(), String> {
    main_window_only(&window, "folder_question_names")?;
    if names.len() > MAX_NAMED {
        return Err(format!(
            "folder_question_names_invalid: at most {MAX_NAMED} questions"
        ));
    }
    let names = names
        .into_iter()
        .map(|named| (named.operation_id.clone(), named));
    *NAMED.lock().unwrap_or_else(PoisonError::into_inner) = names.collect();
    publish(window.app_handle()).await;
    Ok(())
}

/// Hands the hub every question that waits now.
async fn publish<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<HubState>() else {
        return;
    };
    let _publishing = PUBLISHING.lock().await;
    let named = NAMED.lock().unwrap_or_else(PoisonError::into_inner).clone();
    // The main window reads the same list: where it has none to name, the
    // backend isn't asked.
    let questions = if named.is_empty() {
        Vec::new()
    } else {
        match held_questions(app).await {
            Ok(held) => described(&held, &named),
            Err(error) => {
                eprintln!("[folder trust] the questions for a phone were not read: {error}");
                Vec::new()
            }
        }
    };
    state
        .screen
        .publish_folder_questions(&state.folder_questions, questions);
}

fn described(held: &Value, named: &BTreeMap<String, QuestionNames>) -> Vec<HubFolderQuestion> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    // An Agent the window doesn't list is still somebody who asked.
    let asker = |parent: &Value| {
        ["agentId", "leadAgentId", "sessionId"]
            .iter()
            .find_map(|id| text(&parent[*id]))
    };
    held["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asked| {
            let operation_id = text(&asked["operationId"])?;
            let names = named.get(&operation_id);
            Some(HubFolderQuestion {
                folder: text(&asked["folder"])?,
                provider_id: text(&asked["providerId"])?,
                provider_name: names.and_then(|names| names.provider.clone()),
                account: text(&asked["account"]),
                account_name: names.and_then(|names| names.account.clone()),
                agent_name: text(&asked["agentName"])?,
                asked_by: names
                    .and_then(|names| names.asked_by.clone())
                    .or_else(|| asker(&asked["parent"])),
                account_gone: asked["accountGone"] != json!(false),
                operation_id,
            })
        })
        .collect()
}

/// What a phone's answer comes to.
#[derive(Debug, PartialEq, Eq)]
enum Answered {
    /// No start waits for it: nothing changed.
    Stale,
    /// Trust is written. These starts may go on, the one asked about first.
    Trusted(Vec<String>),
    /// This start is to end.
    End(String),
}

/// Trusts the folder where the answer says so and the start still waits for
/// exactly what the phone showed.
fn answered(
    (dure_home, home): (&Path, &Path),
    held: &Value,
    answer: &FolderAnswer,
    phone: &AnsweringPhone,
    permission: &PhonePermission,
) -> Result<Answered, String> {
    let waiting = described(held, &BTreeMap::new());
    let asked = waiting.iter().find(|asked| {
        asked.operation_id == answer.operation_id
            && asked.folder == answer.folder
            && asked.provider_id == answer.provider_id
            && asked.account == answer.account
    });
    let Some(asked) = asked.filter(|asked| !(answer.trust && asked.account_gone)) else {
        return Ok(Answered::Stale);
    };
    let may_write = || permission.to_write().map_err(|_| ENDED.to_owned());
    if !answer.trust {
        return may_write().map(|()| Answered::End(asked.operation_id.clone()));
    }
    let question = FolderQuestion {
        folder: asked.folder.clone(),
        provider: asked.provider_id.clone(),
        account: asked.account.clone(),
    };
    let on = TrustAnsweredOn::Phone {
        name: phone.label.clone(),
        device_id: phone.device_id.clone(),
    };
    give(dure_home, home, held, question, on, may_write)?;
    // The backend reads the provider's record for each of them, and goes on
    // only where that trusts its folder now.
    let others = waiting.iter().filter(|other| {
        other.operation_id != asked.operation_id
            && !other.account_gone
            && other.provider_id == asked.provider_id
            && other.account == asked.account
    });
    Ok(Answered::Trusted(
        std::iter::once(asked)
            .chain(others)
            .map(|start| start.operation_id.clone())
            .collect(),
    ))
}

async fn settle<R: Runtime>(
    app: &AppHandle<R>,
    operation: &str,
    outcome: &str,
) -> Result<Value, String> {
    let backend = app
        .try_state::<DureBackendTransportState>()
        .ok_or("this app has no backend")?;
    backend
        .request_result(
            "local",
            "agent_spawn.folder_question.settle",
            json!({ "schemaVersion": 1, "operationId": operation, "outcome": outcome }),
            None,
        )
        .await
        .map_err(|error| error.code().to_owned())
}

fn failure(code: String) -> BackendFailure {
    BackendFailure {
        message: code.clone(),
        code,
    }
}

/// This app answers its hub's phones.
pub(crate) struct AppFolderAnswers<R: Runtime> {
    pub(crate) app: AppHandle<R>,
}

impl<R: Runtime> AppFolderAnswers<R> {
    fn answer_now(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> Result<HubFolderAnswerResult, String> {
        let app = self.app.clone();
        let held = wait_for(ROUND_TRIP_DEADLINE, async move {
            held_questions(&app).await.map_err(failure)
        })
        .map_err(|failure| failure.code)?;
        let home = dirs::home_dir().ok_or("home directory is unavailable")?;
        let (dure_home, _) = crate::app_home::app_root_resolution()?;
        let app = self.app.clone();
        match answered((&dure_home, &home), &held, answer, phone, permission)? {
            Answered::Stale => {
                tauri::async_runtime::spawn(async move { publish(&app).await });
                Ok(HubFolderAnswerResult::new(FolderAnswerOutcome::Stale))
            }
            Answered::Trusted(starts) => {
                // A launch may take longer than a phone waits: it follows the
                // agent in its list.
                tauri::async_runtime::spawn(async move {
                    for start in starts {
                        if let Err(error) = settle(&app, &start, "go_on").await {
                            eprintln!("[folder trust] {start} did not go on: {error}");
                        }
                    }
                    publish(&app).await;
                });
                Ok(HubFolderAnswerResult::new(FolderAnswerOutcome::Trusted))
            }
            Answered::End(start) => {
                wait_for(ROUND_TRIP_DEADLINE, async move {
                    let ended = settle(&app, &start, "end").await;
                    publish(&app).await;
                    ended.map_err(failure)
                })
                .map_err(|failure| failure.code)?;
                Ok(HubFolderAnswerResult::new(FolderAnswerOutcome::Ended))
            }
        }
    }
}

impl<R: Runtime> FolderAnswers for AppFolderAnswers<R> {
    fn answer(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> HubFolderAnswerResult {
        self.answer_now(answer, phone, permission)
            .unwrap_or_else(|error| {
                // The phone has its own words for an answer that failed.
                eprintln!("[folder trust] a phone's answer failed: {error}");
                HubFolderAnswerResult::new(FolderAnswerOutcome::Refused)
            })
    }
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
