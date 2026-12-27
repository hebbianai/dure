//! A server key that waits on the person, on their own paired phone (#1787).
//!
//! The main window says, for each Host with a waiting ask, how the Host is
//! reached, its label and the Agent that asked
//! ([`ssh_host_key_ask_hosts`]). Everything a phone shows about the key comes
//! from Dure's own files ([`Described::asks`]). The hub serves the asks to
//! this home's paired phones and brings a phone's answer back here
//! ([`answer_from_phone`]), with no window in between: it goes through the
//! card's own answer, which checks it against the current ask under the lock.
//!
//! What the main window said is kept in this process only. An answer for a
//! Host it hasn't described since the app started goes to the computer.

use super::accepted::DureKeys;
use super::route::Local;
use super::trust::{AskAnswer, Answerer, KeyQuestion};
use crate::full_window::MAIN_WINDOW_LABEL;
use crate::hub::commands::HubState;
use dure_hub_protocol::ssh_key_ask::{
    HubSshKeyAnswerResult, HubSshKeyAsk, SshKeyAnswer, SshKeyAnswerOutcome,
};
use dure_phone_hub::permission::PhonePermission;
use dure_phone_hub::ssh_key_asks::KeyAnswers;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Manager as _, Runtime};

/// The most Hosts the main window describes at once: more than a phone is
/// ever shown asks for.
const MAX_HOSTS: usize = 64;

/// A Host with a waiting ask, as the main window describes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct KeyAskHost {
    /// How the Host is reached, as the card's own answer takes it.
    pub(super) question: KeyQuestion,
    /// The person's label for the Host.
    pub(super) label: String,
    /// The Agent that asked, from the app's own record.
    #[serde(default)]
    pub(super) asked_by: Option<String>,
}

/// What the main window said, by Host ID: in this process only, so never
/// what it said before the app started.
#[derive(Default)]
pub(super) struct Described(Mutex<BTreeMap<String, KeyAskHost>>);

/// What this app's main window said since it started.
static DESCRIBED: Described = Described(Mutex::new(BTreeMap::new()));

/// Held while the asks are read and handed to the hubs, so an older read
/// never lands after a newer one.
static PUBLISHING: Mutex<()> = Mutex::new(());

impl Described {
    fn held(&self) -> MutexGuard<'_, BTreeMap<String, KeyAskHost>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Every Host with a waiting ask, replacing what was said before: each
    /// by its ID, once, and no more than [`MAX_HOSTS`].
    pub(super) fn replace(&self, hosts: Vec<KeyAskHost>) -> Result<(), String> {
        if hosts.len() > MAX_HOSTS {
            return Err(format!("ssh_host_key_ask_hosts_invalid: at most {MAX_HOSTS} Hosts"));
        }
        let mut described = BTreeMap::new();
        for host in hosts {
            let Some(id) = host.question.host_id().filter(|id| !id.is_empty()) else {
                return Err("ssh_host_key_ask_hosts_invalid: each Host has its ID".to_string());
            };
            if described.insert(id.to_string(), host).is_some() {
                return Err("ssh_host_key_ask_hosts_invalid: each Host once".to_string());
            }
        }
        *self.held() = described;
        Ok(())
    }

    /// The waiting asks of the Hosts described, newest first, built from
    /// Dure's own files. The Host's label and the Agent are the only words
    /// the main window adds. The hub keeps the first it may show.
    pub(super) fn asks(&self, keys: &DureKeys) -> Vec<HubSshKeyAsk> {
        let waiting = match keys.waiting_asks() {
            Ok(waiting) => waiting,
            Err(failure) => {
                eprintln!("[ssh] the asks for a phone were not read: {failure}");
                return Vec::new();
            }
        };
        let hosts = self.held();
        let mut asks: Vec<HubSshKeyAsk> = waiting
            .into_iter()
            .filter_map(|ask| {
                let host = hosts.get(&ask.host_id)?;
                // A label Dure gave an unnamed Host says who logs in: the
                // phone shows the ask's name instead.
                let label = Some(host.label.clone())
                    .filter(|label| !label.trim().is_empty() && !host.question.is_default_label(label));
                Some(HubSshKeyAsk {
                    host_label: label,
                    asked_by: host.asked_by.clone(),
                    host_id: ask.host_id,
                    name: ask.name,
                    key_type: ask.key_type,
                    fingerprint: ask.fingerprint,
                    since: ask.since,
                    plain: ask.at_once,
                })
            })
            .collect();
        asks.sort_by(|one, other| other.since.cmp(&one.since));
        asks
    }

    /// A phone's answer, checked against the current ask by the card's own
    /// answer. A Host not described here goes to the computer.
    /// Nothing is written once `permission` ended.
    pub(super) fn answer(
        &self,
        local: &Local,
        answer: &SshKeyAnswer,
        permission: &PhonePermission,
    ) -> HubSshKeyAnswerResult {
        let Some(question) = self.held().get(&answer.host_id).map(|host| host.question.clone()) else {
            return HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::CheckOnComputer);
        };
        if !super::accepted::is_sha256_fingerprint(&answer.fingerprint) {
            return HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Stale);
        }
        let answerer = Answerer::Phone {
            name: &answer.name,
            since: &answer.since,
            may_write: &|| permission.holds(),
        };
        phone_result(local.answer_key_ask_by(&question, &answer.fingerprint, answer.accept, answerer))
    }
}

/// The main window describes every Host with a waiting ask, replacing what it
/// said before, and the asks go to the phones. Only the main window does:
/// it shows the card, and the phones see what it would.
#[tauri::command]
pub(crate) async fn ssh_host_key_ask_hosts<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    hosts: Vec<KeyAskHost>,
) -> Result<(), String> {
    if window.label() != MAIN_WINDOW_LABEL {
        return Err("ssh_host_key_ask_hosts_refused: the main window describes the Hosts".to_string());
    }
    DESCRIBED.replace(hosts)?;
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || publish(&app))
        .await
        .map_err(|error| format!("ssh_host_key_ask_hosts_task_failed: {error}"))
}

/// Tell this app's hub, and a hub its backend hosts, every ask a phone may
/// see now.
pub(crate) fn publish<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<HubState>() else {
        return;
    };
    let _publishing = PUBLISHING.lock().unwrap_or_else(|error| error.into_inner());
    let asks = DureKeys::of_user().map(|keys| DESCRIBED.asks(&keys)).unwrap_or_default();
    state.screen.publish_ssh_key_asks(&state.key_asks, asks);
}

/// The same, on a thread of its own: Dure's key files changed, and their
/// writer may still hold the lock the asks are read under.
pub(crate) fn publish_later<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("ssh-phone-asks".into())
        .spawn(move || publish(&app));
    if let Err(error) = spawned {
        eprintln!("[ssh] the asks were not handed to the phones: {error}");
    }
}

/// A phone's answer, from this app's own hub or one its backend hosts.
pub(crate) fn answer_from_phone(answer: &SshKeyAnswer, permission: &PhonePermission) -> HubSshKeyAnswerResult {
    DESCRIBED.answer(&Local::of_user(), answer, permission)
}

fn phone_result(answered: AskAnswer) -> HubSshKeyAnswerResult {
    use SshKeyAnswerOutcome as Outcome;
    match answered {
        AskAnswer::Accepted { .. } => HubSshKeyAnswerResult::new(Outcome::Accepted),
        AskAnswer::Declined => HubSshKeyAnswerResult::new(Outcome::Declined),
        AskAnswer::AlreadyTrusted => HubSshKeyAnswerResult::new(Outcome::AlreadyTrusted),
        AskAnswer::Stale => HubSshKeyAnswerResult::new(Outcome::Stale),
        AskAnswer::CheckOnComputer => HubSshKeyAnswerResult::new(Outcome::CheckOnComputer),
        AskAnswer::NotUnknown { advice } => HubSshKeyAnswerResult::with_advice(Outcome::NotUnknown, advice),
        AskAnswer::Refused { advice } => HubSshKeyAnswerResult::with_advice(Outcome::Refused, advice),
    }
}

/// This app answers its own hub's phones, and tells them what became of the
/// asks.
pub(crate) struct AppKeyAnswers<R: Runtime> {
    pub(crate) app: AppHandle<R>,
}

impl<R: Runtime> KeyAnswers for AppKeyAnswers<R> {
    fn answer(
        &self,
        answer: &SshKeyAnswer,
        permission: &PhonePermission,
    ) -> HubSshKeyAnswerResult {
        let result = answer_from_phone(answer, permission);
        publish(&self.app);
        result
    }
}
