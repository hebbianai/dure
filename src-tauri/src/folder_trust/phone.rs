//! The person's answer from their own paired phone (#3460).
//!
//! What a phone shows is what the backend holds; the main window adds only the
//! names the person knows the provider, the account and the asking Agent by
//! ([`folder_question_names`]). The hub serves the questions to this home's
//! paired phones and brings an answer back here, with no window in between.
//! It counts only for the start that waits now, and trust is written as for
//! the card's own answer, once the phone is still allowed to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult, HubFolderQuestion,
};
use dure_phone_hub::agent_chat::BackendFailure;
use dure_phone_hub::devices::{DeviceRegistry, HOME_DIRECTORY};
use dure_phone_hub::folder_questions::{AnsweringPhone, FolderAnswers};
use dure_phone_hub::identity::DeviceToken;
use dure_phone_hub::permission::{PhonePermission, ENDED};
use dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE;
use dure_provider_profile::{workspace_trusted, AnsweredPhone};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter as _, Manager as _, Runtime};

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

/// The starts that go on since a phone's answer: their questions are answered,
/// whatever an older read says, until each has gone on or failed to.
static GOING_ON: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Tells the main window what the starts a phone let go on came to.
const TRUSTED_EVENT: &str = "folder-trust://from-phone";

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
    *lock(&NAMED) = names.collect();
    publish(window.app_handle()).await;
    Ok(())
}

/// Hands the hub every question that waits now. Where they can't be read, the
/// phones keep the last ones: an answer to one that is over changes nothing,
/// and the main window names them again once its own reading is back.
async fn publish<R: Runtime>(app: &AppHandle<R>) {
    let _publishing = PUBLISHING.lock().await;
    // The main window reads the same list: where it has none to name, the
    // backend isn't asked.
    let unnamed = lock(&NAMED).is_empty();
    let held = if unnamed {
        Value::Null
    } else {
        match held_questions(app).await {
            Ok(held) => held,
            Err(error) => {
                eprintln!("[folder trust] the questions for a phone were not read: {error}");
                return;
            }
        }
    };
    hand_over(app, &held, &lock(&GOING_ON));
}

fn hand_over<R: Runtime>(app: &AppHandle<R>, held: &Value, going_on: &BTreeSet<String>) {
    if let Some(state) = app.try_state::<HubState>() {
        let questions = still_asked(described(held, &lock(&NAMED)), going_on);
        state
            .screen
            .publish_folder_questions(&state.folder_questions, questions);
    }
}

fn still_asked(
    mut questions: Vec<HubFolderQuestion>,
    going_on: &BTreeSet<String>,
) -> Vec<HubFolderQuestion> {
    questions.retain(|asked| !going_on.contains(&asked.operation_id));
    questions
}

fn lock<T>(kept: &Mutex<T>) -> MutexGuard<'_, T> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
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
                schedule: text(&asked["schedule"]["name"]),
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

/// Why a phone's answer changes nothing where the person hasn't allowed it to
/// answer for them.
const NOT_ALLOWED: &str = "This phone may not answer for the person yet";

/// Whether the person has allowed `phone` to answer for them. The hub refuses it
/// first; this app looks at its own list again right before it writes.
fn may_answer(dure_home: &Path, phone: &AnsweringPhone) -> Result<(), String> {
    let phones = DeviceRegistry::new(&dure_home.join(HOME_DIRECTORY)).load();
    let phones = phones.map_err(|error| error.to_string())?;
    let allowed =
        |one: &DeviceToken| one.device_id == phone.device_id && one.answers_allowed_at_ms.is_some();
    let allowed = phones.iter().any(allowed);
    allowed.then_some(()).ok_or_else(|| NOT_ALLOWED.to_owned())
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
    let still_may = || {
        permission.to_write().map_err(|_| ENDED.to_owned())?;
        may_answer(dure_home, phone)
    };
    if !answer.trust {
        return still_may().map(|()| Answered::End(asked.operation_id.clone()));
    }
    let question = FolderQuestion {
        folder: asked.folder.clone(),
        provider: asked.provider_id.clone(),
        account: asked.account.clone(),
    };
    let phone = AnsweredPhone {
        name: phone.label.clone(),
        device_id: phone.device_id.clone(),
    };
    give(dure_home, home, held, question, Some(phone), still_may)?;
    // Those whose folder this trusts too. The phones go on asking about the
    // rest, and the backend reads the provider's record again for each.
    let profile = match &asked.account {
        None => home.to_path_buf(),
        Some(account) => dure_home.join("accounts").join(account),
    };
    let trusted_now = |folder: &str| {
        workspace_trusted(&asked.provider_id, &profile, Path::new(folder)) == Some(Ok(true))
    };
    let others = waiting.iter().filter(|other| {
        other.operation_id != asked.operation_id
            && !other.account_gone
            && other.provider_id == asked.provider_id
            && other.account == asked.account
            && trusted_now(&other.folder)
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

/// Lets the starts go on, and tells the main window what each came to: it lists
/// the Agents and says what failed, as after its own card's answer.
async fn go_on<R: Runtime>(app: AppHandle<R>, starts: Vec<String>, mut told: Value) {
    let mut receipts = Vec::with_capacity(starts.len());
    for start in starts {
        let settled = settle(&app, &start, "go_on").await;
        lock(&GOING_ON).remove(&start);
        receipts.push(match settled {
            Ok(mut settled) => settled["receipt"].take(),
            Err(error) => {
                eprintln!("[folder trust] {start} did not go on: {error}");
                Value::Null
            }
        });
        publish(&app).await;
    }
    told["receipts"] = Value::Array(receipts);
    if let Err(error) = app.emit_to("main", TRUSTED_EVENT, told) {
        eprintln!("[folder trust] the window was not told of a phone's answer: {error}");
    }
}

fn agent_name<'a>(held: &'a Value, operation: &str) -> &'a Value {
    held["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asked| asked["operationId"] == json!(operation))
        .map_or(&Value::Null, |asked| &asked["agentName"])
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
                {
                    // Gone from the phones before this one hears of it, so a
                    // question that comes back is one that waits again.
                    let mut going_on = lock(&GOING_ON);
                    going_on.extend(starts.iter().cloned());
                    hand_over(&app, &held, &going_on);
                }
                // A launch may take longer than a phone waits: it follows the
                // agent in its list.
                let question = json!({
                    "agentName": agent_name(&held, &answer.operation_id),
                    "folder": answer.folder,
                    "provider": answer.provider_id,
                    "phone": phone.label,
                });
                tauri::async_runtime::spawn(go_on(app, starts, question));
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
                HubFolderAnswerResult::new(if error == NOT_ALLOWED {
                    FolderAnswerOutcome::PhoneNotAllowed
                } else {
                    FolderAnswerOutcome::Refused
                })
            })
    }
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
