//! The person's answer from their own paired phone (#3460).
//!
//! What a phone shows is what the backend holds; the main window adds only the
//! names the person knows the provider, the account and the asking Agent by
//! ([`folder_question_names`]). The hub serves the questions to this home's
//! paired phones and brings an answer back here, with no window in between.
//! It counts only for the start that waits now, and trust is written as for
//! the card's own answer, once the phone is still allowed to.
//!
//! A start can wait on a server too (#4448). Its question names the server, as the
//! main window calls it, and this app signs the answer for that server alone
//! (`super::server`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, FolderQuestionServer, HubFolderAnswerResult,
    HubFolderQuestion,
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

use super::server::give_from_phone;
use super::{give, held_questions, main_window_only, FolderQuestion, HERE};
use crate::dure_backend_transport::DureBackendTransportState;
use crate::hub::commands::HubState;
use crate::hub::desktop_host::wait_for;
use crate::hub::HostHubFailure;

/// The most questions the main window names at once: more than a phone is ever
/// shown.
const MAX_NAMED: usize = 64;

/// What the person calls the provider, the account, the Agent that asked and the
/// server the start waits on. No server: it waits on this computer.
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
    #[serde(default)]
    server: Option<FolderQuestionServer>,
}

/// A start that waits: the backend profile that reaches it, and its operation. A
/// server names its starts itself, so two places can have one of the same name.
type Start = (String, String);

/// What the main window said last. Nothing until it has said anything, and then
/// no phone is asked.
static NAMED: Mutex<BTreeMap<Start, QuestionNames>> = Mutex::new(BTreeMap::new());

/// The starts that go on since a phone's answer: their questions are answered,
/// whatever an older read says, until each has gone on or failed to.
static GOING_ON: Mutex<BTreeSet<Start>> = Mutex::new(BTreeSet::new());

/// What each place that has a named question held when it was read last, by its
/// backend profile, with the number of that reading. Locked after [`NAMED`], which
/// says what places there are, and that after [`GOING_ON`].
static HELD: Mutex<BTreeMap<String, (u64, Value)>> = Mutex::new(BTreeMap::new());

/// Numbers the readings, so an older one never lands after a newer one. Each place
/// is read on its own: a server that is slow to answer holds up no other.
static READINGS: AtomicU64 = AtomicU64::new(0);

/// Tells the main window what the starts a phone let go on came to.
const TRUSTED_EVENT: &str = "folder-trust://from-phone";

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
    let names = by_start(names);
    let places: BTreeSet<String> = names.keys().map(|(place, _)| place.clone()).collect();
    let app = window.app_handle();
    {
        // The main window reads the same lists: where it has none to name, no
        // backend is asked.
        let mut named = lock(&NAMED);
        lock(&HELD).retain(|place, _| places.contains(place));
        *named = names;
    }
    hand_over(app, &lock(&GOING_ON));
    for place in places {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { publish(&app, &place).await });
    }
    Ok(())
}

fn by_start(names: Vec<QuestionNames>) -> BTreeMap<Start, QuestionNames> {
    let place = |named: &QuestionNames| match &named.server {
        Some(server) => server.id.clone(),
        None => HERE.to_owned(),
    };
    names
        .into_iter()
        .map(|named| ((place(&named), named.operation_id.clone()), named))
        .collect()
}

/// Reads what waits at `place` now, and hands the hub every question. Where they
/// can't be read, the phones keep the last ones: an answer to one that is over
/// changes nothing, and the main window names them again once its own reading is
/// back. It names none of a server that is out of reach.
async fn publish<R: Runtime>(app: &AppHandle<R>, place: &str) {
    match read(app, place).await {
        Ok(_) => hand_over(app, &lock(&GOING_ON)),
        Err(error) => {
            eprintln!("[folder trust] the questions for a phone were not read: {error}");
        }
    }
}

/// What waits at `place` now. The phones are shown it from then on.
async fn read<R: Runtime>(app: &AppHandle<R>, place: &str) -> Result<Value, String> {
    let reading = READINGS.fetch_add(1, Ordering::Relaxed);
    let held = held_questions(app, place).await?;
    let named = lock(&NAMED);
    if named.keys().any(|(named, _)| named == place) {
        keep(&mut lock(&HELD), place, reading, &held);
    }
    Ok(held)
}

fn keep(kept: &mut BTreeMap<String, (u64, Value)>, place: &str, reading: u64, held: &Value) {
    if kept.get(place).is_none_or(|(last, _)| *last < reading) {
        kept.insert(place.to_owned(), (reading, held.clone()));
    }
}

/// `going_on` stays locked meanwhile, so what is handed over last is newest.
fn hand_over<R: Runtime>(app: &AppHandle<R>, going_on: &BTreeSet<Start>) {
    if let Some(state) = app.try_state::<HubState>() {
        let named = lock(&NAMED);
        let questions = asked_now(&lock(&HELD), &named, going_on);
        drop(named);
        state
            .screen
            .publish_folder_questions(&state.folder_questions, questions);
    }
}

/// Every question a phone is shown: the computer's own, then the servers'.
fn asked_now(
    kept: &BTreeMap<String, (u64, Value)>,
    named: &BTreeMap<Start, QuestionNames>,
    going_on: &BTreeSet<Start>,
) -> Vec<HubFolderQuestion> {
    let mut places: Vec<_> = kept.iter().collect();
    places.sort_by_key(|(place, _)| *place != HERE);
    places
        .into_iter()
        .flat_map(|(place, (_, held))| {
            let mut questions = described(place, held, named);
            questions
                .retain(|asked| !going_on.contains(&(place.clone(), asked.operation_id.clone())));
            questions
        })
        .collect()
}

fn lock<T>(kept: &Mutex<T>) -> MutexGuard<'_, T> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The starts that `held` lists at `place`. One on a server is left out until the
/// main window has named the server: its folder means nothing without it.
fn described(
    place: &str,
    held: &Value,
    named: &BTreeMap<Start, QuestionNames>,
) -> Vec<HubFolderQuestion> {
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
            let names = named.get(&(place.to_owned(), operation_id.clone()));
            let server = names.and_then(|names| names.server.clone());
            if place != HERE && server.is_none() {
                return None;
            }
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
                server,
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

/// The phone is still paired, and the person still lets it answer for them.
fn still_may(
    dure_home: &Path,
    phone: &AnsweringPhone,
    permission: &PhonePermission,
) -> Result<(), String> {
    permission.to_write().map_err(|_| ENDED.to_owned())?;
    may_answer(dure_home, phone)
}

/// The starts in `held`, without the names that only a phone is shown.
fn waiting(held: &Value) -> Vec<HubFolderQuestion> {
    described(HERE, held, &BTreeMap::new())
}

/// The start that waits for exactly what the phone showed. One whose account is
/// gone can't be trusted.
fn asked_about<'a>(
    waiting: &'a [HubFolderQuestion],
    answer: &FolderAnswer,
) -> Option<&'a HubFolderQuestion> {
    waiting
        .iter()
        .find(|asked| {
            asked.operation_id == answer.operation_id
                && asked.folder == answer.folder
                && asked.provider_id == answer.provider_id
                && asked.account == answer.account
        })
        .filter(|asked| !(answer.trust && asked.account_gone))
}

/// The start `asked`, and the others that wait in the same place for the same
/// provider and account: once the folder is trusted, the backend there reads the
/// provider's record for each, and one it doesn't trust keeps waiting.
fn may_go_on(waiting: &[HubFolderQuestion], asked: &HubFolderQuestion) -> Vec<String> {
    let others = waiting.iter().filter(|other| {
        other.operation_id != asked.operation_id
            && !other.account_gone
            && other.provider_id == asked.provider_id
            && other.account == asked.account
    });
    std::iter::once(asked)
        .chain(others)
        .map(|start| start.operation_id.clone())
        .collect()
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
    let waiting = waiting(held);
    let Some(asked) = asked_about(&waiting, answer) else {
        return Ok(Answered::Stale);
    };
    let still_may = || still_may(dure_home, phone, permission);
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
    let mut starts = may_go_on(&waiting, asked);
    starts.retain(|start| {
        *start == asked.operation_id
            || waiting
                .iter()
                .any(|other| other.operation_id == *start && trusted_now(&other.folder))
    });
    Ok(Answered::Trusted(starts))
}

async fn settle<R: Runtime>(
    app: &AppHandle<R>,
    (place, operation): (&str, &str),
    outcome: &str,
) -> Result<Value, String> {
    let backend = app
        .try_state::<DureBackendTransportState>()
        .ok_or("this app has no backend")?;
    backend
        .request_result(
            place,
            "agent_spawn.folder_question.settle",
            json!({ "schemaVersion": 1, "operationId": operation, "outcome": outcome }),
            None,
        )
        .await
        .map_err(|error| error.code().to_owned())
}

/// Lets the starts at `place` go on, and tells the main window what each came to:
/// it lists the Agents and says what failed, as after its own card's answer.
async fn go_on<R: Runtime>(app: AppHandle<R>, place: String, starts: Vec<String>, mut told: Value) {
    let mut receipts = Vec::with_capacity(starts.len());
    for start in starts {
        let settled = settle(&app, (&place, &start), "go_on").await;
        lock(&GOING_ON).remove(&(place.clone(), start.clone()));
        receipts.push(match settled {
            Ok(mut settled) => settled["receipt"].take(),
            Err(error) => {
                eprintln!("[folder trust] {start} did not go on: {error}");
                Value::Null
            }
        });
        publish(&app, &place).await;
    }
    told["receipts"] = Value::Array(receipts);
    if let Err(error) = app.emit_to("main", TRUSTED_EVENT, told) {
        eprintln!("[folder trust] the window was not told of a phone's answer: {error}");
    }
}

/// The folder is trusted: the phones ask about `starts` no more, and they go on.
/// A launch may take longer than a phone waits: it follows the agent in its list.
fn trusted<R: Runtime>(
    app: &AppHandle<R>,
    held: &Value,
    answer: &FolderAnswer,
    phone: &AnsweringPhone,
    starts: Vec<String>,
) {
    let place = answer.server.clone().unwrap_or_else(|| HERE.to_owned());
    {
        // Gone from the phones before this one hears of it, so a question that
        // comes back is one that waits again.
        let mut going_on = lock(&GOING_ON);
        going_on.extend(starts.iter().map(|start| (place.clone(), start.clone())));
        hand_over(app, &going_on);
    }
    let told = json!({
        "agentName": agent_name(held, &answer.operation_id),
        "folder": answer.folder,
        "provider": answer.provider_id,
        "phone": phone.label,
        "server": answer.server,
    });
    tauri::async_runtime::spawn(go_on(app.clone(), place, starts, told));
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

/// What a server refuses a phone's answer with where the folder isn't what it was
/// when Dure asked. Going on makes the start ask again, about the folder as it is.
const FOLDER_CHANGED: &str = "folder_trust_folder_changed";

/// The person's answer on their phone about a start that waits on `server`. The
/// server takes it only signed, and judges the folder itself.
async fn answer_on_server<R: Runtime>(
    app: AppHandle<R>,
    server: String,
    answer: FolderAnswer,
    phone: AnsweringPhone,
    permission: PhonePermission,
    dure_home: PathBuf,
) -> Result<FolderAnswerOutcome, String> {
    let held = read(&app, &server).await?;
    let waiting = waiting(&held);
    let Some(asked) = asked_about(&waiting, &answer) else {
        hand_over(&app, &lock(&GOING_ON));
        return Ok(FolderAnswerOutcome::Stale);
    };
    let may = || still_may(&dure_home, &phone, &permission);
    may()?;
    let start = (server.as_str(), asked.operation_id.as_str());
    if !answer.trust {
        let ended = settle(&app, start, "end").await;
        publish(&app, &server).await;
        return ended.map(|_| FolderAnswerOutcome::Ended);
    }
    let question = FolderQuestion {
        folder: asked.folder.clone(),
        provider: asked.provider_id.clone(),
        account: asked.account.clone(),
    };
    // Why it may not is what the phone's outcome goes by, as for this computer.
    let may = || may().map_err(|why| HostHubFailure::new(&why, why.clone()));
    let given = give_from_phone(&app, &server, &asked.operation_id, question, may).await;
    match given {
        Ok(()) => {
            trusted(&app, &held, &answer, &phone, may_go_on(&waiting, asked));
            Ok(FolderAnswerOutcome::Trusted)
        }
        Err(refused) if refused.code == FOLDER_CHANGED => {
            settle(&app, start, "go_on").await?;
            publish(&app, &server).await;
            Ok(FolderAnswerOutcome::Stale)
        }
        Err(refused) => Err(refused.code),
    }
}

impl<R: Runtime> AppFolderAnswers<R> {
    fn answer_now(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> Result<FolderAnswerOutcome, String> {
        let app = self.app.clone();
        let (dure_home, _) = crate::app_home::app_root_resolution()?;
        if let Some(server) = answer.server.clone() {
            let (answer, phone) = (answer.clone(), phone.clone());
            let permission = permission.clone();
            let answered = async move {
                answer_on_server(app, server, answer, phone, permission, dure_home)
                    .await
                    .map_err(failure)
            };
            return match wait_for(ROUND_TRIP_DEADLINE, answered) {
                // It may still take effect: the phone reads the questions again
                // and sees what became of it.
                Err(late) if late.code == BackendFailure::deadline_exceeded().code => {
                    Ok(FolderAnswerOutcome::Stale)
                }
                answered => answered.map_err(|failure| failure.code),
            };
        }
        let held = wait_for(ROUND_TRIP_DEADLINE, async move {
            read(&app, HERE).await.map_err(failure)
        })
        .map_err(|failure| failure.code)?;
        let home = dirs::home_dir().ok_or("home directory is unavailable")?;
        let app = self.app.clone();
        match answered((&dure_home, &home), &held, answer, phone, permission)? {
            Answered::Stale => {
                hand_over(&app, &lock(&GOING_ON));
                Ok(FolderAnswerOutcome::Stale)
            }
            Answered::Trusted(starts) => {
                trusted(&app, &held, answer, phone, starts);
                Ok(FolderAnswerOutcome::Trusted)
            }
            Answered::End(start) => {
                wait_for(ROUND_TRIP_DEADLINE, async move {
                    let ended = settle(&app, (HERE, &start), "end").await;
                    publish(&app, HERE).await;
                    ended.map_err(failure)
                })
                .map_err(|failure| failure.code)?;
                Ok(FolderAnswerOutcome::Ended)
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
        let outcome = self.answer_now(answer, phone, permission);
        HubFolderAnswerResult::new(outcome.unwrap_or_else(|error| {
            // The phone has its own words for an answer that failed.
            eprintln!("[folder trust] a phone's answer failed: {error}");
            if error == NOT_ALLOWED {
                FolderAnswerOutcome::PhoneNotAllowed
            } else {
                FolderAnswerOutcome::Refused
            }
        }))
    }
}

#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
