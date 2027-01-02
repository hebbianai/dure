//! App access belongs to the signed desktop. Only account labels, stable IDs and
//! project choices and rule labels reach Settings. Only Work can authorize changes.

mod accounts;
mod oauth;
mod relay;
mod server;
pub(crate) mod writes;

use crate::app_sign_in::SystemSignIns;
use accounts::{Accounts, Result, STORAGE};
use dure_app::app_sign_in::{
    relay::{ActionV1 as Action, QueryV1 as Query, ServiceV1 as Service},
    ConnectionIdV1,
};
use relay::Answer;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Webview};
use zeroize::Zeroizing;

// Never exchange the same refresh token twice or revoke its predecessor while
// the replacement is being saved, without letting one slow connection block others.
static RENEWALS: LazyLock<Mutex<BTreeMap<ConnectionIdV1, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
const REVOKE_DEADLINE: Duration = Duration::from_secs(8);

fn renewal_lock(id: &ConnectionIdV1) -> Result<Arc<Mutex<()>>> {
    let mut map = RENEWALS.lock().map_err(|_| STORAGE)?;
    Ok(Arc::clone(
        map.entry(id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    ))
}

fn clear_renewal_lock(id: &ConnectionIdV1) {
    if let Ok(mut map) = RENEWALS.lock() {
        map.remove(id);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SettingsOutcome {
    Ok,
    PassiveRead,
    Cancelled,
    MissingSignIn,
    UnconfirmedRevocation,
    ConfirmSignInHost(String),
}

struct Owner {
    accounts: Accounts<SystemSignIns>,
    _lock: std::fs::File,
}

#[derive(Default)]
pub(crate) struct Mail {
    owner: Mutex<Option<Owner>>,
    retry: tokio::sync::Notify,
    requests: Arc<Mutex<writes::Requests>>,
    remote: Mutex<BTreeMap<server::Server, Arc<Mutex<writes::Requests>>>>,
}

pub(crate) fn start(app: &AppHandle) {
    if relay::supported() {
        server::start(app.clone());
        relay::start(app.clone());
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                let owner = app.clone();
                // Retry only the local index. Never replay a command, token
                // exchange or provider revocation in the background.
                app.state::<Mail>()
                    .retry_restrictions(move || with_accounts(&owner, Accounts::save_restrictions))
                    .await;
            }
        });
    }
}

impl Mail {
    async fn retry_restrictions(&self, save: impl Fn() -> Result<()> + Clone + Send + 'static) {
        self.retry.notified().await;
        retry_store(Duration::from_secs(1), save).await;
    }

    fn track_restrictions<T, S: accounts::Vault>(
        &self,
        accounts: &mut Accounts<S>,
        action: impl FnOnce(&mut Accounts<S>) -> Result<T>,
        changed: impl FnOnce(&Accounts<S>, bool),
    ) -> Result<T> {
        let before = accounts.last_revision;
        let was_pending = accounts.pending_restrictions();
        let result = action(accounts);
        if accounts.last_revision != before {
            let pending = accounts.pending_restrictions();
            if !was_pending && pending {
                self.retry.notify_one();
            }
            changed(accounts, was_pending && !pending);
        }
        result
    }
}

// A locked store is neither an empty grant list nor a successful save.
// Sleep outside the owner lock and keep system calls off the executor.
async fn retry_store<T: Send + 'static>(
    mut delay: Duration,
    operation: impl Fn() -> Result<T> + Clone + Send + 'static,
) -> T {
    loop {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let attempt = operation.clone();
        if let Ok(Ok(value)) =
            tokio::task::spawn_blocking(move || crate::keystore::without_prompts(attempt)).await
        {
            return value;
        }
        delay = (delay * 2).clamp(Duration::from_secs(1), Duration::from_secs(60));
    }
}

fn with_accounts<T>(
    app: &AppHandle,
    f: impl FnOnce(&mut Accounts<SystemSignIns>) -> Result<T>,
) -> Result<T> {
    access(app, relay::changed, f)
}

fn access<T>(
    app: &AppHandle,
    notify: impl FnOnce(),
    f: impl FnOnce(&mut Accounts<SystemSignIns>) -> Result<T>,
) -> Result<T> {
    let state = app.state::<Mail>();
    let mut guard = state.owner.lock().map_err(|_| STORAGE)?;
    if guard.is_none() {
        let (root, _) = crate::app_home::app_root_resolution().map_err(|_| STORAGE)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(root.join("mail.lock"))
            .map_err(|_| STORAGE)?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| STORAGE)?;
        let accounts = Accounts::open(SystemSignIns::open())?;
        app.state::<crate::dure_backend_transport::DureBackendTransportState>()
            .prefer_keys(server::preferred_keys(&accounts));
        *guard = Some(Owner {
            accounts,
            _lock: lock,
        });
    }
    let accounts = &mut guard.as_mut().ok_or(STORAGE)?.accounts;
    state.track_restrictions(accounts, f, |accounts, saved| {
        app.state::<crate::dure_backend_transport::DureBackendTransportState>()
            .prefer_keys(server::preferred_keys(accounts));
        writes::revalidate(app, accounts);
        server::changed();
        if saved {
            // Even an unrelated renewal can publish the restricted index.
            relay::changed();
        } else {
            notify();
        }
        let _ = app.emit("mail-connections-changed", ());
    })
}

fn snapshot(app: &AppHandle) -> Result<Vec<relay::Grant>> {
    with_accounts(app, |book| {
        Ok(book
            .rows()
            .iter()
            .filter(|a| a.active() && !a.projects.is_empty())
            .map(|a| relay::Grant {
                service: a.service,
                connection_id: a.id.clone(),
                account: a.label(),
                projects: a.projects.clone(),
            })
            .collect())
    })
}

type Token = Zeroizing<Vec<u8>>;

struct TokenRequest<'a> {
    id: &'a ConnectionIdV1,
    service: Service,
    project: &'a relay::Project,
    server: Option<&'a server::Server>,
    deadline: Instant,
}

impl TokenRequest<'_> {
    fn token(
        &self,
        app: &AppHandle,
        revision: &mut Option<u64>,
        force: bool,
        mut unavailable: impl FnMut(),
    ) -> std::result::Result<Token, oauth::Error> {
        self.prepare(
            revision,
            |expected, fresh| {
                access(
                    app,
                    || {},
                    |book| {
                        book.for_origin(
                            self.id,
                            self.service,
                            self.project,
                            self.server,
                            expected,
                            fresh,
                        )
                    },
                )
                .inspect_err(|cause| {
                    if *cause == "unavailable" {
                        unavailable();
                    }
                })
            },
            |token| match self.service {
                Service::Mail => Ok(None),
                Service::Issues => oauth::refresh_issues(token, force, self.deadline),
                Service::Custom => oauth::custom::refresh(token, force, self.deadline),
            },
        )
    }

    fn prepare(
        &self,
        revision: &mut Option<u64>,
        mut load: impl FnMut(Option<u64>, Option<oauth::Authorized>) -> Result<(u64, Token)>,
        refresh: impl FnOnce(&[u8]) -> std::result::Result<Option<oauth::Authorized>, oauth::Error>,
    ) -> std::result::Result<Token, oauth::Error> {
        use oauth::Error;
        let lock = match self.service {
            Service::Mail => None,
            Service::Issues | Service::Custom => {
                Some(renewal_lock(self.id).map_err(|_| Error::Unavailable)?)
            }
        };
        let _guard = match &lock {
            Some(mutex) => Some(mutex.lock().map_err(|_| Error::Unavailable)?),
            None => None,
        };
        let (before, token) = load(*revision, None).map_err(|_| Error::Unavailable)?;
        *revision = Some(before);
        if Instant::now() >= self.deadline {
            return Err(Error::Timeout);
        }
        let Some(fresh) = refresh(&token)? else {
            return Ok(token);
        };
        let (_, saved) = load(*revision, Some(fresh)).map_err(|_| Error::Unavailable)?;
        if Instant::now() >= self.deadline {
            return Err(Error::Timeout);
        }
        Ok(saved)
    }
}

// Renew the existing sign-in at most once, before inspecting and calling
// the approved tool. Only reads can retry after an unauthorized response.
fn write_token(
    app: &AppHandle,
    id: &ConnectionIdV1,
    project: &relay::Project,
    server: Option<&server::Server>,
    revision: u64,
    deadline: Instant,
) -> std::result::Result<Token, oauth::Error> {
    TokenRequest {
        id,
        service: Service::Custom,
        project,
        server,
        deadline,
    }
    .token(app, &mut Some(revision), false, || {})
}

// The service call never holds the state lock. A grant or session change
// during the call discards even a successful result. A renewed sign-in that
// arrives after the caller's read deadline is still saved for the next read.
fn read(
    app: &AppHandle,
    query: Query,
    deadline: Instant,
    live: &std::sync::Weak<writes::Relay>,
    remote: Option<&server::Request>,
    delivered: tokio::sync::oneshot::Receiver<()>,
) -> Answer {
    let server = remote.map(|r| &r.server);
    if remote.is_some_and(|r| !r.current()) {
        return Answer::Unavailable;
    }
    match &query.action {
        Action::FinishWrite { .. } => {
            return writes::result_at(&app.state::<Mail>(), &query, delivered, server);
        }
        Action::WithdrawWrite { .. } => {
            let answer = writes::cancel_at(&app.state::<Mail>(), &query, server);
            if matches!(answer, Answer::Withdrawn) {
                writes::changed(app);
            }
            return answer;
        }
        _ => {}
    }
    let mut marks = None;
    let id = &query.connection_id;
    let service = query.action.service();
    let mut revision = None;
    let mut load_failure = Answer::Retry;
    let request = TokenRequest {
        id,
        service,
        project: &query.project,
        server,
        deadline,
    };
    let prepare = |force| {
        request.token(app, &mut revision, force, || {
            load_failure = Answer::Unavailable
        })
    };
    let answer = with_token(service, prepare, |token: Token| {
        if remote.is_some_and(|r| !r.current()) {
            return Err(oauth::Error::Unavailable);
        }
        match &query.action {
            Action::Read(thread) => {
                oauth::get_thread(&token, thread, deadline).map(Answer::Messages)
            }
            Action::Search(text) => {
                oauth::search_threads(&token, text, deadline).map(Answer::Threads)
            }
            Action::RequestWrite { tool, .. } => {
                marks = None;
                oauth::custom::inspect(
                    &token,
                    tool,
                    &mut marks,
                    &writes::observe(app, id),
                    deadline,
                )
            }
            action @ (Action::ListTools | Action::CallTool { .. } | Action::ListWrites) => {
                oauth::custom::read(&token, action, &writes::observe(app, id), deadline, || {
                    if remote.is_none_or(|r| r.current()) {
                        Ok(())
                    } else {
                        Err(oauth::Error::Unavailable)
                    }
                })
            }
            action => oauth::read_issues(&token, action, deadline).map(Answer::Issues),
        }
    });
    let Some(revision) = revision else {
        return load_failure;
    };
    let requesting = matches!(query.action, Action::RequestWrite { .. });
    // The relay writes the expiration refusal before dropping its registration.
    let answer = access(
        app,
        || {},
        |book| finish(book, id, revision, requesting, answer),
    )
    .unwrap_or(Answer::Retry);
    if !requesting {
        return answer;
    }
    match answer {
        Answer::Tools(_) if marks.is_none() => Answer::Changed,
        Answer::Tools(tools) => writes::ask(
            app,
            query,
            revision,
            live,
            tools,
            marks,
            (deadline, delivered, remote),
        )
        .unwrap_or(Answer::Retry),
        other => other,
    }
}

// Only an unauthorized resource response merits one forced exchange.
// Never retry a failed token exchange or a workspace mismatch.
fn with_token<T>(
    service: Service,
    mut prepare: impl FnMut(bool) -> std::result::Result<T, oauth::Error>,
    mut call: impl FnMut(T) -> std::result::Result<Answer, oauth::Error>,
) -> std::result::Result<Answer, oauth::Error> {
    match call(prepare(false)?) {
        Err(oauth::Error::Reconnect) if !service.is_mail() => call(prepare(true)?),
        other => other,
    }
}

fn finish(
    book: &mut Accounts<impl accounts::Vault>,
    id: &ConnectionIdV1,
    revision: u64,
    requesting: bool,
    answer: std::result::Result<Answer, oauth::Error>,
) -> Result<Answer> {
    if revision != book.find(id)?.revision {
        return Err("unavailable");
    }
    Ok(match answer {
        Ok(response) => response,
        Err(oauth::Error::Reconnect | oauth::Error::WrongAccount) => {
            book.edit(id, |a| a.needs_sign_in = true)?;
            if requesting {
                Answer::Reconnect
            } else {
                Answer::Unavailable
            }
        }
        Err(oauth::Error::Forbidden) if requesting => Answer::NoAccess,
        Err(oauth::Error::TooLong) => Answer::TooLong,
        Err(_) => Answer::Retry,
    })
}

fn reason(error: oauth::Error) -> &'static str {
    match error {
        oauth::Error::InvalidAddress => "custom_invalid_address",
        oauth::Error::NoSelfRegistration => "custom_no_self_registration",
        oauth::Error::NoTools => "custom_no_tools",
        oauth::Error::Cancelled => "cancelled",
        oauth::Error::InvalidClient => "invalid_client",
        oauth::Error::TooLong => "too_long",
        oauth::Error::Timeout => "timeout",
        oauth::Error::SignIn => "sign_in",
        oauth::Error::WrongAccount => "wrong_account",
        oauth::Error::Reconnect => "reconnect",
        oauth::Error::Forbidden | oauth::Error::Unavailable => "unavailable",
    }
}

#[tauri::command]
pub(crate) fn mail_supported(webview: Webview) -> bool {
    crate::full_window::caller(&webview).is_some() && relay::supported()
}

async fn settings(
    app: AppHandle,
    webview: Webview,
    action: impl FnOnce(&AppHandle) -> Result<SettingsOutcome> + Send + 'static,
) -> Result<Value> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    tauri::async_runtime::spawn_blocking(move || {
        let outcome = action(&app)?;
        let passive = outcome == SettingsOutcome::PassiveRead;
        let (missing, unconfirmed, confirm_host) = match outcome {
            SettingsOutcome::Ok | SettingsOutcome::PassiveRead => (false, false, None),
            SettingsOutcome::Cancelled => return Ok(Value::Null),
            SettingsOutcome::MissingSignIn => (true, false, None),
            SettingsOutcome::UnconfirmedRevocation => (false, true, None),
            SettingsOutcome::ConfirmSignInHost(host) => (false, false, Some(host)),
        };
        let proved = server::proved_servers(&app);
        let read = |book: &mut Accounts<SystemSignIns>| {
            let connections: Vec<_> = book
                .rows()
                .iter()
                .map(|row| {
                    json!({
                        "service":row.service, "renewalPending": row.renewal_pending(),
                        "id": row.id, "name": row.name, "address": row.address,
                        "projects": row.projects, "temporary": row.temporary,
                        "serverProjects": row.servers.iter().map(|g| g.view(&proved)).collect::<Vec<_>>(),
                        "rules": row.rules.iter().map(|r| json!({
                            "id":r.id, "project":r.project, "tool":r.tool
                        })).collect::<Vec<_>>(),
                        "needsSignIn": row.needs_sign_in, "removing": row.removing, "unsaved": row.unsaved
                    })
                })
                .collect();
            let mut reply = json!({
                "connections": connections,
                "missingSignIn": missing,
                "unconfirmedRevocation": unconfirmed,
                "issuesHost": oauth::ISSUES_HOST
            });
            if let Some(host) = confirm_host {
                reply["confirmSignInHost"] = json!(host);
            }
            Ok(reply)
        };
        if passive {
            crate::keystore::without_prompts(|| with_accounts(&app, read))
        } else {
            with_accounts(&app, read)
        }
    })
    .await
    .map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn mail_connections(
    app: AppHandle,
    webview: Webview,
    passive: Option<bool>,
) -> Result<Value> {
    settings(app, webview, move |_| {
        Ok(if passive == Some(true) {
            SettingsOutcome::PassiveRead
        } else {
            SettingsOutcome::Ok
        })
    })
    .await
}

// The backend sees only the terminal identity. Match its registered
// project to this desktop's grants, never to a server-supplied account.
#[tauri::command]
pub(crate) async fn mail_agent_connections(
    app: AppHandle,
    webview: Webview,
    profile: String,
    agent_id: dure_app::AgentIdV1,
    session: dure_app::AgentSpawnParentV1,
) -> Result<Vec<ConnectionIdV1>> {
    use crate::dure_backend_transport::{app_root, DureBackendTransportState};
    use dure_backend_client::{route_authority, DureBackendRouteV1};

    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let transport = app.state::<DureBackendTransportState>();
    let body = json!({"schemaVersion":1, "agentId":agent_id, "session":session});
    let operation = "apps.project.v1";
    let (answer, server) = if profile == "local" {
        let local = relay::local().ok_or("unavailable")?;
        let route = DureBackendRouteV1::Exact {
            authority: route_authority::authority_for(&local),
        };
        let answer = transport
            .request(
                &app_root().map_err(|_| "unavailable")?,
                &route,
                operation,
                body,
                None,
            )
            .await
            .map_err(|_| "unavailable")?;
        (answer.result, None)
    } else {
        // A profile may pin several machines. Only the connection that
        // answers this read can prove which one's grants to show.
        let proof = server::proof_for(&app, &profile).ok_or("unavailable")?;
        let machine = transport
            .one_machine_in(
                app_root().map_err(|_| "unavailable")?,
                &profile,
                Some(&proof),
            )
            .await
            .map_err(|_| "unavailable")?;
        if !machine.matches_server(&proof) {
            return Err("unavailable");
        }
        let answer = machine
            .request_result(operation, body)
            .await
            .map_err(|_| "unavailable")?;
        if !server::current(&app, &proof) {
            return Err("unavailable");
        }
        (
            answer,
            Some(server::Server::of(&proof).ok_or("unavailable")?),
        )
    };
    if answer["schemaVersion"] != 1 {
        return Err("unavailable");
    }
    let project: relay::Project =
        serde_json::from_value(answer["project"].clone()).map_err(|_| "unavailable")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::keystore::without_prompts(|| {
            with_accounts(&app, |book| {
                Ok(book
                    .rows()
                    .iter()
                    .filter(|row| {
                        !row.removing && !row.unsaved && row.granted(&project, server.as_ref())
                    })
                    .map(|row| row.id.clone())
                    .collect())
            })
        })
    })
    .await
    .map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn mail_connect(
    app: AppHandle,
    webview: Webview,
    name: Option<String>,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |_| Ok(()))?;
        let auth = match oauth::connect(app) {
            Ok(auth) => auth,
            Err(oauth::Error::Cancelled) => return Ok(SettingsOutcome::Cancelled),
            Err(error) => return Err(reason(error)),
        };
        with_accounts(app, |book| book.connect(Service::Mail, None, name, auth))?;
        Ok(SettingsOutcome::Ok)
    })
    .await
}

fn sign_in_issues(app: &AppHandle, previous: Option<&ConnectionIdV1>) -> Result<SettingsOutcome> {
    let confirmed = if let Some(id) = previous {
        // An expired access token can still have a valid refresh grant.
        // Keep the old row for retry until the service confirms revocation.
        let lock = renewal_lock(id)?;
        let _guard = lock.lock().map_err(|_| STORAGE)?;
        let token = with_accounts(app, |book| {
            let row = book.find(id)?;
            if row.service != Service::Issues || !row.needs_sign_in || row.removing {
                return Err("unavailable");
            }
            book.token(id)
        })?;
        oauth::revoke_issues(&token).map_err(reason)?
    } else {
        true
    };
    let auth = match oauth::connect_issues(app) {
        Ok(auth) => auth,
        Err(oauth::Error::Cancelled) => return Ok(SettingsOutcome::Cancelled),
        Err(error) => return Err(reason(error)),
    };
    let issued = auth.token.clone();
    let result = with_accounts(app, |book| {
        book.connect(Service::Issues, previous, None, auth)
    });
    if result.is_err() {
        let _ = oauth::revoke_issues(&issued);
        result?;
    }
    if let Some(id) = previous {
        clear_renewal_lock(id);
    }
    Ok(if confirmed {
        SettingsOutcome::Ok
    } else {
        SettingsOutcome::MissingSignIn
    })
}

#[tauri::command]
pub(crate) async fn issues_connect(app: AppHandle, webview: Webview) -> Result<Value> {
    settings(app, webview, |app| {
        with_accounts(app, |book| {
            if book.rows().iter().any(|row| row.service == Service::Issues) {
                return Err("duplicate");
            }
            Ok(())
        })?;
        sign_in_issues(app, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn custom_connect(
    app: AppHandle,
    webview: Webview,
    address: String,
    sign_in_host: Option<String>,
) -> Result<Value> {
    settings(app, webview, move |app| {
        sign_in_custom(app, &address, None, sign_in_host.as_deref())
    })
    .await
}

fn sign_in_custom(
    app: &AppHandle,
    raw: &str,
    previous: Option<&ConnectionIdV1>,
    confirmed_sign_in_host: Option<&str>,
) -> Result<SettingsOutcome> {
    let (address, host) = oauth::custom::parse_custom_address(raw).map_err(reason)?;
    let old_token = if let Some(id) = previous {
        let lock = renewal_lock(id)?;
        let _guard = lock.lock().map_err(|_| STORAGE)?;
        with_accounts(app, |book| {
            let row = book.find(id)?;
            if row.service != Service::Custom
                || !row.needs_sign_in
                || row.removing
                || row.address != address.as_str()
            {
                return Err("unavailable");
            }
            book.optional_token(id)
        })?
    } else {
        with_accounts(app, |book| {
            book.check_new(Service::Custom, address.as_str())
        })?;
        None
    };
    let (auth, name) = match oauth::custom::connect(app, address, host, confirmed_sign_in_host) {
        Ok(oauth::custom::ConnectOutcome::Connected(auth, name)) => (auth, name),
        Ok(oauth::custom::ConnectOutcome::ConfirmSignInHost(sign_in_host)) => {
            return Ok(SettingsOutcome::ConfirmSignInHost(sign_in_host));
        }
        Err(oauth::Error::Cancelled) => return Ok(SettingsOutcome::Cancelled),
        Err(error) => return Err(reason(error)),
    };
    let issued = auth.token.clone();
    finish_custom_sign_in(
        &issued,
        old_token,
        || {
            with_accounts(app, |book| {
                book.connect(Service::Custom, previous, Some(name), auth)
            })
        },
        |bytes| oauth::custom::revoke_until(bytes, Instant::now() + REVOKE_DEADLINE),
        || {
            if let Some(id) = previous {
                clear_renewal_lock(id);
            }
        },
    )
}

fn finish_custom_sign_in(
    issued: &[u8],
    old_token: Option<zeroize::Zeroizing<Vec<u8>>>,
    save: impl FnOnce() -> Result<()>,
    mut revoke: impl FnMut(&[u8]) -> std::result::Result<bool, oauth::Error>,
    on_saved: impl FnOnce(),
) -> Result<SettingsOutcome> {
    if let Err(error) = save() {
        let _ = revoke(issued);
        return Err(error);
    }
    on_saved();
    // An unclear or failing revocation never stops signing in again.
    if let Some(old) = old_token {
        let _ = revoke(&old);
    }
    Ok(SettingsOutcome::Ok)
}

#[tauri::command]
pub(crate) async fn mail_projects(
    app: AppHandle,
    webview: Webview,
    servers: Option<bool>,
) -> Result<Value> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let projects: Vec<_> = if servers.unwrap_or(false) {
        server::choices(&app)
            .await
            .into_iter()
            .map(|g| json!({"project":g.view(&BTreeMap::new()),"name":g.name}))
            .collect()
    } else {
        relay::projects()
            .await
            .ok_or("unavailable")?
            .into_iter()
            .map(|(project, name)| json!({"project":project,"name":name}))
            .collect()
    };
    Ok(json!({"projects":projects,"complete":true}))
}

#[tauri::command]
pub(crate) async fn mail_project(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
    project: relay::Project,
    server: Option<String>,
    allow: bool,
) -> Result<Value> {
    if let Some(key) = server {
        if !mail_supported(webview.clone()) {
            return Err("unavailable");
        }
        let selected = if allow {
            Some(
                server::choices(&app)
                    .await
                    .into_iter()
                    .find(|g| g.key() == key && g.project == project)
                    .ok_or("unavailable")?,
            )
        } else {
            None
        };
        return settings(app, webview, move |app| {
            if let Some(g) = selected.as_ref() {
                if !g.proved(app) {
                    return Err("unavailable");
                }
            }
            with_accounts(app, |book| server::edit(book, &id, &key, selected))?;
            Ok(SettingsOutcome::Ok)
        })
        .await;
    }
    if allow
        && (crate::full_window::caller(&webview).is_none()
            || !relay::supported()
            || !relay::projects()
                .await
                .ok_or("unavailable")?
                .iter()
                .any(|(item, _)| item == &project))
    {
        return Err("unavailable");
    }
    settings(app, webview, move |app| {
        with_accounts(app, |book| book.set_project(&id, project, allow))?;
        if !allow {
            let _ = with_accounts(app, Accounts::save_restrictions);
        }
        Ok(SettingsOutcome::Ok)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_remove_rule(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
    rule_id: String,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |book| book.remove_rule(&id, &rule_id))?;
        Ok(SettingsOutcome::Ok)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_reconnect(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
    sign_in_host: Option<String>,
) -> Result<Value> {
    settings(app, webview, move |app| {
        let target = with_accounts(app, |book| {
            let row = book.find(&id)?;
            if row.removing || row.unsaved {
                return Err(STORAGE);
            }
            if !row.service.is_mail() && !row.needs_sign_in {
                return Err("duplicate");
            }
            Ok((row.service, row.address.clone()))
        })?;
        match target {
            (Service::Issues, _) => return sign_in_issues(app, Some(&id)),
            (Service::Custom, address) => {
                return sign_in_custom(app, &address, Some(&id), sign_in_host.as_deref());
            }
            (Service::Mail, _) => {}
        }
        let token = with_accounts(app, |book| book.token(&id))?;
        let auth = match oauth::reconnect(app, &token) {
            Ok(auth) => auth,
            Err(oauth::Error::Cancelled) => return Ok(SettingsOutcome::Cancelled),
            Err(error) => return Err(reason(error)),
        };
        with_accounts(app, |book| {
            book.connect(Service::Mail, Some(&id), None, auth)
        })?;
        Ok(SettingsOutcome::Ok)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_disconnect(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |book| book.begin_removal(&id))?;
        persist_restriction(app, &id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_retry(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
) -> Result<Value> {
    settings(app, webview, move |app| persist_restriction(app, &id)).await
}

// Keep a retry row on an inconclusive service or storage failure for fixed
// services. Custom disconnects always try revocation once and finish removal
// locally, reporting when the service did not confirm revocation.
fn persist_restriction(app: &AppHandle, id: &ConnectionIdV1) -> Result<SettingsOutcome> {
    // Persist the disabled row before waiting on any network operation.
    let Ok(service) = with_accounts(app, |book| book.persist_restriction(id)) else {
        return Ok(SettingsOutcome::Ok);
    };
    let lock = match service {
        Service::Mail => None,
        Service::Issues | Service::Custom => Some(renewal_lock(id)?),
    };
    let _guard = match &lock {
        Some(mutex) => Some(mutex.lock().map_err(|_| STORAGE)?),
        None => None,
    };
    let ready = with_accounts(app, |book| {
        book.save_renewal(id)?;
        let row = book.find(id)?;
        if !row.removing {
            return Ok(None);
        }
        Ok(Some((row.revoked, book.revocation(id)?)))
    });
    let Ok(Some((revoked, token))) = ready else {
        return Ok(SettingsOutcome::Ok);
    };
    if service == Service::Custom {
        let outcome = custom_disconnect_outcome(revoked, token, |bytes| {
            oauth::custom::revoke_until(bytes, Instant::now() + REVOKE_DEADLINE)
        });
        if with_accounts(app, |book| book.finish_removal(id)).is_ok() {
            clear_renewal_lock(id);
            return Ok(outcome);
        }
        return Ok(SettingsOutcome::Ok);
    }
    let confirmed = match token {
        None => Ok(revoked),
        Some(bytes) => match service {
            Service::Mail => oauth::revoke(&bytes).map(|()| true),
            Service::Issues => oauth::revoke_issues(&bytes),
            Service::Custom => unreachable!(),
        },
    };
    let Ok(confirmed) = confirmed else {
        return Ok(SettingsOutcome::Ok);
    };
    if with_accounts(app, |book| book.finish_removal(id)).is_ok() {
        clear_renewal_lock(id);
    }
    if !confirmed {
        return Ok(SettingsOutcome::MissingSignIn);
    }
    Ok(SettingsOutcome::Ok)
}

#[test]
fn per_connection_renewal_locks_do_not_block_other_connections() {
    let first = ConnectionIdV1::parse("11111111111111111111111111111111").unwrap();
    let second = ConnectionIdV1::parse("22222222222222222222222222222222").unwrap();
    let first_lock = renewal_lock(&first).unwrap();
    let second_lock = renewal_lock(&second).unwrap();
    let _held = first_lock.lock().unwrap();
    assert!(first_lock.try_lock().is_err());
    assert!(second_lock.try_lock().is_ok());
    drop(_held);
    clear_renewal_lock(&first);
    clear_renewal_lock(&second);
}

fn custom_disconnect_outcome(
    revoked: bool,
    token: Option<zeroize::Zeroizing<Vec<u8>>>,
    revoke: impl FnOnce(&[u8]) -> std::result::Result<bool, oauth::Error>,
) -> SettingsOutcome {
    match token {
        None if revoked => SettingsOutcome::Ok,
        None => SettingsOutcome::MissingSignIn,
        Some(bytes) => match revoke(&bytes) {
            Ok(true) => SettingsOutcome::Ok,
            Ok(false) | Err(_) => SettingsOutcome::UnconfirmedRevocation,
        },
    }
}

#[test]
fn custom_disconnect_always_finishes_and_distinguishes_missing_from_unconfirmed() {
    let bytes = || Some(zeroize::Zeroizing::new(b"token".to_vec()));
    assert_eq!(
        custom_disconnect_outcome(false, bytes(), |_| Ok(true)),
        SettingsOutcome::Ok
    );
    assert_eq!(
        custom_disconnect_outcome(false, bytes(), |_| Ok(false)),
        SettingsOutcome::UnconfirmedRevocation
    );
    assert_eq!(
        custom_disconnect_outcome(false, bytes(), |_| Err(oauth::Error::Unavailable)),
        SettingsOutcome::UnconfirmedRevocation
    );
    assert_eq!(
        custom_disconnect_outcome(false, bytes(), |_| Err(oauth::Error::Timeout)),
        SettingsOutcome::UnconfirmedRevocation
    );
    assert_eq!(
        custom_disconnect_outcome(false, None, |_| unreachable!()),
        SettingsOutcome::MissingSignIn
    );
    assert_eq!(
        custom_disconnect_outcome(true, None, |_| unreachable!()),
        SettingsOutcome::Ok
    );
}

#[test]
fn custom_reconnect_succeeds_even_when_old_token_revocation_is_unclear_or_fails() {
    let old = || Some(zeroize::Zeroizing::new(b"old-token".to_vec()));
    for outcome in [Ok(true), Ok(false), Err(oauth::Error::Timeout)] {
        let mut revoked = Vec::new();
        let mut cleared = false;
        let result = finish_custom_sign_in(
            b"new-token",
            old(),
            || Ok(()),
            |bytes| {
                revoked.push(bytes.to_vec());
                outcome
            },
            || cleared = true,
        );
        assert_eq!(result, Ok(SettingsOutcome::Ok));
        assert!(cleared);
        assert_eq!(revoked, vec![b"old-token".to_vec()]);
    }
    let mut revoked = Vec::new();
    let mut cleared = false;
    let result = finish_custom_sign_in(
        b"new-token",
        old(),
        || Err("storage"),
        |bytes| {
            revoked.push(bytes.to_vec());
            Ok(true)
        },
        || cleared = true,
    );
    assert_eq!(result, Err("storage"));
    assert!(!cleared);
    assert_eq!(revoked, vec![b"new-token".to_vec()]);
}

#[test]
fn a_tracker_unauthorized_response_gets_one_renewal_but_an_exchange_failure_gets_none() {
    use oauth::Error;
    let mut attempts = vec![];
    let result = with_token(
        Service::Issues,
        |force| {
            attempts.push(force);
            Ok(force)
        },
        |fresh| {
            if fresh {
                Ok(Answer::Issues(vec![]))
            } else {
                Err(Error::Reconnect)
            }
        },
    );
    assert!(matches!(result, Ok(Answer::Issues(_))));
    assert_eq!(attempts, [false, true]);
    for (service, exchange_fails, expected) in [
        (Service::Issues, false, 2),
        (Service::Issues, true, 1),
        (Service::Custom, false, 2),
        (Service::Custom, true, 1),
        (Service::Mail, false, 1),
    ] {
        let mut exchanges = 0;
        let result = with_token(
            service,
            |_| {
                exchanges += 1;
                if exchange_fails {
                    Err(Error::Reconnect)
                } else {
                    Ok(())
                }
            },
            |()| Err(Error::Reconnect),
        );
        assert!(matches!(result, Err(Error::Reconnect)));
        assert_eq!(exchanges, expected);
    }
}
