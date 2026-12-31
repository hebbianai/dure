//! Per-desktop registrations from the dedicated SSH gateway. These never
//! occupy or clear the local app's relay. No requests survive the stream.
use super::*;
use crate::{agent_process, backend_request_response};
use dure_app::app_sign_in::{
    relay::{GrantV1, MAX_CUSTOM_ACCOUNTS, MAX_ISSUE_ACCOUNTS, MAX_MAIL_ACCOUNTS, SnapshotV1},
    server::{
        FromDesktopV1 as FromDesktop, FromServerV1 as FromServer, HEARTBEAT, MAX_ENVELOPE,
        OpenV1 as Open, SILENCE,
    },
};
use dure_backend_client::{SERVER_APPS, WipedBytes, local_stream::LocalStream, peer};
use futures_util::{StreamExt as _, stream::FuturesUnordered};
use sha2::{Digest as _, Sha256};
use std::{collections::VecDeque, sync::Mutex};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader},
    time::{Instant, interval, timeout},
};

type Reply = oneshot::Sender<Answer>;
type Entry = (Query, Reply, WriteCallerV1);

pub(super) struct Remote {
    grant: GrantV1,
    send: mpsc::Sender<Entry>,
    computer: String,
    seen: Arc<Mutex<Instant>>,
}

impl Remote {
    fn online(&self) -> bool {
        self.seen.lock().is_ok_and(|at| at.elapsed() < SILENCE) && !self.send.is_closed()
    }
}

pub(super) enum Route {
    Local(Arc<Connection>),
    Other(Arc<Remote>),
}
impl Route {
    pub fn find(state: &ServiceState, id: &ConnectionIdV1, remote: bool) -> Option<Self> {
        if let Some(local) = state.mail.read().ok()?.get(id) {
            return Some(Self::Local(local.clone()));
        }
        if !remote {
            return None;
        }
        state
            .server_apps
            .0
            .read()
            .ok()?
            .live
            .get(id)
            .filter(|c| c.online())
            .cloned()
            .map(Self::Other)
    }
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => Arc::ptr_eq(a, b),
            (Self::Other(a), Self::Other(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
    pub fn account(&self) -> &str {
        match self {
            Self::Local(c) => &c.account,
            Self::Other(c) => &c.grant.account,
        }
    }
    pub fn permits(&self, project: &Project, service: Service, capability: &str) -> bool {
        match self {
            Self::Local(c) => {
                c.service == service
                    && c.projects.contains(project)
                    && (!matches!(capability, WRITE_CAPABILITY | WITHDRAW_CAPABILITY)
                        || c.writer.is_some())
                    && (capability != WITHDRAW_CAPABILITY || c.withdrawals)
            }
            Self::Other(c) => {
                c.grant.service == service && c.grant.projects.contains(project) && c.online()
            }
        }
    }
    pub fn send(
        &self,
        query: Query,
        reply: Reply,
        owner: WriteCallerV1,
    ) -> Result<(), BackendDispatchError> {
        match self {
            Self::Local(c) => c.desktop.try_send((query, reply)).map_err(|_| retry()),
            Self::Other(c) => c.send.try_send((query, reply, owner)).map_err(|_| retry()),
        }
    }
}

#[derive(Default)]
pub(crate) struct Desktops(
    RwLock<Registry>,
    #[cfg(test)] pub(crate) std::sync::atomic::AtomicBool,
);
#[derive(Default)]
struct Registry {
    live: BTreeMap<ConnectionIdV1, Arc<Remote>>,
    // Only a matching project can discover a disconnected computer. No
    // grants, account labels, IDs or request content in this bounded cache.
    away: VecDeque<([u8; 32], String)>,
}
fn key(project: &Project, id: Option<&ConnectionIdV1>) -> [u8; 32] {
    Sha256::digest(serde_json::to_vec(&(project, id)).expect("typed project")).into()
}

impl Desktops {
    pub(super) fn list(
        &self,
        project: &Project,
        issues: bool,
        custom: bool,
        writes: bool,
        rows: &mut Vec<Value>,
    ) -> Result<(), BackendDispatchError> {
        let registry = self.0.read().map_err(|_| retry())?;
        for (id, c) in &registry.live {
            let g = &c.grant;
            if !c.online()
                || !g.projects.contains(project)
                || (g.service == Service::Issues && !issues)
                || (g.service == Service::Custom && !custom)
            {
                continue;
            }
            let mut row = json!({"connectionId":id,"account":g.account,"computer":c.computer});
            if issues || custom {
                row["service"] = json!(g.service);
            }
            if writes && g.service == Service::Custom {
                row["writeRequests"] = json!(true);
            }
            rows.push(row);
        }
        Ok(())
    }

    pub(super) fn offline(&self, project: &Project, id: Option<&ConnectionIdV1>) -> Option<String> {
        let registry = self.0.read().ok()?;
        if let Some(c) = registry.live.values().find(|c| {
            !c.online()
                && c.grant.projects.contains(project)
                && id.is_none_or(|id| id == &c.grant.connection_id)
        }) {
            return Some(c.computer.clone());
        }
        let k = key(project, id);
        registry
            .away
            .iter()
            .rev()
            .find(|(known, _)| *known == k)
            .map(|(_, name)| name.clone())
    }

    fn install(
        &self,
        computer: String,
        snapshot: SnapshotV1,
        send: mpsc::Sender<Entry>,
        seen: Arc<Mutex<Instant>>,
    ) -> Option<Registration<'_>> {
        let count = |service| {
            snapshot
                .grants
                .iter()
                .filter(|g| g.service == service)
                .count()
        };
        if snapshot.schema_version != 1
            || snapshot.grants.is_empty()
            || !label(&computer)
            || count(Service::Mail) > MAX_MAIL_ACCOUNTS
            || count(Service::Issues) > MAX_ISSUE_ACCOUNTS
            || count(Service::Custom) > MAX_CUSTOM_ACCOUNTS
        {
            return None;
        }
        let mut registry = self.0.write().ok()?;
        let mut ids = BTreeSet::new();
        if snapshot.grants.iter().any(|g| {
            g.projects.is_empty()
                || !label(&g.account)
                || !ids.insert(g.connection_id.clone())
                || registry.live.contains_key(&g.connection_id)
        }) {
            return None;
        }
        for g in snapshot.grants {
            for p in &g.projects {
                let keys = [key(p, None), key(p, Some(&g.connection_id))];
                registry.away.retain(|(k, _)| !keys.contains(k));
            }
            registry.live.insert(
                g.connection_id.clone(),
                Arc::new(Remote {
                    grant: g,
                    send: send.clone(),
                    computer: computer.clone(),
                    seen: Arc::clone(&seen),
                }),
            );
        }
        Some(Registration(self, ids))
    }
}
fn label(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}
struct Registration<'a>(&'a Desktops, BTreeSet<ConnectionIdV1>);
impl Registration<'_> {
    fn withdraw(&mut self) {
        if let Ok(mut registry) = self.0.0.write() {
            for id in std::mem::take(&mut self.1) {
                registry.live.remove(&id);
            }
        }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if let Ok(mut registry) = self.0.0.write() {
            for id in &self.1 {
                if let Some(c) = registry.live.remove(id) {
                    for p in &c.grant.projects {
                        for k in [key(p, None), key(p, Some(id))] {
                            if registry.away.len() >= 512 {
                                registry.away.pop_front();
                            }
                            registry.away.push_back((k, c.computer.clone()));
                        }
                    }
                }
            }
        }
    }
}

async fn send(
    writer: &mut (impl AsyncWrite + Unpin),
    frame: &impl serde::Serialize,
    max: usize,
) -> Option<()> {
    let mut bytes = WipedBytes::encode(frame, max).ok()?;
    bytes.0.push(b'\n');
    timeout(SILENCE, writer.write_all(&bytes.0))
        .await
        .ok()?
        .ok()
}

pub(crate) async fn open(
    state: &ServiceState,
    mut stream: BufReader<LocalStream>,
    opened: Option<&peer::Program>,
    request: BackendRequest,
) -> Option<()> {
    let program = opened.filter(|p| p.is_backend_program())?;
    let origin = peer::request_process(stream.get_ref())?;
    if !state.is_mutation_authority()
        || !request
            .expected
            .required_capabilities
            .iter()
            .any(|c| c == SERVER_APPS)
        || !agent_process::is_still(Some(program), stream.get_ref())
        || agent_process::is_any_live_agent_descendant(state, &origin)
            .await
            .ok()?
    {
        return None;
    }
    let catalog = crate::projects_catalog_before_effects(state).await.ok()?;
    let hello = |reply| backend_request_response(&state.descriptor, &request.request_id, Ok(reply));
    let (computer, snapshot) = match serde_json::from_value::<Open>(request.body).ok()? {
        Open::Catalog {} => {
            let rows = catalog.projections();
            return send(
                stream.get_mut(),
                &hello(json!({"schemaVersion":1,"scopeId":state.scope_id,
                "projects": rows,"complete":true})),
                dure_backend_client::MAX_RESPONSE_BYTES - 1,
            )
            .await;
        }
        Open::Register { computer, snapshot } => (computer, snapshot),
    };
    if request.expected.scope_id.as_ref() != Some(&state.scope_id)
        || snapshot
            .grants
            .iter()
            .flat_map(|g| &g.projects)
            .any(|p| registered(&catalog, &state.scope_id, &p.id).as_ref() != Some(p))
    {
        return None;
    }
    let (tx, jobs) = mpsc::channel(8);
    let seen = Arc::new(Mutex::new(Instant::now()));
    let mut registration = state
        .server_apps
        .install(computer, snapshot, tx, seen.clone())?;
    send(
        stream.get_mut(),
        &hello(json!({"schemaVersion":1,"registered":true})),
        MAX_ENVELOPE,
    )
    .await?;
    serve(state, stream, jobs, seen, program, &mut registration).await
}

// The server remembers who asked until that one card closes. A check
// identifies only an earlier job on this stream, never a supplied session.
#[derive(Clone)]
struct Owner {
    finished: bool,
    notice: Option<WriteCheckV1>,
    caller: WriteCallerV1,
    project: Project,
}
impl Owner {
    fn permits(&mut self, check: &WriteCheckV1) -> bool {
        match check {
            WriteCheckV1::Current => !self.finished,
            WriteCheckV1::Waiting => true,
            WriteCheckV1::Answered(_) | WriteCheckV1::Closed(_) => {
                self.finished = true;
                self.notice.get_or_insert_with(|| check.clone()) == check
            }
        }
    }

    async fn check(&self, state: &ServiceState, check: &WriteCheckV1) -> Option<bool> {
        let authorize = |_| {
            state
                .is_mutation_authority()
                .then_some(())
                .ok_or_else(unavailable)
        };
        // A slow agent inspection cannot keep the whole connection alive.
        timeout(SILENCE - HEARTBEAT, async {
            #[cfg(test)]
            if state
                .server_apps
                .1
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                std::future::pending::<()>().await;
            }
            check_session(state, &self.caller, &self.project, check, authorize).await
        })
        .await
        .ok()
        .and_then(Result::ok)
    }
}
struct Pending {
    id: u64,
    owner: Owner,
    ask: bool,
    reply: Reply,
}

async fn serve(
    state: &ServiceState,
    mut stream: BufReader<LocalStream>,
    mut jobs: mpsc::Receiver<Entry>,
    seen: Arc<Mutex<Instant>>,
    program: &peer::Program,
    registration: &mut Registration<'_>,
) -> Option<()> {
    let mut beat = interval(HEARTBEAT);
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ping = 0u64;
    let mut pong = 0u64;
    let mut seq = 0u64;
    let mut pending: Option<Pending> = None;
    let mut cards = BTreeMap::<u64, Owner>::new();
    let mut checks = FuturesUnordered::new();
    let mut line = WipedBytes(Vec::new());
    loop {
        if !state.is_mutation_authority()
            || !agent_process::is_still(Some(program), stream.get_ref())
            || seen.lock().ok()?.elapsed() >= SILENCE
        {
            return None;
        }
        // read_until is cancel-safe. Keep its partially read bytes on a tick.
        let room = (dure_backend_client::MAX_RESPONSE_BYTES - line.0.len()) as u64;
        let mut reader = (&mut stream).take(room);
        enum Event {
            Beat,
            Input(usize),
            Ask(Box<Entry>),
            Checked(u64, u64, WriteCheckV1, Option<bool>),
        }
        let event = tokio::select! {
            biased;
            _ = beat.tick() => Event::Beat,
            Some((id, request, check, current)) = checks.next() => Event::Checked(id, request, check, current),
            read = reader.read_until(b'\n', &mut line.0) => Event::Input(read.ok()?),
            job = jobs.recv(), if pending.is_none() => Event::Ask(Box::new(job?)),
        };
        let frame = match event {
            Event::Beat => {
                ping = ping.checked_add(1)?;
                FromServer::Ping(ping)
            }
            Event::Checked(id, request, check, mut current) => {
                if matches!(check, WriteCheckV1::Current) {
                    let live = pending
                        .as_ref()
                        .is_some_and(|j| j.id == request && !j.reply.is_closed())
                        || cards.get(&request).is_some_and(|owner| !owner.finished);
                    if !live {
                        current = Some(false);
                    }
                } else if matches!(check, WriteCheckV1::Waiting) && current == Some(false) {
                    cards.remove(&request);
                }
                FromServer::Checked { id, current }
            }
            Event::Input(n) => {
                if n == 0 || !line.0.ends_with(b"\n") {
                    return None;
                }
                let input = serde_json::from_slice::<FromDesktop>(&line.0).ok()?;
                line = WipedBytes(Vec::new());
                match input {
                    FromDesktop::Removed => {
                        registration.withdraw();
                        return Some(());
                    }
                    FromDesktop::Finished(id) => {
                        if let Some(owner) = cards.get_mut(&id) {
                            owner.finished = true;
                        }
                        continue;
                    }
                    FromDesktop::Pong(n) => {
                        if n != pong + 1 || n > ping {
                            return None;
                        }
                        pong = n;
                        *seen.lock().ok()? = Instant::now();
                        continue;
                    }
                    FromDesktop::Answer { id, answer } => {
                        let job = pending.take().filter(|job| job.id == id)?;
                        let keep = job.ask && matches!(answer, Answer::Pending(_));
                        let accepted = job.reply.send(answer).is_ok();
                        if accepted && keep {
                            // Bound receipts separately from active cards. A burst of
                            // completed requests cannot evict a waiting approval.
                            if cards.len() >= 64
                                && let Some(oldest) =
                                    cards.iter().find(|(_, c)| c.finished).map(|(id, _)| *id)
                            {
                                cards.remove(&oldest);
                            }
                            cards.insert(id, job.owner);
                        }
                        FromServer::Received { id, accepted }
                    }
                    FromDesktop::Check { id, request, check } => {
                        let owner = if let Some(job) = pending.as_ref().filter(|j| j.id == request)
                        {
                            (matches!(check, WriteCheckV1::Current) && !job.reply.is_closed())
                                .then(|| job.owner.clone())
                        } else {
                            cards
                                .get_mut(&request)
                                .and_then(|c| c.permits(&check).then(|| c.clone()))
                        };
                        if let Some(owner) = owner {
                            if checks.len() < 32 {
                                // No slow inspection or inbox delivery can block heartbeats.
                                checks.push(async move {
                                    let answer = owner.check(state, &check).await;
                                    (id, request, check, answer)
                                });
                                continue;
                            }
                            FromServer::Checked { id, current: None }
                        } else {
                            // Losing a receipt cannot prove the terminal exited.
                            FromServer::Checked {
                                id,
                                current: (!matches!(check, WriteCheckV1::Waiting)).then_some(false),
                            }
                        }
                    }
                }
            }
            Event::Ask(entry) => {
                let (query, reply, owner) = *entry;
                if reply.is_closed() {
                    continue;
                }
                if matches!(query.action, Action::RequestWrite { .. })
                    && cards.len() >= 64
                    && cards.values().all(|c| !c.finished)
                {
                    let _ = reply.send(Answer::Retry);
                    continue;
                }
                let agent = crate::agent_name::called_now(&state.store, &owner.agent)
                    .await
                    .ok()
                    .flatten()
                    .or(state
                        .store
                        .agent(&owner.agent)
                        .await
                        .ok()
                        .flatten()
                        .map(|a| a.display_name))
                    .filter(|name| label(name) && name.len() <= 256)
                    .unwrap_or_else(|| owner.agent.to_string());
                seq = seq.checked_add(1)?;
                pending = Some(Pending {
                    id: seq,
                    owner: Owner {
                        caller: owner.clone(),
                        project: query.project.clone(),
                        finished: false,
                        notice: None,
                    },
                    ask: matches!(query.action, Action::RequestWrite { .. }),
                    reply,
                });
                FromServer::Ask {
                    id: seq,
                    caller: Box::new(owner),
                    agent,
                    query: Box::new(query),
                }
            }
        };
        if seen.lock().ok()?.elapsed() >= SILENCE
            || !state.is_mutation_authority()
            || !agent_process::is_still(Some(program), stream.get_ref())
        {
            return None;
        }
        send(stream.get_mut(), &frame, MAX_ENVELOPE).await?;
    }
}
