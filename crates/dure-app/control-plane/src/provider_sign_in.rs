//! Signing a provider in on this backend's host (#1803).
//!
//! `dure accounts add` signs a provider in where this backend runs agents,
//! from any computer that reaches it. The backend creates the account folder
//! in its accounts root as the desktop app does, prepares it as a launch on it
//! would be, and runs the provider's own sign-in with a private home for
//! replaceable file logins ([`staging`]). [`prompt`] says which program
//! and how its output reads. The backend keeps the process and publishes
//! what the person has to do: the page to open, the code to enter
//! there, or that the provider waits for the code its
//! page shows, which a client sends back as an answer. A client reads it until
//! the provider signs in or refuses, or the sign-in expires after
//! [`SIGN_IN_LIFETIME`], and then registers the folder like any login.
//!
//! The login stays in the provider's own files in that folder. Only the page,
//! the codes, the stage and the provider's own short lines (its last line,
//! and why it stopped, each one printable line without a path) cross to a
//! client. Each start has an ID of its own, which every later request names,
//! so an answer meant for one sign-in never reaches another. A sign-in no
//! client reads for [`CALLER_LEASE`] is canceled: the command that followed
//! it is gone, and a login it finished would never be registered.
//!
//! A backend advertises these operations, and removing an account whose
//! login stays in its folder ([`REMOVE_OPERATION`]), as
//! `provider_credential_profile.sign_in.v1` in its build identity.

mod prompt;
mod staging;
mod supervision;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{ProviderCredentialProfileDirectoryNameV1, ProviderIdV1};
use hmux_client::ProviderStateEnvironment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};
use tokio::task::JoinSet;

use prompt::{SignInProgram, sign_in_program};
use supervision::Supervision;

pub(crate) const START_OPERATION: &str = "provider_credential_profile.sign_in.start";
pub(crate) const READ_OPERATION: &str = "provider_credential_profile.sign_in.read";
pub(crate) const ANSWER_OPERATION: &str = "provider_credential_profile.sign_in.answer";
pub(crate) const CANCEL_OPERATION: &str = "provider_credential_profile.sign_in.cancel";
/// Removing an account whose login stays in its folder, which the provider
/// signs out first (`ProviderCredentialProfileRegistry::remove`).
pub(crate) const REMOVE_OPERATION: &str = "provider_credential_profile.remove";

pub(crate) const CODEX_FILE_STORAGE_REQUIRED: &str = "Codex sign-in needs readable settings and file storage. Dure cannot move a keyring or automatic login between folders.";

/// How long the person has: Codex's device code lasts as long.
const SIGN_IN_LIFETIME: Duration = Duration::from_secs(15 * 60);
const MAX_RUNNING_SIGN_INS: usize = 4;
/// Finished sign-ins kept for a client's last read.
const MAX_KEPT_SIGN_INS: usize = 16;
/// A read waits at most this long for a change: well inside a client's
/// request deadline.
const MAX_READ_WAIT: Duration = Duration::from_secs(4);
const MAX_ANSWER_BYTES: usize = 512;
const CONTROL_ACKNOWLEDGEMENT: Duration = Duration::from_secs(2);
/// How long a sign-in runs without a client reading it. A client reads it
/// every few seconds while it waits, also over a slow connection.
const CALLER_LEASE: Duration = Duration::from_secs(60);
/// How far a sign-in without a name counts `PROVIDER-N` folders.
const MAX_NUMBERED_PROFILE_DIRECTORIES: u32 = 999;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartBodyV1 {
    schema_version: u16,
    provider_id: String,
    /// Without one, the backend names the folder `PROVIDER-N`.
    #[serde(default)]
    profile_directory_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadBodyV1 {
    schema_version: u16,
    provider_id: String,
    sign_in_id: String,
    /// Wait until the sign-in moves past this revision, at most `waitMs`.
    #[serde(default)]
    after_revision: Option<u64>,
    #[serde(default)]
    wait_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AnswerBodyV1 {
    schema_version: u16,
    provider_id: String,
    sign_in_id: String,
    answer: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CancelBodyV1 {
    schema_version: u16,
    provider_id: String,
    sign_in_id: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignInStageV1 {
    /// The provider has not printed its page yet.
    Starting,
    WaitingForPerson,
    SignedIn,
    Failed,
}

impl SignInStageV1 {
    fn finished(self) -> bool {
        matches!(self, Self::SignedIn | Self::Failed)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SignInFailureV1 {
    code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl SignInFailureV1 {
    /// A failure with `message` when that is a line a client may show.
    fn new(code: &str, message: Option<String>) -> Self {
        Self {
            code: code.into(),
            message: message.as_deref().and_then(prompt::public_line),
        }
    }
}

/// One sign-in as a client sees it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderSignInV1 {
    /// Names this start in every later request. A start refused before its
    /// provider ran has none: there is nothing to name.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in_id: Option<String>,
    provider_id: String,
    profile_directory_name: String,
    /// Advances with every change a client could show.
    revision: u64,
    stage: SignInStageV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// The one-time code the person enters on the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    /// The provider waits for the code its page shows after sign-in.
    asks_for_code: bool,
    /// The provider's last line after the latest answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
    expires_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<SignInFailureV1>,
    /// The account ID the folder was registered under when the sign-in
    /// started: signing it in again needs no new registration.
    #[serde(skip_serializing_if = "Option::is_none")]
    registered_as: Option<String>,
}

/// The folder a sign-in runs in.
pub(crate) struct SignInTarget {
    pub(crate) provider_id: ProviderIdV1,
    pub(crate) name: ProviderCredentialProfileDirectoryNameV1,
    pub(crate) registered_as: Option<String>,
    /// The client named the folder, so a start there joins the sign-in that
    /// runs in it. A folder the backend named is never shared that way.
    pub(crate) joins_running: bool,
}

impl ProviderSignInV1 {
    fn new(target: &SignInTarget, sign_in_id: String, expires_at_ms: i64) -> Self {
        Self {
            sign_in_id: Some(sign_in_id),
            provider_id: target.provider_id.as_str().into(),
            profile_directory_name: target.name.as_str().into(),
            revision: 1,
            stage: SignInStageV1::Starting,
            url: None,
            code: None,
            asks_for_code: false,
            notice: None,
            expires_at_ms,
            failure: None,
            registered_as: target.registered_as.clone(),
        }
    }

    /// A sign-in that could not start, for the start's answer alone.
    fn refused(target: &SignInTarget, failure: SignInFailureV1) -> Self {
        Self {
            sign_in_id: None,
            stage: SignInStageV1::Failed,
            failure: Some(failure),
            ..Self::new(target, String::new(), 0)
        }
    }

    /// Replaces what the provider asks, keeping the identity, and advances
    /// the revision when anything a client sees changed.
    fn advance(&mut self, stage: SignInStageV1, asked: prompt::SignInPrompt) -> bool {
        let next = Self {
            stage,
            url: asked.url,
            code: asked.code,
            asks_for_code: asked.asks_for_code,
            notice: asked.notice,
            ..self.clone()
        };
        self.change_to(next)
    }

    fn end(&mut self, stage: SignInStageV1, failure: Option<SignInFailureV1>) -> bool {
        let next = Self {
            stage,
            url: None,
            code: None,
            asks_for_code: false,
            notice: None,
            failure,
            ..self.clone()
        };
        self.change_to(next)
    }

    /// Becomes `next`, a revision on, when a client would see a difference.
    fn change_to(&mut self, mut next: Self) -> bool {
        if next == *self {
            return false;
        }
        next.revision = self.revision + 1;
        *self = next;
        true
    }
}

/// What a client asks of a running sign-in.
enum Control {
    /// Send the code the provider's page showed.
    Answer {
        text: String,
        written: oneshot::Sender<()>,
    },
    Cancel,
}

struct SignInSession {
    id: String,
    provider_id: String,
    name: String,
    state: watch::Receiver<ProviderSignInV1>,
    control: mpsc::Sender<Control>,
    /// A client asked about the sign-in: its lease starts again.
    attended: Arc<Notify>,
}

impl SignInSession {
    fn current(&self) -> ProviderSignInV1 {
        self.state.borrow().clone()
    }

    fn running(&self) -> bool {
        !self.state.borrow().stage.finished()
    }

    /// The sign-in once it moves past `revision`, waiting at most `wait`.
    async fn after(&self, revision: u64, wait: Duration) -> ProviderSignInV1 {
        let mut state = self.state.clone();
        let current = state.borrow_and_update().clone();
        if current.revision != revision || current.stage.finished() {
            return current;
        }
        let _ = tokio::time::timeout(wait, state.changed()).await;
        state.borrow().clone()
    }
}

/// What one sign-in runs: the provider's program and the login's environment.
pub(crate) struct SignInLaunch {
    program: &'static SignInProgram,
    executable: PathBuf,
    environment: ProviderStateEnvironment,
    account: Option<SignInAccount>,
}

/// The account folder a provider signs in on through its account invocation.
pub(crate) struct SignInAccount {
    invocation: &'static dure_app::ProviderAccountInvocationV1,
    directory: PathBuf,
}

impl SignInAccount {
    /// The folder `environment` selects for a provider with an account
    /// invocation. A sign-in that selects none is refused, so it never runs
    /// on the person's own login.
    fn of(
        provider_id: &ProviderIdV1,
        environment: &ProviderStateEnvironment,
    ) -> Result<Option<Self>, SignInFailureV1> {
        let Some(invocation) = dure_app::provider_account_invocation_v1(provider_id.as_str())
        else {
            return Ok(None);
        };
        let directory = invocation
            .selected_account(environment.values())
            .ok_or_else(|| SignInFailureV1::new("provider_sign_in_unavailable", None))?;
        Ok(Some(Self {
            invocation,
            directory: directory.to_path_buf(),
        }))
    }
}

#[derive(Default)]
struct SignIns {
    /// Oldest first; one per profile directory.
    sessions: Vec<Arc<SignInSession>>,
    tasks: JoinSet<()>,
}

/// The sign-ins this backend runs, one per profile directory.
pub(crate) struct ProviderSignIns {
    inner: Mutex<SignIns>,
    lifetime: Duration,
    caller_lease: Duration,
}

impl Default for ProviderSignIns {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            lifetime: SIGN_IN_LIFETIME,
            caller_lease: CALLER_LEASE,
        }
    }
}

/// Whether two folder names are one folder on a disk that ignores case, as
/// a Mac's does.
fn same_folder(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// A new sign-in's ID: 128 random bits in hex.
fn new_sign_in_id() -> Result<String, Refusal> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn valid_sign_in_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl ProviderSignIns {
    pub(crate) fn at_startup(home: &std::path::Path) -> Self {
        staging::remove_abandoned(home);
        Self::default()
    }

    /// Starts the provider's sign-in in `name` unless one runs there already,
    /// whose state it then returns, or refuses as `NameTaken` when the target
    /// does not join one. `launch` prepares the folder and finds the
    /// program, and is called only when a sign-in starts.
    async fn start(
        &self,
        target: &SignInTarget,
        now_ms: i64,
        launch: impl FnOnce() -> Result<SignInLaunch, SignInFailureV1>,
    ) -> Result<ProviderSignInV1, Refusal> {
        let name = target.name.as_str();
        let mut inner = self.inner.lock().await;
        while inner.tasks.try_join_next().is_some() {}
        if let Some(running) = inner
            .sessions
            .iter()
            .find(|session| same_folder(&session.name, name) && session.running())
        {
            return if target.joins_running {
                running.attended.notify_one();
                Ok(running.current())
            } else {
                Err(Refusal::NameTaken)
            };
        }
        if inner
            .sessions
            .iter()
            .filter(|session| session.running())
            .count()
            >= MAX_RUNNING_SIGN_INS
        {
            return Err(Refusal::Busy);
        }
        let id = new_sign_in_id()?;
        let launch = match launch() {
            Ok(launch) => launch,
            Err(failure) => {
                return Ok(ProviderSignInV1::refused(target, failure));
            }
        };
        let lifetime_ms = i64::try_from(self.lifetime.as_millis()).unwrap_or(i64::MAX);
        let initial = ProviderSignInV1::new(target, id.clone(), now_ms.saturating_add(lifetime_ms));
        let supervision =
            match Supervision::spawn(launch, initial, self.lifetime, self.caller_lease) {
                Ok(supervision) => supervision,
                Err(failure) => {
                    return Ok(ProviderSignInV1::refused(target, failure));
                }
            };
        let session = Arc::new(SignInSession {
            id,
            provider_id: target.provider_id.as_str().into(),
            name: name.into(),
            state: supervision.state.subscribe(),
            control: supervision.control.clone(),
            attended: Arc::clone(&supervision.attended),
        });
        inner.tasks.spawn(supervision.run());
        inner
            .sessions
            .retain(|kept| !same_folder(&kept.name, &session.name));
        inner.sessions.push(Arc::clone(&session));
        while inner.sessions.len() > MAX_KEPT_SIGN_INS {
            let Some(oldest) = inner.sessions.iter().position(|kept| !kept.running()) else {
                break;
            };
            inner.sessions.remove(oldest);
        }
        Ok(session.current())
    }

    /// Whether a sign-in still runs in the folder `directory` of `provider_id`.
    pub(crate) async fn running_in(&self, provider_id: &str, directory: &str) -> bool {
        let inner = self.inner.lock().await;
        inner.sessions.iter().any(|session| {
            session.provider_id == provider_id
                && session.current().profile_directory_name == directory
                && session.running()
        })
    }

    /// The sign-in `id` names, for a client that also names its provider.
    async fn session(&self, provider_id: &str, id: &str) -> Option<Arc<SignInSession>> {
        let inner = self.inner.lock().await;
        inner
            .sessions
            .iter()
            .find(|session| session.id == id && session.provider_id == provider_id)
            .cloned()
    }

    async fn read(
        &self,
        provider_id: &str,
        id: &str,
        after_revision: Option<u64>,
        wait: Duration,
    ) -> Option<ProviderSignInV1> {
        let session = self.session(provider_id, id).await?;
        session.attended.notify_one();
        Some(match after_revision {
            Some(revision) => session.after(revision, wait.min(MAX_READ_WAIT)).await,
            None => session.current(),
        })
    }

    async fn answer(
        &self,
        provider_id: &str,
        id: &str,
        text: String,
    ) -> Result<ProviderSignInV1, Refusal> {
        let session = self
            .session(provider_id, id)
            .await
            .ok_or(Refusal::NotFound)?;
        session.attended.notify_one();
        let current = session.current();
        if current.stage != SignInStageV1::WaitingForPerson || !current.asks_for_code {
            return Err(Refusal::NotWaiting);
        }
        let (written, acknowledged) = oneshot::channel();
        session
            .control
            .send(Control::Answer { text, written })
            .await
            .map_err(|_| Refusal::NotWaiting)?;
        let _ = tokio::time::timeout(CONTROL_ACKNOWLEDGEMENT, acknowledged).await;
        Ok(session.current())
    }

    async fn cancel(&self, provider_id: &str, id: &str) -> Result<ProviderSignInV1, Refusal> {
        let session = self
            .session(provider_id, id)
            .await
            .ok_or(Refusal::NotFound)?;
        let mut state = session.state.clone();
        if session.running() {
            let _ = session.control.send(Control::Cancel).await;
            let _ = tokio::time::timeout(
                CONTROL_ACKNOWLEDGEMENT,
                state.wait_for(|state| state.stage.finished()),
            )
            .await;
        }
        Ok(session.current())
    }

    /// Stops every running sign-in with its provider's processes.
    pub(crate) async fn shutdown(&self) {
        self.inner.lock().await.tasks.shutdown().await;
    }
}

/// A refusal of the request itself; the sign-in's own outcome is its state.
#[derive(Debug)]
enum Refusal {
    Invalid,
    Unsupported,
    Busy,
    /// Another start took the folder the backend named for this one.
    NameTaken,
    NotFound,
    NotWaiting,
    /// This host gave no random bytes for a sign-in's ID.
    Unavailable,
}

impl From<Refusal> for crate::BackendDispatchError {
    fn from(code: Refusal) -> Self {
        match code {
            Refusal::Invalid => Self::terminal("provider_sign_in_request_invalid"),
            Refusal::Unsupported => Self::terminal("provider_sign_in_unsupported"),
            Refusal::Busy | Refusal::NameTaken => Self::retry_same(
                "provider_sign_in_busy",
                "too many sign-ins are running on this backend",
            ),
            Refusal::NotFound => Self::terminal("provider_sign_in_not_found"),
            Refusal::NotWaiting => Self::terminal("provider_sign_in_not_waiting"),
            Refusal::Unavailable => Self::retry_same(
                "provider_sign_in_unavailable",
                "this host gave no random bytes for a sign-in",
            ),
        }
    }
}

fn parse_target(
    schema_version: u16,
    provider_id: String,
    name: Option<String>,
) -> Result<
    (
        ProviderIdV1,
        Option<ProviderCredentialProfileDirectoryNameV1>,
    ),
    Refusal,
> {
    if schema_version != 1 {
        return Err(Refusal::Invalid);
    }
    let provider_id = ProviderIdV1::new(provider_id).map_err(|_| Refusal::Invalid)?;
    if sign_in_program(provider_id.as_str()).is_none() {
        return Err(Refusal::Unsupported);
    }
    let name = name
        .map(|name| {
            // The name is also the account ID a registration takes, and a
            // Mac's disk does not tell `codex-Work` from `codex-work`.
            if !name
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
            {
                return Err(Refusal::Invalid);
            }
            ProviderCredentialProfileDirectoryNameV1::new(&provider_id, name)
                .map_err(|_| Refusal::Invalid)
        })
        .transpose()?;
    Ok((provider_id, name))
}

/// The provider and the sign-in a read, answer or cancel names.
fn named(
    schema_version: u16,
    provider_id: String,
    sign_in_id: String,
) -> Result<(String, String), Refusal> {
    let (provider_id, _) = parse_target(schema_version, provider_id, None)?;
    if !valid_sign_in_id(&sign_in_id) {
        return Err(Refusal::Invalid);
    }
    Ok((provider_id.as_str().to_owned(), sign_in_id))
}

fn body<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, Refusal> {
    serde_json::from_value(value.clone()).map_err(|_| Refusal::Invalid)
}

fn answer(sign_in: ProviderSignInV1) -> Value {
    json!({ "schemaVersion": 1, "signIn": sign_in })
}

pub(crate) async fn dispatch<S>(
    profiles: &crate::provider_credential_profile::ProviderCredentialProfileRegistry<S>,
    operation: &str,
    request: &Value,
    now_ms: i64,
) -> Result<Value, crate::BackendDispatchError>
where
    S: dure_app::ProviderCredentialProfileStore,
{
    let sign_ins = profiles.sign_ins();
    let sign_in = match operation {
        START_OPERATION => start(profiles, body(request)?, now_ms).await?,
        READ_OPERATION => {
            let request: ReadBodyV1 = body(request)?;
            let (provider_id, id) = named(
                request.schema_version,
                request.provider_id,
                request.sign_in_id,
            )?;
            let wait = Duration::from_millis(request.wait_ms.unwrap_or(0));
            sign_ins
                .read(&provider_id, &id, request.after_revision, wait)
                .await
                .ok_or(Refusal::NotFound)?
        }
        ANSWER_OPERATION => {
            let request: AnswerBodyV1 = body(request)?;
            let (provider_id, id) = named(
                request.schema_version,
                request.provider_id,
                request.sign_in_id,
            )?;
            let text = request.answer.trim();
            if text.is_empty()
                || text.len() > MAX_ANSWER_BYTES
                || text
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace())
            {
                return Err(Refusal::Invalid.into());
            }
            sign_ins.answer(&provider_id, &id, text.to_owned()).await?
        }
        CANCEL_OPERATION => {
            let request: CancelBodyV1 = body(request)?;
            let (provider_id, id) = named(
                request.schema_version,
                request.provider_id,
                request.sign_in_id,
            )?;
            sign_ins.cancel(&provider_id, &id).await?
        }
        _ => return Err("provider_operation_unsupported".into()),
    };
    Ok(answer(sign_in))
}

/// How often a start without a name names a folder again after another start
/// took the same one first.
const MAX_NAMING_ATTEMPTS: usize = 3;

/// The first `PROVIDER-N` that no name in use takes, ignoring case.
fn numbered_name(
    provider_id: &ProviderIdV1,
    in_use: &[String],
) -> Option<ProviderCredentialProfileDirectoryNameV1> {
    (1..=MAX_NUMBERED_PROFILE_DIRECTORIES)
        .map(|number| format!("{}-{number}", provider_id.as_str()))
        .find(|name| !in_use.iter().any(|used| same_folder(used, name)))
        .and_then(|name| ProviderCredentialProfileDirectoryNameV1::new(provider_id, name).ok())
}

/// Starts a sign-in in the folder the request names, or else in one the
/// backend names, which no other start joins. A named folder that a folder
/// or registration there matches only ignoring case is refused: on a Mac's
/// disk it is that other folder, and the login signed in would replace its
/// login. So is a name that is another folder's account ID, which the login
/// could never be registered under.
async fn start<S>(
    profiles: &crate::provider_credential_profile::ProviderCredentialProfileRegistry<S>,
    request: StartBodyV1,
    now_ms: i64,
) -> Result<ProviderSignInV1, crate::BackendDispatchError>
where
    S: dure_app::ProviderCredentialProfileStore,
{
    let (provider_id, requested) = parse_target(
        request.schema_version,
        request.provider_id,
        request.profile_directory_name,
    )?;
    let program = sign_in_program(provider_id.as_str()).ok_or(Refusal::Unsupported)?;
    let joins_running = requested.is_some();
    for _ in 0..MAX_NAMING_ATTEMPTS {
        let in_use = profiles
            .names_in_use(&provider_id)
            .await
            .map_err(crate::provider_credential_profile_error)?;
        let name = match &requested {
            Some(name) => name.clone(),
            None => numbered_name(&provider_id, &in_use).ok_or_else(|| {
                crate::provider_credential_profile_error(
                    crate::provider_credential_profile::ProviderCredentialProfileErrorV1::Conflict,
                )
            })?,
        };
        let registered_as = profiles
            .registered_account(&provider_id, &name)
            .await
            .map_err(crate::provider_credential_profile_error)?;
        let conflict = match in_use
            .iter()
            .find(|used| same_folder(used, name.as_str()) && *used != name.as_str())
        {
            Some(alike) => Some(format!(
                "{alike} is in use there, and a disk that ignores case counts it as the same folder."
            )),
            None if registered_as.is_none()
                && profiles
                    .names_another_folder(&provider_id, &name)
                    .await
                    .map_err(crate::provider_credential_profile_error)? =>
            {
                Some(format!(
                    "{} is already the account ID of another folder.",
                    name.as_str()
                ))
            }
            None => None,
        };
        let target = SignInTarget {
            provider_id: provider_id.clone(),
            name,
            registered_as,
            joins_running,
        };
        if let Some(reason) = conflict {
            return Ok(ProviderSignInV1::refused(
                &target,
                SignInFailureV1::new("provider_sign_in_name_conflict", Some(reason)),
            ));
        }
        let started = profiles
            .sign_ins()
            .start(&target, now_ms, || {
                let executable = crate::resolve_provider_executable(program.executable)
                    .map_err(executable_failure)?;
                let environment = profiles
                    .prepare_sign_in_directory(&target.provider_id, &target.name)
                    .map_err(|failure| {
                        SignInFailureV1::new(failure.error.code(), failure.detail)
                    })?;
                let account = SignInAccount::of(&target.provider_id, &environment)?;
                Ok(SignInLaunch {
                    program,
                    executable,
                    environment,
                    account,
                })
            })
            .await;
        match started {
            Err(Refusal::NameTaken) => continue,
            started => return Ok(started?),
        }
    }
    Err(Refusal::Busy.into())
}

/// Why the provider's program could not be found, as launches say it.
fn executable_failure(error: crate::BackendDispatchError) -> SignInFailureV1 {
    let reason = error
        .details
        .as_ref()
        .and_then(|details| details.get("reasonCode"))
        .and_then(Value::as_str)
        .unwrap_or("provider_sign_in_unavailable");
    SignInFailureV1::new(reason, Some(error.message))
}

#[cfg(test)]
mod tests;
