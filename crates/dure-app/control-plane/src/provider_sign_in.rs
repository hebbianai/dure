//! Signing a provider in on this backend's host (#1803).
//!
//! `dure accounts add` signs a provider in where this backend runs agents,
//! from any computer that reaches it. The backend creates the account folder
//! in its accounts root as the desktop app does, prepares it as a launch on it
//! would be, and runs the provider's own sign-in there with that launch's
//! environment ([`prompt`] says which program and how its output reads). It
//! keeps the process and publishes what the person has to do: the page to
//! open, the code to enter there, or that the provider waits for the code its
//! page shows, which a client sends back as an answer. A client reads it until
//! the provider signs in or refuses, or the sign-in expires after
//! [`SIGN_IN_LIFETIME`], and then registers the folder like any login.
//!
//! The login stays in the provider's own files in that folder. Only the page,
//! the codes, the stage and the provider's own last line (one short line
//! without a path) cross to a client.
//!
//! These operations ride on the capability of
//! `provider_credential_profile.register`: the manifest has no free slot, and
//! a backend that predates them answers `backend_operation_unsupported`.

mod prompt;
mod supervision;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dure_app::{ProviderCredentialProfileDirectoryNameV1, ProviderIdV1};
use hmux_client::ProviderStateEnvironment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinSet;

use prompt::{SignInProgram, sign_in_program};
use supervision::Supervision;

pub(crate) const START_OPERATION: &str = "provider_credential_profile.sign_in.start";
pub(crate) const READ_OPERATION: &str = "provider_credential_profile.sign_in.read";
pub(crate) const ANSWER_OPERATION: &str = "provider_credential_profile.sign_in.answer";
pub(crate) const CANCEL_OPERATION: &str = "provider_credential_profile.sign_in.cancel";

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
    profile_directory_name: String,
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
    profile_directory_name: String,
    answer: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CancelBodyV1 {
    schema_version: u16,
    provider_id: String,
    profile_directory_name: String,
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
    fn new(code: &str, message: Option<String>) -> Self {
        Self {
            code: code.into(),
            message,
        }
    }
}

/// One sign-in as a client sees it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderSignInV1 {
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
    fn new(target: &SignInTarget, expires_at_ms: i64) -> Self {
        Self {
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
            stage: SignInStageV1::Failed,
            failure: Some(failure),
            ..Self::new(target, 0)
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
    name: String,
    state: watch::Receiver<ProviderSignInV1>,
    control: mpsc::Sender<Control>,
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
}

impl Default for ProviderSignIns {
    fn default() -> Self {
        Self::with_lifetime(SIGN_IN_LIFETIME)
    }
}

impl ProviderSignIns {
    fn with_lifetime(lifetime: Duration) -> Self {
        Self {
            inner: Mutex::default(),
            lifetime,
        }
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
            .find(|session| session.name == name && session.running())
        {
            return if target.joins_running {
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
        let launch = match launch() {
            Ok(launch) => launch,
            Err(failure) => {
                return Ok(ProviderSignInV1::refused(target, failure));
            }
        };
        let lifetime_ms = i64::try_from(self.lifetime.as_millis()).unwrap_or(i64::MAX);
        let initial = ProviderSignInV1::new(target, now_ms.saturating_add(lifetime_ms));
        let supervision = match Supervision::spawn(launch, initial, self.lifetime) {
            Ok(supervision) => supervision,
            Err(failure) => {
                return Ok(ProviderSignInV1::refused(target, failure));
            }
        };
        let session = Arc::new(SignInSession {
            name: name.into(),
            state: supervision.state.subscribe(),
            control: supervision.control.clone(),
        });
        inner.tasks.spawn(supervision.run());
        inner.sessions.retain(|kept| kept.name != session.name);
        inner.sessions.push(Arc::clone(&session));
        while inner.sessions.len() > MAX_KEPT_SIGN_INS {
            let Some(oldest) = inner.sessions.iter().position(|kept| !kept.running()) else {
                break;
            };
            inner.sessions.remove(oldest);
        }
        Ok(session.current())
    }

    async fn session(&self, name: &str) -> Option<Arc<SignInSession>> {
        let inner = self.inner.lock().await;
        inner
            .sessions
            .iter()
            .find(|session| session.name == name)
            .cloned()
    }

    async fn read(
        &self,
        name: &str,
        after_revision: Option<u64>,
        wait: Duration,
    ) -> Option<ProviderSignInV1> {
        let session = self.session(name).await?;
        Some(match after_revision {
            Some(revision) => session.after(revision, wait.min(MAX_READ_WAIT)).await,
            None => session.current(),
        })
    }

    async fn answer(&self, name: &str, text: String) -> Result<ProviderSignInV1, Refusal> {
        let session = self.session(name).await.ok_or(Refusal::NotFound)?;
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

    async fn cancel(&self, name: &str) -> Result<ProviderSignInV1, Refusal> {
        let session = self.session(name).await.ok_or(Refusal::NotFound)?;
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
            // The name is also the account ID a registration takes.
            if !name.is_ascii() {
                return Err(Refusal::Invalid);
            }
            ProviderCredentialProfileDirectoryNameV1::new(&provider_id, name)
                .map_err(|_| Refusal::Invalid)
        })
        .transpose()?;
    Ok((provider_id, name))
}

/// The profile directory a read, answer or cancel names.
fn named(schema_version: u16, provider_id: String, name: String) -> Result<String, Refusal> {
    match parse_target(schema_version, provider_id, Some(name))? {
        (_, Some(name)) => Ok(name.as_str().to_owned()),
        (_, None) => Err(Refusal::Invalid),
    }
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
            let name = named(
                request.schema_version,
                request.provider_id,
                request.profile_directory_name,
            )?;
            let wait = Duration::from_millis(request.wait_ms.unwrap_or(0));
            sign_ins
                .read(&name, request.after_revision, wait)
                .await
                .ok_or(Refusal::NotFound)?
        }
        ANSWER_OPERATION => {
            let request: AnswerBodyV1 = body(request)?;
            let name = named(
                request.schema_version,
                request.provider_id,
                request.profile_directory_name,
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
            sign_ins.answer(&name, text.to_owned()).await?
        }
        CANCEL_OPERATION => {
            let request: CancelBodyV1 = body(request)?;
            let name = named(
                request.schema_version,
                request.provider_id,
                request.profile_directory_name,
            )?;
            sign_ins.cancel(&name).await?
        }
        _ => return Err("provider_operation_unsupported".into()),
    };
    Ok(answer(sign_in))
}

/// How often a start without a name names a folder again after another start
/// took the same one first.
const MAX_NAMING_ATTEMPTS: usize = 3;

/// Starts a sign-in in the folder the request names, or else in one the
/// backend names, which no other start joins.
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
        let name = profiles
            .sign_in_directory_name(&provider_id, requested.clone())
            .await
            .map_err(crate::provider_credential_profile_error)?;
        let registered_as = profiles
            .registered_account(&provider_id, &name)
            .await
            .map_err(crate::provider_credential_profile_error)?;
        let target = SignInTarget {
            provider_id: provider_id.clone(),
            name,
            registered_as,
            joins_running,
        };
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
                Ok(SignInLaunch {
                    program,
                    executable,
                    environment,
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
