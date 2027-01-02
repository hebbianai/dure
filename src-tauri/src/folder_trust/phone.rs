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
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, FolderQuestionServer, HubFolderAnswerResult,
    HubFolderQuestion, MAX_FOLDER_QUESTIONS,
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
use crate::dure_backend_transport::{DureBackendTransportState, Wanted};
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
        publish_soon(app, place);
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

/// How long to wait before each further reading of a place that couldn't be read.
const READ_AGAIN: [Duration; 4] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(45),
];

/// The places being read for the names said last: the window says them whenever any
/// of its lists changes, and one server that hangs is still read once at a time.
static SOON: Mutex<BTreeMap<String, Arc<Soon>>> = Mutex::new(BTreeMap::new());

#[derive(Default)]
struct Soon {
    /// The names were said again since the last reading began.
    again: AtomicBool,
    said: tokio::sync::Notify,
}

fn publish_soon<R: Runtime>(app: &AppHandle<R>, place: String) {
    let app = app.clone();
    let reading = place.clone();
    let publish = move || {
        let (app, place) = (app.clone(), reading.clone());
        async move { publish(&app, &place).await }
    };
    if let Some(reading) = read_soon(&SOON, place, publish) {
        tauri::async_runtime::spawn(reading);
    }
}

/// `publish` until it could read, and again where it couldn't, for as long as the
/// main window names questions there: it read them itself, and has no reason to
/// name them anew. None where that goes on already: it reads once more.
fn read_soon<F: Future<Output = bool>>(
    soon: &'static Mutex<BTreeMap<String, Arc<Soon>>>,
    place: String,
    publish: impl Fn() -> F,
) -> Option<impl Future<Output = ()>> {
    let going = {
        let mut places = lock(soon);
        if let Some(going) = places.get(&place) {
            going.again.store(true, Ordering::Release);
            going.said.notify_one();
            return None;
        }
        Arc::clone(places.entry(place.clone()).or_default())
    };
    Some(async move {
        let mut waits = READ_AGAIN.iter();
        loop {
            if going.again.swap(false, Ordering::AcqRel) {
                waits = READ_AGAIN.iter();
            }
            let over = publish().await || !lock(&NAMED).keys().any(|(named, _)| *named == place);
            let wait = {
                let mut places = lock(soon);
                if going.again.load(Ordering::Acquire) {
                    continue;
                }
                let wait = waits.next().filter(|_| !over);
                if wait.is_none() {
                    places.remove(&place);
                }
                wait
            };
            let Some(wait) = wait else { return };
            let _ = tokio::time::timeout(*wait, going.said.notified()).await;
        }
    })
}

/// Reads what waits at `place` now, and hands the hub every question. Where they
/// can't be read, the phones keep the last ones: an answer to one that is over
/// changes nothing. The main window names none of a server that is out of reach.
async fn publish<R: Runtime>(app: &AppHandle<R>, place: &str) -> bool {
    match read(app, place).await {
        Ok(_) => hand_over(app, &lock(&GOING_ON)),
        Err(error) => {
            eprintln!("[folder trust] the questions for a phone were not read: {error}");
            return false;
        }
    }
    true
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

/// Every question a phone is shown: the computer's own, then the servers' in turn,
/// so that one server's many hide none of another's.
fn asked_now(
    kept: &BTreeMap<String, (u64, Value)>,
    named: &BTreeMap<Start, QuestionNames>,
    going_on: &BTreeSet<Start>,
) -> Vec<HubFolderQuestion> {
    let mut asked: Vec<_> = kept
        .iter()
        .flat_map(|(place, (_, held))| {
            let mut told = BTreeSet::new();
            described(place, held, named)
                .into_iter()
                .filter(|asked| {
                    let start = (place.clone(), asked.operation_id.clone());
                    !going_on.contains(&start) && told.insert(start)
                })
                .take(MAX_FOLDER_QUESTIONS)
                .enumerate()
                .map(|(turn, asked)| ((place != HERE).then_some(turn), asked))
                .collect::<Vec<_>>()
        })
        .collect();
    asked.sort_by_key(|(turn, _)| *turn);
    asked.into_iter().map(|(_, asked)| asked).collect()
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
                moves: asked["moves"] == json!(true),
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

/// Whether an answer about a start on a server is about one that the main window
/// names there. This computer's own starts have their own way, never as a server's.
fn named_there(named: &BTreeMap<Start, QuestionNames>, answer: &FolderAnswer) -> bool {
    answer.server.as_ref().is_none_or(|server| {
        server != HERE && named.contains_key(&(server.clone(), answer.operation_id.clone()))
    })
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

/// The starts that a Trust of `asked` lets go on.
#[derive(Debug, Default, PartialEq, Eq)]
struct GoOn {
    /// Their folder is trusted: the one asked about first. Nobody is asked about
    /// them any more.
    trusted: Vec<String>,
    /// They wait for the same provider and account on a server, whose backend reads
    /// the provider's record again for each. Of those whose folder that doesn't
    /// trust, the phones go on asking.
    perhaps: Vec<String>,
}

/// Those on a server, which says of no folder but the one asked about that it is
/// trusted now.
fn go_on_there(waiting: &[HubFolderQuestion], asked: &HubFolderQuestion) -> GoOn {
    let mut starts = GoOn {
        trusted: vec![asked.operation_id.clone()],
        ..GoOn::default()
    };
    for other in same_scope(waiting, asked) {
        let same_folder = other.folder == asked.folder;
        let starts = if same_folder {
            &mut starts.trusted
        } else {
            &mut starts.perhaps
        };
        starts.push(other.operation_id.clone());
    }
    starts
}

/// The other starts that wait in the same place for the same provider and account.
fn same_scope<'a>(
    waiting: &'a [HubFolderQuestion],
    asked: &'a HubFolderQuestion,
) -> impl Iterator<Item = &'a HubFolderQuestion> {
    waiting.iter().filter(move |other| {
        other.operation_id != asked.operation_id
            && !other.account_gone
            && other.provider_id == asked.provider_id
            && other.account == asked.account
    })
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
    let others = same_scope(&waiting, asked).filter(|other| trusted_now(&other.folder));
    Ok(Answered::Trusted(
        std::iter::once(asked)
            .chain(others)
            .map(|start| start.operation_id.clone())
            .collect(),
    ))
}

async fn settle<R: Runtime>(
    app: &AppHandle<R>,
    (place, operation): (&str, &str),
    outcome: &str,
    wanted: Option<&Wanted>,
) -> Result<Value, String> {
    let backend = app
        .try_state::<DureBackendTransportState>()
        .ok_or("this app has no backend")?;
    backend
        .request_result_while(
            place,
            "agent_spawn.folder_question.settle",
            json!({ "schemaVersion": 1, "operationId": operation, "outcome": outcome }),
            None,
            wanted,
        )
        .await
        .map_err(|error| error.code().to_owned())
}

/// Whether a start's receipt says it went on, as the main window reads it
/// (`trustedOutcome`): one can also fail before anything looks at the trust.
fn went_on(receipt: &Value) -> bool {
    ["succeeded", "prompt_delivery_uncertain"]
        .iter()
        .any(|state| receipt["state"] == json!(state))
        || ["active", "completed"]
            .iter()
            .any(|status| receipt["status"] == json!(status))
}

/// Lets the starts at `place` go on, and tells the main window what each came to,
/// after the `receipts` there are: it lists the Agents and says what failed, as
/// after its own card's answer.
async fn go_on<R: Runtime>(
    app: AppHandle<R>,
    place: String,
    starts: GoOn,
    told: Value,
    mut receipts: Vec<Value>,
) {
    for start in starts.trusted.into_iter().chain(starts.perhaps) {
        let settled = settle(&app, (&place, &start), "go_on", None).await;
        let read = read(&app, &place).await;
        {
            // The last list still has the start until a newer one is read.
            let mut going_on = lock(&GOING_ON);
            if read.is_err() && no_longer_waits(&settled) {
                forget(&mut lock(&HELD), &place, &start);
            }
            going_on.remove(&(place.clone(), start.clone()));
            hand_over(&app, &going_on);
        }
        match settled {
            Ok(mut settled) => receipts.push(settled["receipt"].take()),
            Err(error) => {
                eprintln!("[folder trust] {start} did not go on: {error}");
                if not_given(&error) != NotGiven::Over {
                    receipts.push(Value::Null);
                } else if receipts.is_empty() {
                    // Settled by another client, or by this request's first try.
                    // What the others came to says nothing of the one asked about.
                    return;
                }
            }
        }
    }
    tell(&app, told, receipts);
}

/// Whether what a `go_on` came to says that the start waits no more.
fn no_longer_waits(settled: &Result<Value, String>) -> bool {
    match settled {
        Ok(settled) => went_on(&settled["receipt"]),
        Err(code) => not_given(code) == NotGiven::Over,
    }
}

/// [`publish`] after a settle of `start` at `place`: where that is `over` and the
/// place can't be read, its question doesn't come back.
async fn publish_settled<R: Runtime>(app: &AppHandle<R>, (place, start): (&str, &str), over: bool) {
    if !publish(app, place).await && over {
        let going_on = lock(&GOING_ON);
        forget(&mut lock(&HELD), place, start);
        hand_over(app, &going_on);
    }
}

/// Takes the start out of what `place` held: it went on.
fn forget(kept: &mut BTreeMap<String, (u64, Value)>, place: &str, start: &str) {
    let held = kept.get_mut(place).map(|(_, held)| &mut held["questions"]);
    if let Some(questions) = held.and_then(Value::as_array_mut) {
        questions.retain(|asked| asked["operationId"] != json!(start));
    }
}

fn tell<R: Runtime>(app: &AppHandle<R>, mut told: Value, receipts: Vec<Value>) {
    told["receipts"] = Value::Array(receipts);
    if let Err(error) = app.emit_to("main", TRUSTED_EVENT, told) {
        eprintln!("[folder trust] the window was not told of a phone's answer: {error}");
    }
}

/// What the main window hears of the start a phone answered about.
fn told(held: &Value, answer: &FolderAnswer, phone: &AnsweringPhone) -> Value {
    let question = question(held, &answer.operation_id);
    json!({
        "agentName": question["agentName"],
        "moves": question["moves"],
        "folder": answer.folder,
        "provider": answer.provider_id,
        "phone": phone.label,
        "server": answer.server,
    })
}

/// The folder is trusted: `starts` go on. A launch may take longer than a phone
/// waits: it follows the agent in its list. `receipts` are of those that went on.
fn trusted<R: Runtime>(
    app: &AppHandle<R>,
    place: &str,
    starts: GoOn,
    told: Value,
    receipts: Vec<Value>,
) {
    {
        // Gone from the phones before this one hears of it, so a question that
        // comes back is one that waits again.
        let mut going_on = lock(&GOING_ON);
        going_on.extend(
            starts
                .trusted
                .iter()
                .map(|start| (place.to_owned(), start.clone())),
        );
        hand_over(app, &going_on);
    }
    tauri::async_runtime::spawn(go_on(app.clone(), place.to_owned(), starts, told, receipts));
}

fn question<'a>(held: &'a Value, operation: &str) -> &'a Value {
    held["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asked| asked["operationId"] == json!(operation))
        .unwrap_or(&Value::Null)
}

fn failure(code: String) -> BackendFailure {
    BackendFailure {
        private_kinds: None,
        message: code.clone(),
        code,
    }
}

/// This app answers its hub's phones.
pub(crate) struct AppFolderAnswers<R: Runtime> {
    pub(crate) app: AppHandle<R>,
}

/// What to do where a server didn't say that it trusts the folder.
#[derive(Debug, PartialEq, Eq)]
enum NotGiven {
    /// It judged the answer and trusts nothing.
    Refused,
    /// The start doesn't wait for this any more: it was answered elsewhere.
    Over,
    /// The folder isn't what it was when Dure asked. Going on makes the start ask
    /// again, about the folder as it is now.
    Changed,
    /// It got lost on the way, so the server may trust the folder.
    Lost,
}

fn not_given(code: &str) -> NotGiven {
    match code {
        "folder_trust_not_asked" | "agent_spawn_operation_not_found" => NotGiven::Over,
        "folder_trust_folder_changed" => NotGiven::Changed,
        // Refused before it was sent.
        "backend_transport_capability_missing" => NotGiven::Refused,
        // The transport sends once more what got no reply, and each answer is
        // signed anew: the first try counted.
        "folder_trust_answer_used" => NotGiven::Lost,
        _ if code.starts_with("backend_transport_") || code.starts_with("backend_request_") => {
            NotGiven::Lost
        }
        _ => NotGiven::Refused,
    }
}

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
    // Whether the start still waits is not known then.
    let Ok(held) = read(&app, &server).await else {
        return Ok(FolderAnswerOutcome::Unconfirmed);
    };
    let waiting = waiting(&held);
    let Some(asked) = asked_about(&waiting, &answer) else {
        hand_over(&app, &lock(&GOING_ON));
        return Ok(FolderAnswerOutcome::Stale);
    };
    let told = told(&held, &answer, &phone);
    let may = move || still_may(&dure_home, &phone, &permission);
    may()?;
    let start = (server.as_str(), asked.operation_id.as_str());
    if !answer.trust {
        return end(&app, start, may).await;
    }
    let question = FolderQuestion {
        folder: asked.folder.clone(),
        provider: asked.provider_id.clone(),
        account: asked.account.clone(),
    };
    // Why it may not is what the phone's outcome goes by, as for this computer.
    let may = || may().map_err(|why| HostHubFailure::new(&why, why.clone()));
    let given = give_from_phone(&app, &server, &asked.operation_id, question, may).await;
    let mut starts = go_on_there(&waiting, asked);
    let Err(failed) = given else {
        trusted(&app, &server, starts, told, Vec::new());
        return Ok(FolderAnswerOutcome::Trusted);
    };
    let why = not_given(&failed.code);
    if why == NotGiven::Refused {
        return Err(failed.code);
    }
    if why == NotGiven::Over {
        publish(&app, &server).await;
        return Ok(FolderAnswerOutcome::Stale);
    }
    // The backend there reads the provider's record again, so this lets nothing go
    // on that isn't trusted.
    let settled = settle(&app, start, "go_on", None).await;
    publish_settled(&app, start, no_longer_waits(&settled)).await;
    let outcome = after_going_on(&why, &settled);
    if let (FolderAnswerOutcome::Trusted, Ok(mut settled)) = (outcome, settled) {
        starts.trusted.remove(0);
        let receipts = vec![settled["receipt"].take()];
        trusted(&app, &server, starts, told, receipts);
    }
    Ok(outcome)
}

/// What the phone is told where the server didn't confirm the trust (`why`), and the
/// start was let go on to see.
fn after_going_on(why: &NotGiven, settled: &Result<Value, String>) -> FolderAnswerOutcome {
    match settled {
        Ok(settled) if went_on(&settled["receipt"]) => FolderAnswerOutcome::Trusted,
        Ok(_) if *why == NotGiven::Changed => FolderAnswerOutcome::Stale,
        Err(code) if not_given(code) == NotGiven::Over => FolderAnswerOutcome::Stale,
        // The answer can still arrive while its signature counts.
        _ => FolderAnswerOutcome::Unconfirmed,
    }
}

/// Ends the start for as long as the phone may answer so.
async fn end<R: Runtime>(
    app: &AppHandle<R>,
    start: (&str, &str),
    may: impl Fn() -> Result<(), String> + Send + Sync + 'static,
) -> Result<FolderAnswerOutcome, String> {
    let ended = settle(app, start, "end", Some(&move || may().is_ok())).await;
    let ended = after_ending(ended);
    let over = matches!(
        ended,
        Ok(FolderAnswerOutcome::Ended | FolderAnswerOutcome::Stale)
    );
    publish_settled(app, start, over).await;
    ended
}

fn after_ending(ended: Result<Value, String>) -> Result<FolderAnswerOutcome, String> {
    let Err(code) = ended else {
        return Ok(FolderAnswerOutcome::Ended);
    };
    match not_given(&code) {
        NotGiven::Over => Ok(FolderAnswerOutcome::Stale),
        NotGiven::Lost => Ok(FolderAnswerOutcome::Unconfirmed),
        NotGiven::Changed | NotGiven::Refused => Err(code),
    }
}

/// What came of an answer: one that took too long may still take effect.
fn in_time(
    answered: Result<FolderAnswerOutcome, BackendFailure>,
) -> Result<FolderAnswerOutcome, String> {
    match answered {
        Err(late) if late.code == BackendFailure::deadline_exceeded().code => {
            Ok(FolderAnswerOutcome::Unconfirmed)
        }
        answered => answered.map_err(|failure| failure.code),
    }
}

impl<R: Runtime> AppFolderAnswers<R> {
    fn answer_now(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> Result<FolderAnswerOutcome, String> {
        // The phone says which server: no backend is asked for one the phones were
        // not shown.
        if !named_there(&lock(&NAMED), answer) {
            return Ok(FolderAnswerOutcome::Stale);
        }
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
            return in_time(wait_for(ROUND_TRIP_DEADLINE, answered));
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
                let starts = GoOn {
                    trusted: starts,
                    ..GoOn::default()
                };
                trusted(&app, HERE, starts, told(&held, answer, phone), Vec::new());
                Ok(FolderAnswerOutcome::Trusted)
            }
            Answered::End(start) => {
                let (phone, permission) = (phone.clone(), permission.clone());
                in_time(wait_for(ROUND_TRIP_DEADLINE, async move {
                    let may = move || still_may(&dure_home, &phone, &permission);
                    end(&app, (HERE, &start), may).await.map_err(failure)
                }))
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
