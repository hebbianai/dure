//! The desktop owns every grant. The key and SSH endpoint come from this app's
//! successful login, never from the remote catalog or an agent's arguments.
use super::{
    access,
    accounts::{Accounts, Vault},
    relay::{self, Project},
    writes, Answer, ConnectionIdV1, Result,
};
use crate::dure_backend_transport::{
    app_root, key_digest, DureBackendTransportState, PreferredKeys, ProvenServer,
};
use dure_app::app_sign_in::{
    relay::{
        valid_issue_id, valid_search, valid_tool_arguments, valid_tool_name, ActionV1 as Action,
        QueryV1 as Query, SnapshotV1 as Snapshot, WriteCallerV1, MAX_QUERY_BYTES,
    },
    server::{
        FromDesktopV1 as FromDesktop, FromServerV1 as FromServer, OpenV1 as Open, MAX_ENVELOPE,
        SILENCE,
    },
};
use dure_backend_client::{
    pinned_keys_of, read_catalog, selected_profile, server_apps, AppsStream, ProfileEndpoint,
    ProfileTransport, RuntimeConfig, SelectedProfile, WipedBytes, MAX_RESPONSE_BYTES, SERVER_APPS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Weak},
    time::{Duration, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _},
    sync::{mpsc, oneshot, Notify},
    time::{timeout, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Server {
    address: String,
    port: u16,
    user: String,
    key: [u8; 32],
}

impl Server {
    fn target(&self, profile: &str, host: Option<&str>) -> Value {
        let mut target = json!({"source":"ssh","hostId":profile,
            "remote":{"host":self.address,"user":self.user,"port":self.port}});
        if let Some(host) = host {
            target["appHostId"] = json!(host);
        }
        target
    }

    pub fn profiles(&self, app: &AppHandle) -> Vec<String> {
        let proofs = app.state::<DureBackendTransportState>().proven_servers();
        let profiles = proofs
            .borrow()
            .iter()
            .filter(|(_, proof)| Self::of(proof).as_ref() == Some(self))
            .map(|(name, _)| name.clone())
            .collect();
        profiles
    }
    pub(super) fn of(proof: &ProvenServer) -> Option<Self> {
        Self::at(&proof.selected.profile.transport, key_digest(&proof.key))
    }

    fn at(transport: &ProfileTransport, key: [u8; 32]) -> Option<Self> {
        let ProfileTransport::Ssh {
            host,
            port,
            user,
            endpoint: ProfileEndpoint::UnixSocket { .. },
            ..
        } = transport
        else {
            return None;
        };
        Some(Self {
            address: host.clone(),
            port: *port,
            user: user.clone(),
            key,
        })
    }

    fn same_login(&self, other: &Self) -> bool {
        (&self.address, self.port, &self.user) == (&other.address, other.port, &other.user)
    }

    fn pinned_by(&self, selected: &SelectedProfile) -> Option<bool> {
        if Self::at(&selected.profile.transport, self.key).as_ref() != Some(self) {
            return Some(false);
        }
        Some(
            pinned_keys_of(selected)
                .ok()?
                .iter()
                .any(|key| key_digest(key) == self.key),
        )
    }

    /// None where it can't be known.
    fn still_pinned(&self, root: &Path, profile: &str) -> Option<bool> {
        // The entry alone names the login. Another server's files don't matter here.
        let catalog = read_catalog(root).ok()?;
        let same_login = catalog
            .profiles
            .iter()
            .find(|saved| saved.id == profile)
            .and_then(|saved| Self::at(&saved.transport, self.key))
            .is_some_and(|server| server == *self);
        if !same_login {
            return Some(false);
        }
        match selected_profile(root, &RuntimeConfig::default(), Some(profile)) {
            Ok(selected) => self.pinned_by(&selected),
            Err(error)
                if [
                    "backend_transport_profile_unavailable",
                    "backend_transport_host_key_not_pinned",
                ]
                .contains(&error.code()) =>
            {
                Some(false)
            }
            Err(_) => None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub server: Server,
    pub project: Project,
    pub name: String,
    profile: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(skip)]
    used: Option<(String, u64)>,
}

impl Grant {
    pub fn remember(&mut self, agent: &str) {
        self.used = Some((
            agent.to_owned(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        ));
    }
    pub fn key(&self) -> String {
        let key = serde_json::to_vec(&(&self.server, &self.project)).expect("grant");
        format!("{:x}", Sha256::digest(key))
    }
    pub fn view(&self, proved: &BTreeMap<String, Server>) -> Value {
        self.view_in(app_root().ok().as_deref(), proved)
    }
    fn view_in(&self, root: Option<&Path>, proved: &BTreeMap<String, Server>) -> Value {
        let changed = route(&self.server, [&self.profile], proved, None, |name| {
            self.server.still_pinned(root?, name)
        }) == Route::OtherKey;
        let mut project = json!(self.project);
        project["remote"] = json!({"key":self.key(),"server":self.profile,"user":self.server.user,
            "target":self.server.target(&self.profile,self.host.as_deref()),
            "name":self.name,"keyChanged":changed,"used":self.used.as_ref().map(|(agent,at)|json!({"agent":agent,"at":at}))});
        project
    }
}

pub(super) fn edit(
    book: &mut Accounts<impl Vault>,
    id: &ConnectionIdV1,
    key: &str,
    grant: Option<Grant>,
    proved: &BTreeMap<String, Server>,
) -> Result<()> {
    let row = book.find(id)?;
    if row.removing || (grant.is_some() && row.unsaved) {
        return Err("storage");
    }
    if let Some(g) = grant {
        if row.needs_sign_in
            || g.key() != key
            || proved.get(&g.profile) != Some(&g.server)
            || row.servers.iter().any(|s| s.key() == key)
        {
            return Err("unavailable");
        }
        book.edit(id, |a| {
            a.servers.retain(|old| {
                !old.server.same_login(&g.server)
                    || old.project != g.project
                    || proved.values().any(|server| server == &old.server)
            });
            a.servers.push(g);
        })
    } else {
        if !row.servers.iter().any(|s| s.key() == key) {
            return Err("unavailable");
        }
        book.restrict(id, |a| a.servers.retain(|g| g.key() != key))?;
        let _ = book.save_restrictions();
        Ok(())
    }
}

pub(super) fn proof_for(app: &AppHandle, profile: &str) -> Option<ProvenServer> {
    let proofs = app.state::<DureBackendTransportState>().proven_servers();
    let proof = proofs.borrow().get(profile)?.clone();
    let selected =
        selected_profile(&app_root().ok()?, &RuntimeConfig::default(), Some(profile)).ok()?;
    (proof.selected.same_connection_identity(&selected)
        && selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|c| c == SERVER_APPS))
    .then_some(proof)
}

pub(super) fn current(app: &AppHandle, proof: &ProvenServer) -> bool {
    proof_for(app, &proof.selected.profile.id).is_some_and(|now| {
        now.key == proof.key && proof.selected.same_connection_identity(&now.selected)
    })
}

fn name(value: &str) -> Option<String> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return None;
    }
    Some(writes::visible(value))
}

struct Catalog {
    scope: String,
    rows: Vec<Grant>,
}

impl Catalog {
    fn contains(&self, project: &Project) -> bool {
        self.rows.iter().any(|row| &row.project == project)
    }
}

async fn catalog(app: &AppHandle, proof: &ProvenServer) -> Option<Catalog> {
    let server = Server::of(proof)?;
    let (_, reply) = server_apps(
        &proof.selected,
        &RuntimeConfig::default(),
        &proof.key,
        None,
        &json!(Open::Catalog {}),
        || current(app, proof),
    )
    .await
    .ok()?;
    let scope = reply["scopeId"].as_str()?;
    let rows = reply["projects"].as_array()?;
    if reply["complete"] != true || rows.len() > 128 || scope.is_empty() || scope.len() > 256 {
        return None;
    }
    let mut seen = BTreeSet::new();
    let rows = rows
        .iter()
        .map(|row| {
            let project = Project {
                id: dure_app::ProjectIdV1::new(row["id"].as_str()?).ok()?,
                scope_id: scope.into(),
                root_id: row["rootId"].as_str()?.into(),
                repository_id: row["repositoryId"].as_str()?.into(),
            };
            if [&project.root_id, &project.repository_id]
                .iter()
                .any(|s| s.is_empty() || s.len() > 512)
                || !seen.insert(project.id.clone())
            {
                return None;
            }
            Some(Grant {
                server: server.clone(),
                project,
                name: name(row["displayName"].as_str()?)?,
                profile: proof.selected.profile.id.clone(),
                host: proof.selected.app_host_id.clone(),
                used: None,
            })
        })
        .collect::<Option<_>>()?;
    Some(Catalog {
        scope: scope.into(),
        rows,
    })
}

pub(super) async fn choices(app: &AppHandle) -> Vec<Grant> {
    let proofs = app.state::<DureBackendTransportState>().proven_servers();
    let mut jobs = tokio::task::JoinSet::new();
    let mut seen = BTreeSet::new();
    let profiles: Vec<_> = proofs.borrow().keys().cloned().collect();
    for profile in &profiles {
        if let Some(proof) = proof_for(app, profile) {
            let Some(identity) = Server::of(&proof) else {
                continue;
            };
            if !seen.insert(identity) {
                continue;
            }
            let owner = app.clone();
            jobs.spawn(async move { catalog(&owner, &proof).await });
        }
    }
    let mut result = vec![];
    while let Some(job) = jobs.join_next().await {
        if let Ok(Some(catalog)) = job {
            result.extend(catalog.rows)
        }
    }
    result.sort_by(|a, b| (&a.profile, &a.name).cmp(&(&b.profile, &b.name)));
    result
}

static CHANGED: Notify = Notify::const_new();
pub(super) fn changed() {
    CHANGED.notify_one();
}

pub(super) fn preferred_keys(book: &Accounts<impl Vault>) -> PreferredKeys {
    let mut keys = PreferredKeys::new();
    for grant in book.rows().iter().flat_map(|row| &row.servers) {
        keys.entry(grant.profile.clone())
            .or_default()
            .insert(grant.server.key);
    }
    keys
}

pub(super) fn proved_servers(app: &AppHandle) -> BTreeMap<String, Server> {
    let proofs = app.state::<DureBackendTransportState>().proven_servers();
    let profiles: Vec<_> = proofs.borrow().keys().cloned().collect();
    profiles
        .into_iter()
        .filter_map(|profile| {
            let identity = Server::of(&proof_for(app, &profile)?)?;
            Some((profile, identity))
        })
        .collect()
}

type Versions = Vec<(ConnectionIdV1, u64)>;
fn wanted(book: &Accounts<impl Vault>) -> BTreeMap<Server, (BTreeSet<String>, Versions)> {
    let mut hosts = BTreeMap::<Server, (BTreeSet<String>, Versions)>::new();
    for row in book.rows().iter().filter(|row| row.active()) {
        for g in &row.servers {
            let (profiles, ids) = hosts.entry(g.server.clone()).or_default();
            profiles.insert(g.profile.clone());
            ids.push((row.id.clone(), row.revision));
        }
    }
    hosts
}

#[derive(Debug, PartialEq, Eq)]
enum Route<'a> {
    Proved(&'a str),
    Missing,
    OtherKey,
    Replaced,
}

// A profile is a way to reach a server, not part of the grant. A change
// to one route cannot retire a server still proved through another route.
fn route<'a, 'b>(
    server: &Server,
    granted: impl IntoIterator<Item = &'b String> + Copy,
    proved: &'a BTreeMap<String, Server>,
    catalog: Option<&BTreeSet<String>>,
    pinned: impl Fn(&str) -> Option<bool>,
) -> Route<'a> {
    if let Some((profile, _)) = proved.iter().find(|(_, key)| *key == server) {
        return Route::Proved(profile);
    }
    if !granted.into_iter().any(|name| proved.contains_key(name)) {
        return Route::Missing;
    }
    let mut absent = true;
    for name in granted {
        match pinned(name) {
            Some(true) if proved.contains_key(name) => return Route::OtherKey,
            Some(false) => (),
            _ => absent = false,
        }
    }
    // Even a saved profile that no grant names can still pin this server.
    let Some(profiles) = catalog else {
        return Route::Missing;
    };
    if !absent {
        return Route::Missing;
    }
    for name in profiles {
        if !granted.into_iter().any(|id| id == name) && pinned(name) != Some(false) {
            return Route::Missing;
        }
    }
    Route::Replaced
}

struct Worker {
    versions: Versions,
    proof: ProvenServer,
    // Dropping this sender interrupts backoff. A registered worker sends
    // Removed on the next heartbeat instead of abruptly dropping SSH.
    _stop: tokio::sync::watch::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

// Changes on another server leave this registration and all its cards alone.
pub(super) fn start(app: AppHandle) {
    let mut loaded = Some(
        app.state::<DureBackendTransportState>()
            .loading_key_preferences(),
    );
    tauri::async_runtime::spawn(async move {
        let mut proofs = app.state::<DureBackendTransportState>().proven_servers();
        let mut workers = BTreeMap::<Server, Worker>::new();
        loop {
            let owner = app.clone();
            let next = tokio::task::spawn_blocking(move || {
                crate::keystore::without_prompts(|| access(&owner, || {}, |book| Ok(wanted(book))))
            })
            .await;
            if let Some(done) = loaded.take() {
                done();
            }
            if let Ok(Ok(next)) = next {
                workers.retain(|key, worker| {
                    next.get(key).is_some_and(|(_, v)| *v == worker.versions)
                        && current(&app, &worker.proof)
                        && !worker.task.is_finished()
                });
                let proved = proved_servers(&app);
                let root = app_root().ok();
                let catalog = root
                    .as_deref()
                    .and_then(|root| read_catalog(root).ok())
                    .map(|catalog| {
                        catalog
                            .profiles
                            .into_iter()
                            .map(|profile| profile.id)
                            .collect()
                    });
                for (server, (saved, versions)) in next {
                    if workers.contains_key(&server) {
                        continue;
                    }
                    let profile = match route(&server, &saved, &proved, catalog.as_ref(), |name| {
                        server.still_pinned(root.as_deref()?, name)
                    }) {
                        Route::Proved(profile) => profile,
                        Route::Missing | Route::OtherKey => continue,
                        Route::Replaced => {
                            remove_stale(&app, &server, Change::ServerReplaced);
                            continue;
                        }
                    };
                    let Some(proof) = proof_for(&app, profile)
                        .filter(|p| Server::of(p).as_ref() == Some(&server))
                    else {
                        continue;
                    };
                    let worker_proof = proof.clone();
                    let owner = app.clone();
                    let key = server.clone();
                    let (stop, mut stopped) = tokio::sync::watch::channel(());
                    let task = tokio::spawn(async move {
                        let mut delay = Duration::from_secs(3);
                        while current(&owner, &proof) {
                            let started = Instant::now();
                            let _ = connect(&owner, &key, &proof, &stopped).await;
                            if started.elapsed() >= Duration::from_secs(60) {
                                delay = Duration::from_secs(3);
                            }
                            tokio::select! {
                                _ = stopped.changed() => return,
                                _ = tokio::time::sleep(delay) => (),
                            }
                            delay = (delay * 2).min(Duration::from_secs(120));
                        }
                        changed();
                    });
                    workers.insert(
                        server,
                        Worker {
                            versions,
                            proof: worker_proof,
                            _stop: stop,
                            task,
                        },
                    );
                }
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            }
            tokio::select! {
                _ = CHANGED.notified() => (),
                update = proofs.changed() => {
                    if update.is_err() {
                        break;
                    }
                    // A restored terminal can be visible before the first proof.
                    let _ = app.emit("mail-connections-changed", "server");
                },
            }
        }
        for (_, worker) in workers {
            worker.task.abort();
        }
    });
}

// Failure to reach a server is neither a replacement nor an empty catalog.
enum Change<'a> {
    ServerReplaced,
    Catalog(&'a Catalog),
}

fn remove_stale(app: &AppHandle, server: &Server, change: Change<'_>) {
    let _ = crate::keystore::without_prompts(|| {
        super::with_accounts(app, |book| reconcile(book, server, change))
    });
}

fn reconcile(book: &mut Accounts<impl Vault>, server: &Server, change: Change<'_>) -> Result<()> {
    let stale = |g: &Grant| {
        &g.server == server
            && match change {
                Change::ServerReplaced => true,
                Change::Catalog(catalog) => {
                    g.project.scope_id == catalog.scope && !catalog.contains(&g.project)
                }
            }
    };
    let ids = book
        .rows()
        .iter()
        .filter(|row| row.servers.iter().any(stale))
        .map(|r| r.id.clone())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(());
    }
    for id in ids {
        book.restrict(&id, |row| row.servers.retain(|g| !stale(g)))?;
    }
    book.save_restrictions()
}

async fn connect(
    app: &AppHandle,
    key: &Server,
    proof: &ProvenServer,
    stopped: &tokio::sync::watch::Receiver<()>,
) -> Option<()> {
    let catalog = catalog(app, proof).await?;
    remove_stale(app, key, Change::Catalog(&catalog));
    let (grants, versions): (Vec<_>, Versions) = access(
        app,
        || {},
        |book| {
            let versions = wanted(book).remove(key).ok_or("unavailable")?.1;
            Ok((
                book.rows()
                    .iter()
                    .filter(|a| a.active())
                    .filter_map(|a| {
                        let projects: BTreeSet<_> = a
                            .servers
                            .iter()
                            .filter(|g| &g.server == key && catalog.contains(&g.project))
                            .map(|g| g.project.clone())
                            .collect();
                        (!projects.is_empty()).then(|| relay::Grant {
                            service: a.service,
                            connection_id: a.id.clone(),
                            account: a.label(),
                            projects,
                        })
                    })
                    .collect(),
                versions,
            ))
        },
    )
    .ok()?;
    if grants.is_empty() {
        return None;
    }
    let computer = tokio::task::spawn_blocking(dure_phone_hub::host::this_box_label)
        .await
        .ok()?;
    let open = Open::Register {
        computer,
        snapshot: Snapshot {
            schema_version: 1,
            grants,
        },
    };
    let still_granted = || {
        stopped.has_changed().is_ok()
            && access(
                app,
                || {},
                |book| {
                    Ok(versions.iter().all(|(id, revision)| {
                        book.find(id)
                            .is_ok_and(|row| row.active() && row.revision == *revision)
                    }))
                },
            ) == Ok(true)
    };
    let (stream, hello) = server_apps(
        &proof.selected,
        &RuntimeConfig::default(),
        &proof.key,
        Some(&catalog.scope),
        &json!(&open),
        || current(app, proof) && still_granted(),
    )
    .await
    .ok()?;
    if hello["registered"] != true {
        return None;
    }
    let Open::Register { snapshot, .. } = open else {
        return None;
    };
    let registration = writes::register_server(app, key).ok()?;
    let _guard = Disconnect(app, key, Arc::downgrade(&registration));
    serve(
        app,
        stream,
        still_granted,
        proof,
        &catalog.rows,
        &snapshot,
        &registration,
    )
    .await
}

struct Disconnect<'a>(&'a AppHandle, &'a Server, Weak<writes::Relay>);
impl Drop for Disconnect<'_> {
    fn drop(&mut self) {
        writes::disconnected(self.0, self.1, &self.2);
    }
}

type Probe = (u64, relay::Check, oneshot::Sender<Option<bool>>);
#[derive(Clone)]
pub(super) struct Request {
    pub server: Server,
    pub profile: String,
    host: Option<String>,
    pub agent: String,
    pub project: String,
    id: u64,
    checks: mpsc::Sender<Probe>,
    finished: mpsc::UnboundedSender<u64>,
}

impl Request {
    pub fn same_request(&self, other: &Self) -> bool {
        self.id == other.id && self.checks.same_channel(&other.checks)
    }

    pub async fn may_show(&self) -> bool {
        self.check(relay::Check::Current).await != Some(false) && !self.closed()
    }

    pub fn unsent(&self) -> Option<Answer> {
        (!self.closed()).then_some(Answer::Changed)
    }

    pub fn finished(&self) {
        let _ = self.finished.send(self.id);
    }

    pub fn closed(&self) -> bool {
        self.checks.is_closed()
    }

    pub fn current(&self) -> bool {
        tauri::async_runtime::block_on(self.check(relay::Check::Current)) == Some(true)
    }

    pub async fn check(&self, check: relay::Check) -> Option<bool> {
        let (tx, rx) = oneshot::channel();
        self.checks.try_send((self.id, check, tx)).ok()?;
        timeout(SILENCE, rx).await.ok()?.ok()?
    }
    pub fn view(&self) -> Value {
        json!({"profile":self.profile,"agent":self.agent,"project":self.project,"server":self.profile,"target":self.server.target(&self.profile,self.host.as_deref())})
    }
}

// Check the complete untrusted action again at the desktop boundary. The
// enclosing request's owner must agree with the one in a write action.
fn valid(query: &Query, caller: &WriteCallerV1) -> bool {
    if [&caller.session.session_id, &caller.session.workspace_id]
        .iter()
        .any(|s| s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control))
        || WipedBytes::encode(query, MAX_QUERY_BYTES).is_err()
    {
        return false;
    }
    match &query.action {
        Action::Read(id) => {
            (1..=128).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric())
        }
        Action::Search(text) | Action::SearchIssues(text) => valid_search(text),
        Action::GetIssue(id) => valid_issue_id(id),
        Action::ListWrites | Action::ListTools => true,
        Action::CallTool { tool, arguments } => {
            valid_tool_name(tool) && valid_tool_arguments(arguments)
        }
        Action::RequestWrite {
            tool,
            arguments,
            caller: owner,
        } => owner == caller && valid_tool_name(tool) && valid_tool_arguments(arguments),
        Action::WithdrawWrite {
            ticket,
            caller: owner,
        }
        | Action::FinishWrite {
            ticket,
            caller: owner,
        } => owner == caller && ConnectionIdV1::parse(ticket).is_some(),
    }
}

pub(super) fn used(
    app: &AppHandle,
    remote: &Request,
    project: &Project,
    id: &ConnectionIdV1,
    revision: u64,
) -> bool {
    let updated = access(
        app,
        || {},
        |book| {
            let row = book.find(id)?;
            if row.revision != revision || !row.allows(row.service, project, Some(&remote.server)) {
                return Err("unavailable");
            }
            book.record_use(id, &remote.server, project, &remote.agent)
        },
    );
    if updated.is_ok() {
        let _ = app.emit("mail-connections-changed", "usage");
    }
    updated.is_ok()
}

// The blocking worker may outlive the deadline. It keeps only this app's
// slot and can no longer confirm a proposal or a result.
async fn run_until(
    slot: Arc<tokio::sync::Semaphore>,
    deadline: Instant,
    work: impl FnOnce() -> Answer + Send + 'static,
) -> Answer {
    let Ok(permit) = slot.try_acquire_owned() else {
        return Answer::Retry;
    };
    let run = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    match tokio::time::timeout_at(deadline, run).await {
        Ok(Ok(reply)) if Instant::now() < deadline => reply,
        _ => Answer::Retry,
    }
}

async fn serve(
    app: &AppHandle,
    mut stream: AppsStream,
    still_granted: impl Fn() -> bool,
    proof: &ProvenServer,
    rows: &[Grant],
    snapshot: &Snapshot,
    registration: &Arc<writes::Relay>,
) -> Option<()> {
    type Completed = (u64, Answer, Option<oneshot::Sender<()>>);
    enum Event {
        Input(usize),
        Probe(Probe),
        Completed(Box<Completed>),
        Finished(u64),
    }
    let (checks, mut probes) = mpsc::channel::<Probe>(32);
    let (finished, mut ends) = mpsc::unbounded_channel();
    let mut slots = BTreeMap::new();
    let (answers, mut complete) = mpsc::channel::<Completed>(1);
    let mut requests = BTreeMap::<u64, oneshot::Sender<Option<bool>>>::new();
    let mut sequence = 0u64;
    let mut last = 0u64;
    let mut busy = false;
    let mut receipt: Option<Option<oneshot::Sender<()>>> = None;
    let mut line = WipedBytes(Vec::new());
    let mut heard = SystemTime::now();
    let mut expires = Instant::now() + SILENCE;
    loop {
        let mut reader = stream
            .output()
            .take((MAX_ENVELOPE + 1 - line.0.len()) as u64);
        let event = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(expires) => return None,
            Some(id) = ends.recv() => Event::Finished(id),
            n = reader.read_until(b'\n', &mut line.0) => Event::Input(n.ok()?),
            Some(probe) = probes.recv() => Event::Probe(probe),
            Some(result) = complete.recv() => Event::Completed(Box::new(result)),
        };
        // On a sleeping computer the monotonic clock can stop. Refuse stale
        // input (including an old ping) before it can refresh the lease.
        if heard.elapsed().ok()? >= SILENCE || !current(app, proof) {
            return None;
        }
        if !still_granted() {
            // Let the server retire this registration before closing SSH.
            let mut bytes = serde_json::to_vec(&FromDesktop::Removed).ok()?;
            bytes.push(b'\n');
            tokio::time::timeout_at(expires, async {
                stream.input().write_all(&bytes).await?;
                stream.input().shutdown().await?;
                tokio::io::copy(
                    &mut stream.output().take(MAX_RESPONSE_BYTES as u64),
                    &mut tokio::io::sink(),
                )
                .await
            })
            .await
            .ok()?
            .ok()?;
            return None;
        }
        let frame = match event {
            Event::Finished(id) => FromDesktop::Finished(id),
            Event::Input(n) => {
                if n == 0 || !line.0.ends_with(b"\n") {
                    return None;
                }
                let frame = serde_json::from_slice::<FromServer>(&line.0).ok()?;
                line = WipedBytes(Vec::new());
                match frame {
                    FromServer::Ping(i) => {
                        heard = SystemTime::now();
                        expires = Instant::now() + SILENCE;
                        FromDesktop::Pong(i)
                    }
                    FromServer::Received { id, accepted } => {
                        if id != last {
                            return None;
                        }
                        let delivered = receipt.take()?;
                        if let Some(delivered) = delivered.filter(|_| accepted) {
                            let _ = delivered.send(());
                        }
                        busy = false;
                        continue;
                    }
                    FromServer::Checked { id, current } => {
                        if let Some(tx) = requests.remove(&id) {
                            let _ = tx.send(current);
                        }
                        continue;
                    }
                    FromServer::Ask {
                        id,
                        agent,
                        caller,
                        query,
                    } => {
                        if busy
                            || id <= last
                            || !valid(&query, &caller)
                            || !snapshot.grants.iter().any(|g| {
                                g.connection_id == query.connection_id
                                    && g.service == query.action.service()
                                    && g.projects.contains(&query.project)
                            })
                        {
                            return None;
                        }
                        last = id;
                        let g = rows.iter().find(|g| g.project == query.project)?;
                        let remote = Request {
                            server: g.server.clone(),
                            profile: g.profile.clone(),
                            host: g.host.clone(),
                            agent: name(&agent)?,
                            project: g.name.clone(),
                            id,
                            checks: checks.clone(),
                            finished: finished.clone(),
                        };
                        let owner = app.clone();
                        let live = Arc::downgrade(registration);
                        let tx = answers.clone();
                        let end = Instant::now() + super::relay::READ_DEADLINE;
                        busy = true;
                        let asking = matches!(query.action, Action::RequestWrite { .. });
                        let slot = slots
                            .entry(query.connection_id.clone())
                            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(1)))
                            .clone();
                        tokio::spawn(async move {
                            let (notify, delivered) = oneshot::channel();
                            let reply = run_until(slot, end, move || {
                                remote.answer(&owner, *query, end, &live, delivered)
                            })
                            .await;
                            let delivered = relay::confirms(asking, &reply).then_some(notify);
                            let _ = tx.try_send((id, reply, delivered));
                        });
                        continue;
                    }
                }
            }
            Event::Probe((request, check, reply)) => {
                requests.retain(|_, tx| !tx.is_closed());
                if requests.len() >= 32 {
                    continue;
                }
                sequence = sequence.checked_add(1)?;
                requests.insert(sequence, reply);
                FromDesktop::Check {
                    id: sequence,
                    request,
                    check,
                }
            }
            Event::Completed(result) => {
                let (id, answer, notify) = *result;
                receipt = Some(notify);
                FromDesktop::Answer { id, answer }
            }
        };
        let mut bytes = WipedBytes::encode(&frame, MAX_RESPONSE_BYTES - 1).ok()?;
        bytes.0.push(b'\n');
        tokio::time::timeout_at(expires, stream.input().write_all(&bytes.0))
            .await
            .ok()?
            .ok()?;
    }
}

impl Request {
    fn answer(
        &self,
        app: &AppHandle,
        query: Query,
        deadline: Instant,
        live: &Weak<writes::Relay>,
        delivered: oneshot::Receiver<()>,
    ) -> Answer {
        let key = query.connection_id.clone();
        let project = query.project.clone();
        let Ok(revision) = access(app, || {}, |book| Ok(book.find(&key)?.revision)) else {
            return Answer::Unavailable;
        };
        // A ticket lookup is not another use of the service. Writes record
        // their own handoff even when the requester never collects the result.
        let lookup = matches!(
            query.action,
            Action::FinishWrite { .. } | Action::WithdrawWrite { .. }
        );
        let reply = super::read(app, query, deadline.into_std(), live, Some(self), delivered);
        if matches!(
            reply,
            Answer::Unavailable | Answer::Retry | Answer::Reconnect
        ) {
            return reply;
        }
        let read = !lookup
            && matches!(
                reply,
                Answer::Messages(_)
                    | Answer::Threads(_)
                    | Answer::Issues(_)
                    | Answer::Tools(_)
                    | Answer::ToolResult(_)
            );
        if !self.current()
            || Instant::now() >= deadline
            || (read && !used(app, self, &project, &key, revision))
        {
            return Answer::Unavailable;
        }
        reply
    }
}

#[cfg(test)]
pub(super) fn fixture(profile: &str) -> Request {
    Request {
        server: Server {
            address: format!("{profile}.example"),
            port: 22,
            user: "sprout".into(),
            key: [7; 32],
        },
        profile: profile.into(),
        host: None,
        agent: "Robin".into(),
        project: "Garden".into(),
        id: 1,
        checks: mpsc::channel(1).0,
        finished: mpsc::unbounded_channel().0,
    }
}

#[cfg(test)]
pub(super) fn test_grant(profile: &str, project: Project) -> Grant {
    let r = fixture(profile);
    Grant {
        server: r.server,
        project,
        name: r.project,
        profile: r.profile,
        host: r.host,
        used: None,
    }
}

#[cfg(test)]
pub(super) fn test_allow(
    book: &mut Accounts<impl Vault>,
    id: &ConnectionIdV1,
    grant: &Grant,
) -> Result<()> {
    let proved = BTreeMap::from([(grant.profile.clone(), grant.server.clone())]);
    edit(book, id, &grant.key(), Some(grant.clone()), &proved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::{accounts::tests::custom_book, Service};

    fn project() -> Project {
        Project {
            id: dure_app::ProjectIdV1::new("garden").unwrap(),
            root_id: "root".into(),
            scope_id: "scope".into(),
            repository_id: "repo".into(),
        }
    }

    #[cfg(unix)]
    fn granted_on(proof: &ProvenServer) -> Grant {
        let mut grant = test_grant(&proof.selected.profile.id, project());
        grant.server = Server::of(proof).unwrap();
        grant
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_pin_keeps_the_grant_but_cannot_use_it() {
        use crate::dure_backend_transport::{ask, two_key_server};
        let (home, state, selected) = two_key_server(true);
        let pins = pinned_keys_of(&selected).unwrap();
        let original = granted_on(&ProvenServer {
            selected: selected.clone(),
            key: pins[1].clone(),
        });
        let server = &original.server;
        let (mut book, id) = custom_book("https://library.example/mcp", project());
        test_allow(&mut book, &id, &original).unwrap();
        let saved = wanted(&book).remove(server).unwrap().0;
        let pinned = |_: &str| server.pinned_by(&selected);
        let mut proved = BTreeMap::new();
        assert_eq!(
            route(server, &saved, &proved, Some(&saved), pinned),
            Route::Missing
        );

        ask(&state, home.path()).await.unwrap();
        let other = Server::of(&state.proven_servers().borrow()[&original.profile]).unwrap();
        proved.insert(original.profile.clone(), other.clone());
        assert_eq!(
            route(server, &saved, &proved, Some(&saved), pinned),
            Route::OtherKey
        );
        assert!(!wanted(&book).contains_key(&other));
        let row = book.find(&id).unwrap();
        assert!(!row.allows(Service::Custom, &project(), Some(&other)));
        assert!(row.allows(Service::Custom, &project(), Some(server)));
        assert!(json!(original).get("keyChanged").is_none());

        proved.insert("another".into(), server.clone());
        assert_eq!(
            route(server, &saved, &proved, Some(&saved), pinned),
            Route::Proved("another")
        );
        proved.remove("another");
        let mut pair = saved.clone();
        pair.insert("another".into());
        for other_pin in [Some(true), None] {
            assert_eq!(
                route(server, &pair, &proved, Some(&pair), |name| {
                    if name == "another" {
                        other_pin
                    } else {
                        Some(false)
                    }
                }),
                Route::Missing
            );
        }
        std::fs::remove_file(home.path().join("known-hosts")).unwrap();
        assert_eq!(pinned(&original.profile), None);
        assert_eq!(
            route(server, &saved, &proved, Some(&saved), pinned),
            Route::Missing
        );
        state.close().await;
    }

    #[test]
    fn a_saved_profile_without_grants_can_keep_a_pin_alive() {
        let old = test_grant("Cedar", project());
        let mut other = old.server.clone();
        other.key = [8; 32];
        let granted = BTreeSet::from([old.profile.clone()]);
        let proved = BTreeMap::from([(old.profile.clone(), other.clone()), ("Fir".into(), other)]);
        let catalog = BTreeSet::from([old.profile.clone(), "Fir".into()]);
        for (pin, expected) in [
            (Some(true), Route::Missing),
            (Some(false), Route::Replaced),
            (None, Route::Missing),
        ] {
            let pinned = |name: &str| if name == "Fir" { pin } else { Some(false) };
            assert_eq!(
                route(&old.server, &granted, &proved, Some(&catalog), pinned),
                expected
            );
        }
        assert_eq!(
            route(&old.server, &granted, &proved, None, |_| Some(false)),
            Route::Missing
        );
    }

    #[cfg(unix)]
    #[test]
    fn losing_the_pin_or_changing_the_login_retires_the_grant() {
        use crate::dure_backend_transport::two_key_server;
        let (_home, _state, selected) = two_key_server(true);
        let pins = pinned_keys_of(&selected).unwrap();
        let proof = |key| ProvenServer {
            selected: selected.clone(),
            key,
        };
        let current = granted_on(&proof(pins[0].clone()));
        let proved = BTreeMap::from([(current.profile.clone(), current.server.clone())]);
        for change in 0..4 {
            let mut old = granted_on(&proof(pins[1].clone()));
            match change {
                0 => old.server.key = [7; 32],
                1 => old.server.address = "fir.example".into(),
                2 => old.server.port = 2000,
                _ => old.server.user = "leaf".into(),
            }
            let (mut book, id) = custom_book("https://library.example/mcp", project());
            test_allow(&mut book, &id, &old).unwrap();
            let saved = wanted(&book).remove(&old.server).unwrap().0;
            let decision = route(&old.server, &saved, &proved, Some(&saved), |_| {
                old.server.pinned_by(&selected)
            });
            assert_eq!(decision, Route::Replaced);
            reconcile(&mut book, &old.server, Change::ServerReplaced).unwrap();
            assert!(book.find(&id).unwrap().servers.is_empty());
        }
    }

    #[test]
    fn allowing_again_keeps_a_permission_still_proved_elsewhere() {
        let old = test_grant("Cedar", project());
        let mut now = old.clone();
        now.server.key = [8; 32];
        for still_proved in [true, false] {
            let (mut book, id) = custom_book("https://library.example/mcp", project());
            let mut proved = BTreeMap::from([(old.profile.clone(), old.server.clone())]);
            edit(&mut book, &id, &old.key(), Some(old.clone()), &proved).unwrap();
            let before = book.last_revision;
            assert!(edit(&mut book, &id, &now.key(), Some(now.clone()), &proved).is_err());
            assert_eq!(book.last_revision, before);
            proved.insert(now.profile.clone(), now.server.clone());
            if still_proved {
                proved.insert("Fir".into(), old.server.clone());
            }
            edit(&mut book, &id, &now.key(), Some(now.clone()), &proved).unwrap();
            assert_eq!(book.last_revision, before + 1);
            let row = book.find(&id).unwrap();
            assert_eq!(row.servers.len(), if still_proved { 2 } else { 1 });
            assert_eq!(row.granted(&old.project, Some(&old.server)), still_proved);
            assert!(row.granted(&now.project, Some(&now.server)));
        }
    }

    #[test]
    fn allowing_again_through_another_profile_of_the_login_leaves_one_entry() {
        let (mut book, id) = custom_book("https://library.example/mcp", project());
        let mut old = test_grant("Cedar", project());
        old.profile = "another".into();
        test_allow(&mut book, &id, &old).unwrap();
        let mut now = test_grant("Cedar", project());
        now.server.key = [8; 32];
        let proved = BTreeMap::from([
            (old.profile.clone(), now.server.clone()),
            (now.profile.clone(), now.server.clone()),
        ]);
        edit(&mut book, &id, &now.key(), Some(now.clone()), &proved).unwrap();
        let row = book.find(&id).unwrap();
        assert_eq!(row.servers.len(), 1);
        assert!(row.granted(&now.project, Some(&now.server)));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_saved_profile_of_the_same_login_answers_for_a_pin() {
        use crate::dure_backend_transport::two_key_server;
        use dure_backend_client::test_support::{replace_catalog_profiles, write_owner_file};
        let (home, _state, selected) = two_key_server(true);
        let root = home.path();
        let pins = pinned_keys_of(&selected).unwrap();
        let proof = |key: usize| ProvenServer {
            selected: selected.clone(),
            key: pins[key].clone(),
        };
        let old = granted_on(&proof(1));
        let proved = BTreeMap::from([(old.profile.clone(), Server::of(&proof(0)).unwrap())]);
        let both = std::fs::read_to_string(root.join("known-hosts")).unwrap();
        let first = both.lines().next().unwrap();
        write_owner_file(&root.join("first"), format!("{first}\n").as_bytes(), false);
        std::fs::create_dir(root.join("unreadable")).unwrap();

        let saved = std::fs::read(root.join("backend-profiles.json")).unwrap();
        let saved: Value = serde_json::from_slice(&saved).unwrap();
        let profile = |id: &str, host: &str, copy: &str| {
            let mut profile = saved["profiles"][0].clone();
            profile["id"] = json!(id);
            profile["default"] = json!(id == old.profile);
            profile["transport"]["host"] = json!(host);
            profile["ssh"] = json!({ "knownHostsFile": root.join(copy) });
            profile
        };
        let here = old.server.address.as_str();
        let granted = BTreeSet::from([old.profile.clone()]);
        let names = BTreeSet::from([old.profile.clone(), "another".into()]);
        for (host, copy, expected) in [
            (here, "known-hosts", Route::Missing),
            (here, "unreadable", Route::Missing),
            (here, "first", Route::Replaced),
            (here, "gone", Route::Replaced),
            ("fir.example", "known-hosts", Route::Replaced),
            ("fir.example", "unreadable", Route::Replaced),
            ("fir.example", "gone", Route::Replaced),
        ] {
            replace_catalog_profiles(
                root,
                vec![
                    profile(&old.profile, here, "first"),
                    profile("another", host, copy),
                ],
            );
            let decision = route(&old.server, &granted, &proved, Some(&names), |name| {
                old.server.still_pinned(root, name)
            });
            assert_eq!(decision, expected, "{host} {copy}");
            let view = old.view_in(Some(root), &proved);
            assert_eq!(view["remote"]["keyChanged"], false);
        }

        replace_catalog_profiles(root, vec![profile(&old.profile, here, "known-hosts")]);
        let changed = |proved: &BTreeMap<_, _>| {
            old.view_in(Some(root), proved)["remote"]["keyChanged"].clone()
        };
        assert_eq!(changed(&proved), true);
        assert_eq!(changed(&BTreeMap::new()), false);
    }

    #[test]
    fn allowing_again_changes_only_that_apps_project_on_that_profile() {
        let (mut book, id) = custom_book("https://library.example/mcp", project());
        let another = book.rows()[0].id.clone();
        let old = test_grant("Cedar", project());
        let mut other_project = old.clone();
        other_project.project.root_id = "other".into();
        let other_profile = test_grant("Fir", project());
        for grant in [&old, &other_project, &other_profile] {
            test_allow(&mut book, &id, grant).unwrap();
        }
        test_allow(&mut book, &another, &old).unwrap();
        let mut now = old.clone();
        now.server.key = [8; 32];
        let before = book.last_revision;
        test_allow(&mut book, &id, &now).unwrap();
        assert_eq!(book.last_revision, before + 1);
        let row = book.find(&id).unwrap();
        assert_eq!(row.servers.len(), 3);
        assert!(!row.granted(&old.project, Some(&old.server)));
        for grant in [&now, &other_project, &other_profile] {
            assert!(row.granted(&grant.project, Some(&grant.server)));
        }
        assert!(book
            .find(&another)
            .unwrap()
            .granted(&old.project, Some(&old.server)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_restart_proves_the_granted_key_when_the_server_holds_both() {
        use crate::dure_backend_transport::{ask, two_key_server};
        let (home, state, _) = two_key_server(false);
        ask(&state, home.path()).await.unwrap();
        let grant = granted_on(&state.proven_servers().borrow()["remote"]);
        let (mut book, id) = custom_book("https://library.example/mcp", project());
        test_allow(&mut book, &id, &grant).unwrap();
        state.close().await;

        let mut book = crate::mail::accounts::tests::reopen(book);
        let (home, state, selected) = two_key_server(true);
        state.prefer_keys(preferred_keys(&book));
        ask(&state, home.path()).await.unwrap();
        let proof = state.proven_servers().borrow()["remote"].clone();
        assert_eq!(proof.key, pinned_keys_of(&selected).unwrap()[1]);
        let server = Server::of(&proof).unwrap();
        let machine = state
            .one_machine_in(home.path().to_owned(), "remote", Some(&proof))
            .await
            .unwrap();
        assert!(machine.matches_server(&proof));
        assert!(book
            .find(&id)
            .unwrap()
            .allows(Service::Custom, &project(), Some(&server)));
        edit(&mut book, &id, &grant.key(), None, &BTreeMap::new()).unwrap();
        assert!(preferred_keys(&book).is_empty());
        state.close().await;
    }

    #[test]
    fn reconnect_only_retires_missing_projects_in_the_answering_backend() {
        let (mut book, id) = custom_book("https://library.example/mcp", project());
        let first = test_grant("Cedar", project());
        let mut second = first.clone();
        second.profile = "Fir".into();
        second.project.scope_id = "other".into();
        for grant in [&first, &second] {
            test_allow(&mut book, &id, grant).unwrap();
        }

        let mut catalog = Catalog {
            scope: first.project.scope_id.clone(),
            rows: vec![first.clone()],
        };
        let revision = book.find(&id).unwrap().revision;
        reconcile(&mut book, &first.server, Change::Catalog(&catalog)).unwrap();
        let row = book.find(&id).unwrap();
        assert!(row.allows(Service::Custom, &second.project, Some(&first.server)));
        assert!(row.allows(Service::Custom, &first.project, Some(&first.server)));
        assert_eq!(row.revision, revision);

        catalog.rows.clear();
        reconcile(&mut book, &first.server, Change::Catalog(&catalog)).unwrap();
        let row = book.find(&id).unwrap();
        assert!(!row.allows(Service::Custom, &first.project, Some(&first.server)));
        assert!(row.allows(Service::Custom, &second.project, Some(&first.server)));

        reconcile(&mut book, &first.server, Change::ServerReplaced).unwrap();
        assert!(book.find(&id).unwrap().servers.is_empty());
    }

    #[test]
    fn a_replacement_profile_reaches_the_same_grant_and_remove_ends_it() {
        let project = project();
        let (mut book, id) = custom_book("https://library.example/mcp", project.clone());
        let first = test_grant("Cedar", project.clone());
        let mut second = first.clone();
        second.profile = "another".into();
        let key = second.key();
        assert_eq!(key, first.key());
        test_allow(&mut book, &id, &first).unwrap();
        let other = BTreeMap::from([(second.profile.clone(), second.server.clone())]);
        assert!(edit(&mut book, &id, &key, Some(second.clone()), &other).is_err());

        let row = book.find(&id).unwrap();
        assert!(row.granted(&project, Some(&second.server)));
        assert!(!row.granted(&project, Some(&fixture("Fir").server)));
        let mut replaced = project.clone();
        replaced.scope_id = "another".into();
        assert!(!row.granted(&replaced, Some(&second.server)));

        let saved = wanted(&book).remove(&first.server).unwrap().0;
        let unpinned = |_: &str| Some(false);
        let mut proved = BTreeMap::new();
        assert_eq!(
            route(&first.server, &saved, &proved, Some(&saved), unpinned),
            Route::Missing
        );
        proved.insert(second.profile.clone(), second.server.clone());
        assert_eq!(
            route(&first.server, &saved, &proved, Some(&saved), unpinned),
            Route::Proved(&second.profile)
        );
        proved.insert(first.profile.clone(), fixture("Fir").server);
        assert_eq!(
            route(&first.server, &saved, &proved, Some(&saved), unpinned),
            Route::Proved(&second.profile)
        );
        // Also cover a pair of entries already saved by an earlier build.
        book.edit(&id, |row| row.servers.push(second.clone()))
            .unwrap();
        edit(&mut book, &id, &key, None, &BTreeMap::new()).unwrap();
        assert!(!book
            .find(&id)
            .unwrap()
            .allows(Service::Custom, &project, Some(&first.server)));
        assert!(!wanted(&book).contains_key(&first.server));
        proved.remove(&second.profile);
        assert_eq!(
            route(&first.server, &saved, &proved, Some(&saved), unpinned),
            Route::Replaced
        );
    }

    #[tokio::test]
    async fn a_timeout_can_show_a_delivered_ticket_but_never_send_or_claim_a_disconnect() {
        let mut request = fixture("Cedar");
        let (tx, mut rx) = mpsc::channel(2);
        request.checks = tx;
        // The server answers a session inspection timeout with unknown.
        let timeouts = async {
            for _ in 0..2 {
                let (_, _, reply) = rx.recv().await.unwrap();
                reply.send(None).unwrap();
            }
        };
        let press = async {
            assert!(request.may_show().await);
            assert_ne!(request.check(relay::Check::Current).await, Some(true));
            assert!(matches!(request.unsent(), Some(Answer::Changed)));
        };
        tokio::join!(timeouts, press);
        let ended = async {
            let (_, _, reply) = rx.recv().await.unwrap();
            reply.send(Some(false)).unwrap();
        };
        assert!(!tokio::join!(ended, request.may_show()).1);
        drop(rx);
        assert!(!request.may_show().await);
        assert!(request.unsent().is_none());
    }

    #[test]
    fn same_project_id_does_not_share_grants_or_survive_a_replacement() {
        let p = project();
        let (mut book, id) = custom_book("https://library.example/mcp", p.clone());
        book.edit(&id, |a| a.projects.clear()).unwrap();
        let g = test_grant("Cedar", p.clone());
        let key = g.key();
        test_allow(&mut book, &id, &g).unwrap();
        book.record_use(&id, &g.server, &p, "Robin").unwrap();
        let row = book.find(&id).unwrap();
        let saved = json!(row);
        assert_eq!(saved["projects"], json!([]));
        assert!(!saved.to_string().contains("Robin"));
        let mut future = saved.clone();
        let mut unsupported = json!(g);
        unsupported["server"]["newCondition"] = json!("required");
        future["servers"].as_array_mut().unwrap().push(unsupported);
        let restored = serde_json::from_value::<crate::mail::accounts::Account>(future).unwrap();
        assert_eq!(restored.servers.len(), 1);
        assert_eq!(restored.servers[0].key(), key);
        assert_eq!(
            row.servers[0].view(&BTreeMap::new())["remote"]["used"]["agent"],
            "Robin"
        );
        assert!(!row.permits(Service::Custom, &p));
        assert!(row.allows(Service::Custom, &p, Some(&g.server)));
        for change in 0..8 {
            let mut other = g.clone();
            match change {
                0 => other.server.key = [8; 32],
                1 => other.server.port = 2000,
                2 => other.server.address = "fir.example".into(),
                3 => other.server.user = "leaf".into(),
                4 => other.project.scope_id = "other".into(),
                5 => other.project.repository_id = "other".into(),
                6 => other.project.root_id = "other".into(),
                _ => other.project.id = dure_app::ProjectIdV1::new("other").unwrap(),
            }
            assert_ne!(key, other.key());
            assert!(!row.allows(Service::Custom, &other.project, Some(&other.server)));
        }
        let revision = row.revision;
        edit(&mut book, &id, &key, None, &BTreeMap::new()).unwrap();
        assert!(!book.find(&id).unwrap().active());
        // A service response already in flight cannot cross revocation.
        assert!(super::super::finish(
            &mut book,
            &id,
            revision,
            false,
            Ok(Answer::Messages(vec![]))
        )
        .is_err());
        test_allow(&mut book, &id, &g).unwrap();
        let late = Ok(Answer::Messages(vec![]));
        assert!(super::super::finish(&mut book, &id, revision, false, late).is_err());
    }

    #[tokio::test]
    async fn slow_service_times_out_only_its_own_slot() {
        let slot = Arc::new(tokio::sync::Semaphore::new(1));
        let (send, wait) = std::sync::mpsc::channel();
        let slow = run_until(
            slot.clone(),
            Instant::now() + Duration::from_millis(25),
            move || {
                let _ = wait.recv_timeout(Duration::from_secs(3));
                Answer::Pending("a".repeat(32))
            },
        )
        .await;
        assert!(matches!(slow, Answer::Retry));
        assert!(!relay::confirms(true, &slow));
        assert_eq!(slot.available_permits(), 0);
        let other = run_until(
            Arc::new(tokio::sync::Semaphore::new(1)),
            Instant::now() + SILENCE,
            || Answer::Declined,
        )
        .await;
        assert!(matches!(other, Answer::Declined));
        send.send(()).unwrap();
    }

    #[test]
    fn an_empty_terminal_identity_cannot_open_a_card() {
        let mut owner = WriteCallerV1 {
            agent: dure_app::AgentIdV1::new("reader").unwrap(),
            session: dure_app::AgentSpawnParentV1 {
                session_id: "term".into(),
                workspace_id: "work".into(),
            },
            pid: 1,
            start_marker: "start".into(),
        };
        let query = Query {
            connection_id: ConnectionIdV1::parse(&"a".repeat(32)).unwrap(),
            project: project(),
            action: Action::ListTools,
        };
        assert!(valid(&query, &owner));
        owner.session.session_id.clear();
        assert!(!valid(&query, &owner));
        owner.session.session_id = "term".into();
        owner.session.workspace_id.clear();
        assert!(!valid(&query, &owner));
    }

    #[test]
    fn a_name_cannot_hide_an_override_or_spill_into_another_line() {
        assert!(name("Robin\nDeny").is_none());
        assert!(name(&"x".repeat(257)).is_none());
        assert_eq!(name("Robin\u{202e}").unwrap(), "Robin\\u{202e}");
    }

    #[tokio::test]
    async fn a_late_request_cannot_move_to_a_new_stream() {
        let mut request = fixture("Cedar");
        let (tx, mut rx) = mpsc::channel(1);
        request.checks = tx;
        let check = request.check(relay::Check::Current);
        let refuse = async {
            let (id, _, reply) = rx.recv().await.unwrap();
            assert_eq!(id, 1);
            reply.send(Some(false)).unwrap();
        };
        assert_eq!(tokio::join!(check, refuse).0, Some(false));
        drop(rx);
        let _replacement = fixture("Cedar");
        assert_eq!(request.check(relay::Check::Current).await, None);
    }
}
