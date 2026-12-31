//! The desktop owns every grant. The key and SSH endpoint come from this app's
//! successful login, never from the remote catalog or an agent's arguments.
use super::{
    access,
    accounts::{Accounts, Vault},
    relay::{self, Project},
    writes, Answer, ConnectionIdV1, Result,
};
use crate::dure_backend_transport::{app_root, DureBackendTransportState, ProvenServer};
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
    selected_profile, server_apps, AppsStream, ProfileEndpoint, ProfileTransport, RuntimeConfig,
    WipedBytes, MAX_RESPONSE_BYTES, SERVER_APPS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
    time::SystemTime,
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
    fn of(proof: &ProvenServer) -> Option<Self> {
        let ProfileTransport::Ssh {
            host,
            port,
            user,
            endpoint: ProfileEndpoint::UnixSocket { .. },
            ..
        } = &proof.selected.profile.transport
        else {
            return None;
        };
        Some(Self {
            address: host.clone(),
            port: *port,
            user: user.clone(),
            key: Sha256::digest(serde_json::to_vec(&(&proof.key.key_type, &proof.key.blob)).ok()?)
                .into(),
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub server: Server,
    pub project: Project,
    pub name: String,
    profile: String,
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
        let key = serde_json::to_vec(&(&self.server, &self.project, &self.profile)).expect("grant");
        format!("{:x}", Sha256::digest(key))
    }
    pub fn view(&self) -> Value {
        let mut project = json!(self.project);
        project["remote"] = json!({"key":self.key(),"server":self.profile,"user":self.server.user,
            "name":self.name,"used":self.used.as_ref().map(|(agent,at)|json!({"agent":agent,"at":at}))});
        project
    }
    pub fn proved(&self, app: &AppHandle) -> bool {
        proof_for(app, &self.profile).is_some_and(|s| Server::of(&s).as_ref() == Some(&self.server))
    }
}

pub(super) fn edit(
    book: &mut Accounts<impl Vault>,
    id: &ConnectionIdV1,
    key: &str,
    grant: Option<Grant>,
) -> Result<()> {
    let row = book.find(id)?;
    if row.removing || row.unsaved {
        return Err("storage");
    }
    if let Some(g) = grant {
        if row.needs_sign_in || g.key() != key || row.servers.iter().any(|s| s.key() == key) {
            return Err("unavailable");
        }
        book.edit(id, |a| a.servers.push(g))
    } else {
        if !row.servers.iter().any(|s| s.key() == key) {
            return Err("unavailable");
        }
        book.restrict(id, |a| a.servers.retain(|g| g.key() != key))?;
        let _ = book.save_restrictions(id);
        Ok(())
    }
}

fn proof_for(app: &AppHandle, profile: &str) -> Option<ProvenServer> {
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

fn current(app: &AppHandle, proof: &ProvenServer) -> bool {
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

async fn catalog(app: &AppHandle, proof: &ProvenServer) -> Option<Vec<Grant>> {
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
    rows.iter()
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
                used: None,
            })
        })
        .collect()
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
        if let Ok(Some(rows)) = job {
            result.extend(rows)
        }
    }
    result.sort_by(|a, b| (&a.profile, &a.name).cmp(&(&b.profile, &b.name)));
    result
}

static CHANGED: Notify = Notify::const_new();
pub(super) fn changed() {
    CHANGED.notify_one();
}

type Versions = Vec<(ConnectionIdV1, u64)>;
fn wanted(book: &Accounts<impl Vault>) -> BTreeMap<Server, (String, Versions)> {
    let mut hosts = BTreeMap::new();
    for row in book.rows().iter().filter(|row| row.active()) {
        for g in &row.servers {
            let (_, ids) = hosts
                .entry(g.server.clone())
                .or_insert_with(|| (g.profile.clone(), vec![]));
            ids.push((row.id.clone(), row.revision));
        }
    }
    hosts
}

// Changes on another server leave this registration and all its cards alone.
pub(super) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut proofs = app.state::<DureBackendTransportState>().proven_servers();
        let mut workers: BTreeMap<Server, (Versions, tokio::task::JoinHandle<()>)> =
            BTreeMap::new();
        loop {
            let owner = app.clone();
            let next =
                tokio::task::spawn_blocking(move || access(&owner, || {}, |book| Ok(wanted(book))))
                    .await;
            if let Ok(Ok(next)) = next {
                workers.retain(|key, (versions, task)| {
                    if next.get(key).is_some_and(|(_, v)| v == versions) && !task.is_finished() {
                        return true;
                    }
                    task.abort();
                    false
                });
                for (server, (profile, versions)) in next {
                    let Some(proof) = proof_for(&app, &profile) else {
                        continue;
                    };
                    if Server::of(&proof).as_ref() != Some(&server) {
                        remove_stale(&app, &server, &profile, &[]);
                        continue;
                    }
                    if workers.contains_key(&server) {
                        continue;
                    }
                    let owner = app.clone();
                    let key = server.clone();
                    let task = tokio::spawn(async move {
                        while current(&owner, &proof) {
                            let _ = connect(&owner, &key, &proof).await;
                            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                        }
                        changed();
                    });
                    workers.insert(server, (versions, task));
                }
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            }
            tokio::select! {
                _=CHANGED.notified()=>(),
                update=proofs.changed()=>if update.is_err(){break},
            }
        }
        for (_, (_, task)) in workers {
            task.abort();
        }
    });
}

// A confirmed replacement retires a grant. Failure to reach the server
// is not evidence of replacement.
fn remove_stale(app: &AppHandle, server: &Server, profile: &str, rows: &[Grant]) {
    let _ = access(app, relay::changed, |book| {
        let stale = |g: &Grant| {
            &g.server == server
                && g.profile == profile
                && !rows.iter().any(|r| r.project == g.project)
        };
        let ids = book
            .rows()
            .iter()
            .filter(|row| row.servers.iter().any(stale))
            .map(|r| r.id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            book.restrict(&id, |row| row.servers.retain(|g| !stale(g)))?;
            let _ = book.save_restrictions(&id);
        }
        Ok(())
    });
}

async fn connect(app: &AppHandle, key: &Server, proof: &ProvenServer) -> Option<()> {
    let rows = catalog(app, proof).await?;
    remove_stale(app, key, &proof.selected.profile.id, &rows);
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
                            .filter(|g| {
                                &g.server == key && rows.iter().any(|r| r.project == g.project)
                            })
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
    let scope = grants.first()?.projects.first()?.scope_id.clone();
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
        current(app, proof)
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
        Some(&scope),
        &json!(&open),
        still_granted,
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
    serve(app, stream, still_granted, &rows, &snapshot, &registration).await
}

struct Disconnect<'a>(&'a AppHandle, &'a Server, Weak<writes::Relay>);
impl Drop for Disconnect<'_> {
    fn drop(&mut self) {
        writes::disconnected(self.0, self.1, &self.2);
    }
}

type Probe = (u64, relay::Check, oneshot::Sender<bool>);
#[derive(Clone)]
pub(super) struct Request {
    pub server: Server,
    pub profile: String,
    pub agent: String,
    pub project: String,
    id: u64,
    checks: mpsc::Sender<Probe>,
}

impl Request {
    pub fn current(&self) -> bool {
        tauri::async_runtime::block_on(self.check(relay::Check::Current)) == Some(true)
    }

    pub async fn check(&self, check: relay::Check) -> Option<bool> {
        let (tx, rx) = oneshot::channel();
        self.checks.try_send((self.id, check, tx)).ok()?;
        timeout(SILENCE, rx).await.ok()?.ok()
    }
    pub fn view(&self) -> Value {
        json!({"profile":self.profile,"agent":self.agent,"project":self.project,"server":self.profile})
    }
}

// Check the complete untrusted action again at the desktop boundary. The
// enclosing request's owner must agree with the one in a write action.
fn valid(query: &Query, caller: &WriteCallerV1) -> bool {
    if WipedBytes::encode(query, MAX_QUERY_BYTES).is_err() {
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

async fn serve(
    app: &AppHandle,
    mut stream: AppsStream,
    still_granted: impl Fn() -> bool,
    rows: &[Grant],
    snapshot: &Snapshot,
    registration: &Arc<writes::Relay>,
) -> Option<()> {
    type Completed = (u64, Answer, oneshot::Sender<()>);
    enum Event {
        Input(usize),
        Probe(Probe),
        Completed(Box<Completed>),
    }
    let (checks, mut probes) = mpsc::channel::<Probe>(32);
    let (answers, mut complete) = mpsc::channel::<Completed>(1);
    let mut requests = BTreeMap::<u64, oneshot::Sender<bool>>::new();
    let mut sequence = 0u64;
    let mut last = 0u64;
    let mut deadline = None;
    let mut receipt: Option<oneshot::Sender<()>> = None;
    let mut line = WipedBytes(Vec::new());
    let mut heard = SystemTime::now();
    let mut expires = Instant::now() + SILENCE;
    loop {
        let mut reader = stream.output().take((MAX_ENVELOPE + 1 - line.0.len()) as u64);
        let event = tokio::select! {
            biased;
            _ = tokio::time::sleep_until(expires) => return None,
            n = reader.read_until(b'\n', &mut line.0) => Event::Input(n.ok()?),
            Some(probe) = probes.recv() => Event::Probe(probe),
            Some(result) = complete.recv() => Event::Completed(Box::new(result)),
        };
        // On a sleeping computer the monotonic clock can stop. Refuse stale
        // input (including an old ping) before it can refresh the lease.
        if heard.elapsed().ok()? >= SILENCE
            || !still_granted()
            || deadline.is_some_and(|end| Instant::now() >= end)
        {
            return None;
        }
        let frame = match event {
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
                        if !accepted {
                            return None;
                        }
                        let _ = delivered.send(());
                        deadline = None;
                        continue;
                    }
                    FromServer::Checked { id, current } => {
                        let _ = requests.remove(&id)?.send(current);
                        continue;
                    }
                    FromServer::Ask {
                        id,
                        agent,
                        caller,
                        query,
                    } => {
                        if deadline.is_some()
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
                            agent: name(&agent)?,
                            project: g.name.clone(),
                            id,
                            checks: checks.clone(),
                        };
                        let owner = app.clone();
                        let live = Arc::downgrade(registration);
                        let tx = answers.clone();
                        let end = Instant::now() + super::relay::READ_DEADLINE;
                        deadline = Some(end);
                        tokio::task::spawn_blocking(move || {
                            let (notify, delivered) = oneshot::channel();
                            let reply = remote.answer(&owner, *query, end, &live, delivered);
                            let _ = tx.try_send((id, reply, notify));
                        });
                        continue;
                    }
                }
            }
            Event::Probe((request, check, reply)) => {
                if requests.len() >= 32 {
                    return None;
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
        agent: "Robin".into(),
        project: "Garden".into(),
        id: 1,
        checks: mpsc::channel(1).0,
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
        used: None,
    }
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

    #[test]
    fn same_project_id_does_not_share_grants_or_survive_a_replacement() {
        let p = project();
        let (mut book, id) = custom_book("https://library.example/mcp", p.clone());
        book.edit(&id, |a| a.projects.clear()).unwrap();
        let g = test_grant("Cedar", p.clone());
        let key = g.key();
        edit(&mut book, &id, &key, Some(g.clone())).unwrap();
        book.record_use(&id, &g.server, &p, "Robin").unwrap();
        let row = book.find(&id).unwrap();
        let saved = json!(row);
        assert_eq!(saved["projects"], json!([]));
        assert!(!saved.to_string().contains("Robin"));
        assert_eq!(row.servers[0].view()["remote"]["used"]["agent"], "Robin");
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
        edit(&mut book, &id, &key, None).unwrap();
        assert!(!book.find(&id).unwrap().active());
        edit(&mut book, &id, &key, Some(g)).unwrap();
        let late = Ok(Answer::Messages(vec![]));
        assert!(super::super::finish(&mut book, &id, revision, false, late).is_err());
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
            reply.send(false).unwrap();
        };
        assert_eq!(tokio::join!(check, refuse).0, Some(false));
        drop(rx);
        let _replacement = fixture("Cedar");
        assert_eq!(request.check(relay::Check::Current).await, None);
    }
}
