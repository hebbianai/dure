//! The personal workspace of this backend's person (#2651): one organization
//! of the personal kind, kept in `team/personal/`, where the person and the
//! agents this backend runs talk. Nobody joins it and nobody signs there, so
//! it needs no relay route, no key and no team switch.
//!
//! The rules are the core's. The person's requests go through the home role
//! as a backend's do ([`for_person`], [`act`], [`outgoing`]), with this
//! backend as the home: its agents are those it runs, each known by the id
//! it gives them, and none is managed by another here yet.
//!
//! It is opened only while this backend holds the phone hub's host lock, as
//! the hosted organizations are: one process has its file at a time. It is
//! founded the first time it is used: an agent's word kept for the person,
//! or a request of the person's.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_team::conversation::{DeliveryState, PersonOrigin};
use dure_team::frame::Cursor;
use dure_team::home::{
    AgentSettings, Held, HomeAgent, HomeChange, HomeFacts, HomeRefusal, InboxRef, Turn, act,
    for_person, outgoing,
};
use dure_team::host::{
    Acting, Answer, Caller, Change, Command, CursorFor, Deliver, Host, HostFacts, IdSource,
    PERSONAL_FEATURES, Query, Refusal, Reply, Route, Served, found_personal, serve_query,
};
use dure_team::id::{AgentRef, HomeId, OrgId, PrincipalId, ResourceId};
use dure_team::policy::{Attested, Context};
use dure_team::principal::OrganizationKind;
use dure_team_sqlite::{HomeRecords, Ports, Staged, StoreError, Stored, TeamStore};

mod delivery;
mod direct;
mod files;
mod orders;
mod replies;
mod route;
mod secret;
mod stretch;

pub(crate) use direct::{Due, Said, Versions};
pub(crate) use files::{Beginning, Carried, UploadError};
pub(crate) use replies::{EndedTurn, TurnSaid};
pub(crate) use route::{AnsweredBy, Mention, Planned, Reading, UNCONFIRMED};
pub(crate) use secret::{Offered, SecretState};

use super::cursor::{CursorKey, SealedCursors};
use super::home::{Audited, NotKept, TeamHome};
use super::ports::{Clock, HostKeys};
use super::trouble::record_work_failed;
use super::watch::Wake;
use crate::ControlPlaneError;
use crate::backend_log::event::{FileStep, OwnFile, WorkStep};
use crate::backend_log::record_file_failed;
use crate::phone_hub::HostLock;

/// What the workspace is called in its store. Each app names it in its own
/// words.
const NAME: &str = "Personal";

type Waiting = dyn Fn(&ResourceId, &Opened) -> SecretState + Send + Sync;
type OnDelete = dyn Fn(&ResourceId, u64) + Send + Sync;

/// The person's personal workspace, while this backend hosts.
pub(crate) struct PersonalWorkspace {
    on_delete: Arc<OnDelete>,
    orders: Arc<orders::Orders>,
    waiting: Arc<Waiting>,
    home: TeamHome,
    clock: Clock,
    /// What wakes its watchers: it rises each time the workspace logs
    /// something, whoever asked for it.
    wake: Arc<Wake>,
    /// What wakes its route ([`crate::phone_hub::personal_route`]): a
    /// delivery it made, and its closing.
    route: Arc<tokio::sync::Notify>,
    /// Closing admission and taking a permit are atomic with respect to
    /// each other. Once closed, only work already in flight can finish.
    work: Arc<tokio::sync::Semaphore>,
    /// Whether an older app shows its Channels tab, as it was last told: only
    /// `team.status` says it.
    pub(crate) on: bool,
    /// One step at a time: opening, founding and closing.
    state: tokio::sync::Mutex<Kept>,
}

enum Kept {
    /// Opened when first asked for.
    Open(Option<Opened>),
    /// This backend stopped hosting: nothing is opened again.
    Closed,
}

/// The workspace, open.
#[derive(Clone)]
pub(crate) struct Opened {
    pub(crate) organization: OrgId,
    /// Its one person: this backend's.
    pub(crate) person: PrincipalId,
    store: TeamStore,
    /// Serialize a revision against the handoff and its settlement. A plan
    /// made before taking this lock must still match the stored delivery.
    pub(crate) handoff: Arc<tokio::sync::Mutex<()>>,
    orders: Arc<orders::Orders>,
    work: Arc<tokio::sync::Semaphore>,
    clock: Clock,
    wake: Arc<Wake>,
    /// The files coming in now ([`files`]).
    uploads: Arc<std::sync::Mutex<files::Uploads>>,
    /// Where the files the person sends an agent are put for it to open,
    /// each in a folder of its own: beside the store, and gone with it.
    pub(crate) received: PathBuf,
}

/// Why the workspace could not be reached.
#[derive(Debug)]
pub(crate) enum PersonalError {
    /// This backend no longer hosts.
    Closed,
    /// It is kept here and could not be opened, for this reason.
    Unavailable(String),
    /// It is kept here, and its store refused to open.
    Unopened(StoreError),
    Store(StoreError),
    Storage(ControlPlaneError),
}

impl PersonalError {
    /// Whether this backend let go of the workspace, as when another takes
    /// over: nothing failed.
    pub(crate) fn is_let_go(&self) -> bool {
        matches!(self, Self::Closed | Self::Store(StoreError::Closed))
    }
}

impl std::fmt::Display for PersonalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => formatter.write_str("this backend no longer hosts"),
            Self::Unavailable(why) => {
                write!(formatter, "the personal workspace cannot be opened: {why}")
            }
            Self::Unopened(error) => {
                write!(
                    formatter,
                    "the personal workspace cannot be opened: {error}"
                )
            }
            Self::Store(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

/// What a request to the workspace came to.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Decided<T> {
    Done(T),
    /// The rules refused it.
    Refused(Refusal),
    /// This backend did not send it on, as the home of its agents.
    RefusedAtHome(HomeRefusal),
}

/// Who a request comes from: this backend's person, or one of the agents it
/// runs, by the id it gives them. `present` are the agents of this backend
/// the request may name, each known to be here now.
#[derive(Clone, Debug)]
pub(crate) enum Who {
    Person { present: BTreeSet<AgentRef> },
    Agent(AgentRef),
}

impl PersonalWorkspace {
    /// The workspace kept in `home` while `lock` is held.
    pub(crate) fn open(
        home: TeamHome,
        _lock: &HostLock,
        clock: Clock,
        on: bool,
        waiting: impl Fn(&ResourceId, &Opened) -> SecretState + Send + Sync + 'static,
        on_delete: impl Fn(&ResourceId, u64) + Send + Sync + 'static,
    ) -> Self {
        home.sweep_tombstones();
        Self {
            home,
            clock,
            on_delete: Arc::new(on_delete),
            orders: Arc::default(),
            waiting: Arc::new(waiting),
            wake: Arc::default(),
            route: Arc::default(),
            work: Arc::new(tokio::sync::Semaphore::new(
                tokio::sync::Semaphore::MAX_PERMITS,
            )),
            on,
            state: tokio::sync::Mutex::new(Kept::Open(None)),
        }
    }

    /// What wakes its route: something for it to give an agent, or this
    /// backend stopped hosting.
    pub(crate) fn route_wake(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.route)
    }

    /// Stop between deliveries, leaving the store open for the current receipt.
    pub(crate) fn stop_route(&self) {
        self.work.close();
        self.route.notify_one();
    }

    pub(crate) fn stopping(&self) -> bool {
        self.work.is_closed()
    }

    pub(crate) fn work_in_flight(&self) -> bool {
        self.work.available_permits() != tokio::sync::Semaphore::MAX_PERMITS
    }

    /// Lets go of its file. Nothing is opened afterwards.
    pub(crate) async fn close(&self) {
        let mut state = self.state.lock().await;
        if let Kept::Open(opened) = std::mem::replace(&mut *state, Kept::Closed) {
            close(opened).await;
        }
        self.route.notify_one();
        self.wake.rise();
    }

    /// Whether it was ever founded here. Asking founds and opens nothing. A home
    /// that can't be read counts as one that keeps it: opening it says why.
    pub(crate) fn founded(&self) -> bool {
        !self.home.kept().is_ok_and(|kept| kept.is_empty())
    }

    /// The workspace, open: opened now if it was not, and founded if this
    /// home keeps none yet.
    pub(crate) async fn opened(&self) -> Result<Opened, PersonalError> {
        self.opened_or_found(true)
            .await?
            .ok_or_else(|| PersonalError::Unavailable("it is not founded".to_string()))
    }

    /// The workspace, open, when it was ever founded here: `None` while
    /// nothing was kept in it yet. Asking founds nothing.
    pub(crate) async fn opened_if_kept(&self) -> Result<Option<Opened>, PersonalError> {
        self.opened_or_found(false).await
    }

    async fn opened_or_found(&self, found: bool) -> Result<Option<Opened>, PersonalError> {
        let mut state = self.state.lock().await;
        match &mut *state {
            Kept::Closed => Err(PersonalError::Closed),
            Kept::Open(Some(opened)) => Ok(Some(opened.clone())),
            Kept::Open(opened) => {
                let kept = self.home.kept().map_err(PersonalError::Storage)?;
                if kept.is_empty() && !found {
                    return Ok(None);
                }
                let made = self.open_or_found().await?;
                *opened = Some(made.clone());
                Ok(Some(made))
            }
        }
    }

    async fn open_or_found(&self) -> Result<Opened, PersonalError> {
        let kept = self.home.kept().map_err(PersonalError::Storage)?;
        let organization = match kept.as_slice() {
            [] => return self.found().await,
            [organization] => organization.clone(),
            _ => {
                return Err(PersonalError::Unavailable(
                    "more than one personal workspace is kept here".to_string(),
                ));
            }
        };
        let directory =
            self.home
                .directory_of(&organization)
                .map_err(|not_kept| match not_kept {
                    NotKept::Missing => PersonalError::Unavailable("it is not kept".to_string()),
                    NotKept::Refused(why) => PersonalError::Unavailable(why),
                })?;
        match TeamStore::open(&directory, organization.clone(), self.ports()).await {
            Ok(store) => {
                let person = match person(&store).await {
                    Ok(person) => person,
                    Err(error) => {
                        let _ = store.close().await;
                        return Err(error);
                    }
                };
                let opened = Opened {
                    organization,
                    person,
                    store,
                    handoff: Arc::default(),
                    orders: Arc::clone(&self.orders),
                    work: Arc::clone(&self.work),
                    clock: Arc::clone(&self.clock),
                    wake: Arc::clone(&self.wake),
                    uploads: Arc::default(),
                    received: directory.join(files::RECEIVED),
                };
                self.finish_waits(&opened).await;
                Ok(opened)
            }
            // Its founding stopped before it held anything: it is founded
            // again, under a new id.
            Err(StoreError::Missing) => {
                self.home
                    .remove(&organization)
                    .map_err(PersonalError::Storage)?;
                self.found().await
            }
            Err(error) => Err(PersonalError::Unopened(error)),
        }
    }

    async fn found(&self) -> Result<Opened, PersonalError> {
        let (organization, directory) = self.home.make_new().map_err(PersonalError::Storage)?;
        let now_ms = (self.clock)();
        let decide = move |host: &Host<'_>, ids: &mut dyn IdSource| match found_personal(
            host, ids, now_ms, NAME,
        ) {
            Ok(founded) => Served {
                changes: founded.changes,
                answer: Ok(founded.person),
                effects: Vec::new(),
            },
            Err(refusal) => Served {
                answer: Err(refusal),
                changes: Vec::new(),
                effects: Vec::new(),
            },
        };
        let made = TeamStore::found(&directory, organization.clone(), self.ports(), decide).await;
        match made {
            Ok(Ok((store, person))) => {
                let audited = Audited {
                    at_ms: now_ms,
                    operation: "personal_found".to_string(),
                    organization: organization.clone(),
                    client_id: None,
                    by: None,
                };
                if let Err(error) = self.home.audit(&audited) {
                    record_file_failed(OwnFile::TeamAudit, FileStep::Write, &error);
                }
                // Its route waits for it to be founded.
                self.route.notify_one();
                Ok(Opened {
                    organization,
                    person,
                    store,
                    handoff: Arc::default(),
                    orders: Arc::clone(&self.orders),
                    work: Arc::clone(&self.work),
                    clock: Arc::clone(&self.clock),
                    wake: Arc::clone(&self.wake),
                    uploads: Arc::default(),
                    received: directory.join(files::RECEIVED),
                })
            }
            // Made a moment ago, and nothing has it open.
            Ok(Err(refusal)) => {
                let _ = std::fs::remove_dir_all(&directory);
                Err(PersonalError::Unavailable(format!("{refusal:?}")))
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&directory);
                Err(PersonalError::Store(error))
            }
        }
    }

    /// What its store is given. Nobody reaches it over the relay, so it has
    /// no route. Its watch cursors are sealed with a key of its own place,
    /// made when it is first opened: nothing is written for a person no
    /// agent ever spoke to. Whatever it logs wakes whoever watches: its
    /// windows on this computer ([`Opened::watch`]) and the person's phones.
    /// So does what its log leaves out and a list still shows: what was read,
    /// and what became of an answer. A new or taken delivery wakes its route.
    fn ports(&self) -> Ports {
        let cursors = self.home.cursor_key().map_or_else(
            |error| {
                record_file_failed(OwnFile::WatchKey, FileStep::Write, &error);
                CursorKey::new()
            },
            |key| CursorKey::of(&key),
        );
        let (wake, route) = (Arc::clone(&self.wake), Arc::clone(&self.route));
        let on_delete = Arc::clone(&self.on_delete);
        let orders = Arc::clone(&self.orders);
        let stored = move |stored: Stored| {
            for change in &stored.changes {
                orders.changed(change);
                if let Change::DeleteMessage {
                    conversation, seq, ..
                } = change
                {
                    on_delete(conversation, *seq);
                }
            }
            let changes = &stored.changes;
            if changes.iter().any(|change| {
                matches!(
                    change,
                    Change::Log { .. }
                        | Change::MarkRead { .. }
                        | Change::SettleDelivery { .. }
                        | Change::ReviseDelivery(_)
                )
            }) {
                wake.rise();
            }
            // The first Run note is held before its agent launches. Its
            // successful delivery must rediscover that agent afterwards. A
            // question with a time, asked or opened again, sets when the
            // route next passes (#2843).
            if changes.iter().any(|change| match change {
                Change::AppendMessage(message) => message
                    .ask
                    .as_ref()
                    .is_some_and(|ask| ask.question.by_ms.is_some()),
                Change::SetAsk { ask, .. } => {
                    ask.state == dure_team::ask::AskState::Open && ask.question.by_ms.is_some()
                }
                change => matches!(
                    change,
                    Change::AddDelivery(_)
                        | Change::ReviseDelivery(_)
                        | Change::SettleDelivery {
                            state: DeliveryState::Taken,
                            ..
                        }
                ),
            }) {
                route.notify_one();
            }
        };
        Ports {
            stored: Box::new(stored),
            keys: Box::new(HostKeys),
            cursors: Box::new(SealedCursors(Arc::new(cursors))),
            route: Route {
                server_id: String::new(),
                relay: String::new(),
            },
            features: PERSONAL_FEATURES,
            test_keys: false,
        }
    }
}

impl Opened {
    /// Protect a delivery or file sweep from cancellation during handover.
    pub(crate) fn begin_work(&self) -> Result<tokio::sync::SemaphorePermit<'_>, PersonalError> {
        self.work.try_acquire().map_err(|_| PersonalError::Closed)
    }

    /// Answers a query of `who`.
    pub(crate) async fn ask(
        &self,
        home: &HomeId,
        who: Who,
        query: Query,
    ) -> Result<Decided<Answer>, PersonalError> {
        let asked = move |host: &Host<'_>, caller: &Caller, _: &mut dyn IdSource| {
            serve_query(host, caller, &query)
        };
        self.serve_as(home, &who, asked, Vec::new()).await
    }

    /// Resolves a quote for a live local agent of this backend that has never
    /// been registered in the personal workspace yet (#5695): read-only, with
    /// no rows written, while still enforcing the workspace's agent and quote
    /// feature flags. Personal workspaces do not offer `audit.v1`, so no audit
    /// entry is dropped by running read-only under the workspace owner.
    pub(crate) async fn resolve_quote_as_local_agent(
        &self,
        home: &HomeId,
        id: dure_team::id::QuoteId,
    ) -> Result<Decided<Answer>, PersonalError> {
        let query = Query::Quote { id };
        let asked = move |host: &Host<'_>, caller: &Caller, _: &mut dyn IdSource| {
            if !host.features.contains(&dure_team::host::feature::AGENTS) {
                return Served {
                    answer: Err(Refusal::FeatureMissing {
                        feature: dure_team::host::feature::AGENTS.to_string(),
                    }),
                    changes: Vec::new(),
                    effects: Vec::new(),
                };
            }
            serve_query(host, caller, &query)
        };
        let who = Who::Person {
            present: BTreeSet::new(),
        };
        self.serve_as(home, &who, asked, Vec::new()).await
    }

    /// Carries out a command of `who`: an agent's as it leaves this
    /// backend, the person's with what this backend knows of its agents
    /// filled in. A command only a backend sends on its own is never taken
    /// from either.
    pub(crate) async fn run(
        &self,
        home: &HomeId,
        who: Who,
        command: Command,
    ) -> Result<Decided<Reply>, PersonalError> {
        self.run_with_launch(home, who, command, None).await
    }

    /// Only the launch journal can identify a held prompt that already
    /// went to the runtime. Commit that evidence with an accepted change.
    pub(crate) async fn run_with_launch(
        &self,
        home: &HomeId,
        who: Who,
        command: Command,
        launched: Option<dure_team::conversation::Delivery>,
    ) -> Result<Decided<Reply>, PersonalError> {
        self.run_keeping(home, who, command, Vec::new(), launched, None)
            .await
    }

    /// [`Self::run_with_launch`], recording the verified connection origin
    /// (`App` or `Phone`) for a person's message or edit when proven by the
    /// backend's connection layer (#5695).
    pub(crate) async fn run_with_launch_origin(
        &self,
        home: &HomeId,
        who: Who,
        command: Command,
        launched: Option<dure_team::conversation::Delivery>,
        origin: Option<PersonOrigin>,
    ) -> Result<Decided<Reply>, PersonalError> {
        let verified = matches!(who, Who::Person { .. })
            .then_some(origin)
            .flatten();
        self.run_keeping(home, who, command, Vec::new(), launched, verified)
            .await
    }

    /// [`Self::run`], and keeps what this backend decided as the home with
    /// the last command it takes, in its transaction: only when the host
    /// carried it out.
    async fn run_keeping(
        &self,
        home: &HomeId,
        who: Who,
        command: Command,
        keep: Vec<HomeChange>,
        launched: Option<dure_team::conversation::Delivery>,
        origin: Option<PersonOrigin>,
    ) -> Result<Decided<Reply>, PersonalError> {
        if matches!(
            command,
            Command::SetManagers { .. } | Command::Settle { .. }
        ) {
            return Ok(Decided::RefusedAtHome(HomeRefusal::BackendOnly));
        }
        let commands = match &who {
            Who::Agent(_) => outgoing(&command).map(|command| vec![command]),
            Who::Person { present } => {
                let organization = self.organization.clone();
                self.at_home(home, present.clone(), move |home| {
                    for_person(home, &organization, &command)
                })
                .await?
            }
        };
        let commands = match commands {
            Ok(commands) => commands,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let mut reply = Reply::Done;
        let last = commands.len().saturating_sub(1);
        let mut keep = Some(keep);
        for (index, command) in commands.into_iter().enumerate() {
            let launch = launched.clone();
            let ran = move |host: &Host<'_>, caller: &Caller, ids: &mut dyn IdSource| {
                let mut served = direct::serve_sent(host, ids, caller, &command, false, origin);
                if served.answer.is_ok()
                    && let Some(id) = launch
                {
                    direct::include_launch(&mut served.changes, id, ids);
                }
                served
            };
            let kept = if index == last {
                keep.take().unwrap_or_default()
            } else {
                Vec::new()
            };
            match self.serve_as(home, &who, ran, kept).await? {
                Decided::Done(done) => reply = done,
                refused => return Ok(refused),
            }
        }
        Ok(Decided::Done(reply))
    }

    /// Serves a request of `who` in one transaction: as the person, on this
    /// backend; or as one of its agents, which says neither who it is there
    /// nor which request it works on. The home says that, from its record
    /// of the agent's turn as the request is served: a turn that ends
    /// meanwhile gives the request nothing of its own. `keep` is kept with
    /// it when the host carries it out.
    async fn serve_as<T: Send + 'static>(
        &self,
        home: &HomeId,
        who: &Who,
        serve: impl FnOnce(&Host<'_>, &Caller, &mut dyn IdSource) -> Served<T> + Send + 'static,
        keep: Vec<HomeChange>,
    ) -> Result<Decided<T>, PersonalError> {
        self.serve_bringing(home, who, serve, keep, None).await
    }

    /// [`Self::serve_as`], for a request that may bring a file's bytes for
    /// the store to keep with it.
    async fn serve_bringing<T: Send + 'static>(
        &self,
        home: &HomeId,
        who: &Who,
        serve: impl FnOnce(&Host<'_>, &Caller, &mut dyn IdSource) -> Served<T> + Send + 'static,
        keep: Vec<HomeChange>,
        file: Option<Staged>,
    ) -> Result<Decided<T>, PersonalError> {
        let agent = match who {
            Who::Person { .. } => None,
            Who::Agent(agent) => Some(agent.clone()),
        };
        let (organization, person, home) =
            (self.organization.clone(), self.person.clone(), home.clone());
        let now_ms = (self.clock)();
        let decide = move |host: &Host<'_>, records: &HomeRecords<'_>, ids: &mut dyn IdSource| {
            let acting = match &agent {
                None => None,
                Some(agent) => {
                    let present = BTreeSet::from([agent.clone()]);
                    let at_home = Home {
                        facts: host.facts,
                        records,
                        organization: &organization,
                        person: &person,
                        home: &home,
                        present: &present,
                        moved: Vec::new(),
                    };
                    match act(&at_home, agent, &organization) {
                        Ok(acting) => Some(acting),
                        Err(refusal) => {
                            let refused = Served {
                                answer: Ok(Err(refusal)),
                                changes: Vec::new(),
                                effects: Vec::new(),
                            };
                            return (refused, Vec::new());
                        }
                    }
                }
            };
            let caller = local_caller(&person, &home, acting, now_ms);
            let Served {
                answer,
                changes,
                effects,
            } = serve(host, &caller, ids);
            let mut keep = keep;
            keep.extend(route::superseded_attempts(host.facts, &changes));
            let served = Served {
                answer: answer.map(Ok),
                changes,
                effects,
            };
            (served, keep)
        };
        let served = match file {
            Some(file) => self.store.serve_home_keeping(file, decide).await,
            None => self.store.serve_home(decide).await,
        };
        Ok(match served.map_err(PersonalError::Store)? {
            Ok(Ok(done)) => Decided::Done(done),
            Ok(Err(refusal)) => Decided::RefusedAtHome(refusal),
            Err(refusal) => Decided::Refused(refusal),
        })
    }

    /// What the person may see of what the workspace logged after `cursor`,
    /// as [`Query::Watch`] answers it. With nothing to tell yet, it waits for
    /// something to be logged, up to `wait`, and then asks again: a window
    /// asks once more as soon as it is answered, so it hears of a change at
    /// once and asks little while nothing happens.
    pub(crate) async fn watch(
        &self,
        home: &HomeId,
        cursor: Option<Cursor>,
        limit: usize,
        wait: Duration,
        invalidated_at: i64,
    ) -> Result<Decided<Answer>, PersonalError> {
        let until = Instant::now() + wait;
        let began = self.wake.count();
        loop {
            // Read before asking, so that what is logged while the page is
            // read wakes the wait below.
            let seen = self.wake.count();
            let from = cursor.clone();
            let read = move |host: &Host<'_>, caller: &Caller, _: &mut dyn IdSource| {
                // Queue and progress changes have no log event. A window may
                // have been between watches when the annotation changed.
                let missed = invalidated_at > 0
                    && from.as_ref().is_some_and(|cursor| {
                        let whose = CursorFor::caller(host.organization, caller);
                        host.cursors
                            .open(&whose, cursor)
                            .is_some_and(|at| at.at_ms <= invalidated_at)
                    });
                let mut served = serve_query(
                    host,
                    caller,
                    &Query::Watch {
                        cursor: from,
                        limit,
                    },
                );
                if missed && let Ok(Answer::Watched(watched)) = &mut served.answer {
                    watched.gap = true;
                }
                served
            };
            let who = Who::Person {
                present: BTreeSet::new(),
            };
            let mut asked = self.serve_as(home, &who, read, Vec::new()).await?;
            // Delivery settlement changes the page's wait lines without
            // adding a message event. A watch must still invalidate it.
            if self.wake.count() != began
                && let Decided::Done(Answer::Watched(watched)) = &mut asked
                && watched.events.is_empty()
            {
                watched.gap = true;
            }
            let quiet = matches!(
                &asked,
                Decided::Done(Answer::Watched(watched)) if !watched.gap && watched.events.is_empty()
            );
            let left = until.saturating_duration_since(Instant::now());
            if !quiet || left.is_zero() {
                return Ok(asked);
            }
            self.changed_past(seen, left).await?;
        }
    }

    /// How many times what its person reads changed so far.
    pub(crate) fn changed(&self) -> u64 {
        self.wake.count()
    }

    /// Waits until [`Self::changed`] is no longer `seen`, or `wait` has passed.
    pub(crate) async fn changed_past(
        &self,
        seen: u64,
        wait: Duration,
    ) -> Result<(), PersonalError> {
        let wake = Arc::clone(&self.wake);
        tokio::task::spawn_blocking(move || wake.wait_past(seen, wait))
            .await
            .map_err(|_| PersonalError::Unavailable("its watch stopped".to_string()))
    }

    /// The agent of this backend that a principal of the workspace is, if
    /// one is.
    pub(crate) async fn agent_of(
        &self,
        home: &HomeId,
        principal: &PrincipalId,
    ) -> Result<Option<AgentRef>, PersonalError> {
        let (home, principal) = (home.clone(), principal.clone());
        self.look(move |facts| {
            let (at, agent) = facts.agent_home(&principal)?;
            (at == home).then_some(agent)
        })
        .await
    }

    async fn look<T: Send + 'static>(
        &self,
        read: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
    ) -> Result<T, PersonalError> {
        look(&self.store, read).await
    }

    /// Commits local changes without settling a delivery.
    pub(crate) async fn keep_at_home(&self, changes: Vec<HomeChange>) -> Result<(), PersonalError> {
        let kept = self.store.serve_home(move |_, _, _| {
            let done = Served {
                answer: Ok(()),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (done, changes)
        });
        refused_as_unavailable(kept.await.map_err(PersonalError::Store)?)
    }

    /// Reads the workspace as this backend, the home of `present`, sees it:
    /// the host's records and the home's own, in one transaction.
    async fn at_home<T: Send + 'static>(
        &self,
        home: &HomeId,
        present: BTreeSet<AgentRef>,
        read: impl FnOnce(&Home<'_>) -> T + Send + 'static,
    ) -> Result<T, PersonalError> {
        let (organization, person, home) =
            (self.organization.clone(), self.person.clone(), home.clone());
        let seen = self.store.serve_home(move |host, records, _| {
            let home = Home {
                facts: host.facts,
                records,
                organization: &organization,
                person: &person,
                home: &home,
                present: &present,
                moved: Vec::new(),
            };
            let read = Served {
                answer: Ok(read(&home)),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (read, Vec::new())
        });
        refused_as_unavailable(seen.await.map_err(PersonalError::Store)?)
    }
}

/// The caller of a request that comes over this backend's local socket: its
/// person, on this backend, and on no device.
///
/// The socket proves only that the request comes from a process of the
/// user this backend runs as. So a request that names no agent speaks as
/// the person, also when an agent's process sent it and hid which agent it
/// is (lead ruling on #2651). That gives it nothing input to the agent's
/// terminal could not: a backend's caller confirms nothing (`Attested::No`),
/// and what needs the person's word, their device signs on its own
/// connection.
fn local_caller(
    person: &PrincipalId,
    home: &HomeId,
    acting: Option<Acting>,
    now_ms: i64,
) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home.clone()),
        acting,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    }
}

/// This backend, as the home of the agents in its personal workspace: every
/// agent here belongs to that workspace alone, and none manages another.
/// Where each agent is between turns, and what waits for it, are the home's
/// own records, kept beside the host's.
struct Home<'a> {
    facts: &'a dyn HostFacts,
    records: &'a HomeRecords<'a>,
    organization: &'a OrgId,
    person: &'a PrincipalId,
    home: &'a HomeId,
    present: &'a BTreeSet<AgentRef>,
    /// What a reading decided and is not kept yet: the records say
    /// otherwise until then.
    moved: Vec<HomeChange>,
}

impl HomeFacts for Home<'_> {
    fn agent(&self, agent: &AgentRef) -> Option<HomeAgent> {
        self.present.contains(agent).then(|| HomeAgent {
            organization: self.organization.clone(),
            manager: None,
            skips_prompts: false,
        })
    }

    fn settings(&self, _agent: &AgentRef) -> AgentSettings {
        AgentSettings::default()
    }

    fn me(&self, organization: &OrgId) -> Option<PrincipalId> {
        (organization == self.organization).then(|| self.person.clone())
    }

    fn hosted_here(&self, organization: &OrgId) -> bool {
        organization == self.organization
    }

    fn principal_of(&self, agent: &AgentRef) -> Option<PrincipalId> {
        // The core lets one agent stand once, and only for its owner here.
        let principal = self.facts.agent_principal(self.home, agent)?;
        let owner = self
            .facts
            .principal(&principal)
            .and_then(|facts| facts.owner);
        (owner.as_ref() == Some(self.person)).then_some(principal)
    }

    fn agent_of(&self, organization: &OrgId, principal: &PrincipalId) -> Option<AgentRef> {
        if organization != self.organization {
            return None;
        }
        let (home, agent) = self.facts.agent_home(principal)?;
        (&home == self.home).then_some(agent)
    }

    fn turn(&self, agent: &AgentRef) -> Turn {
        let moved = self.moved.iter().rev().find_map(|change| match change {
            HomeChange::SetTurn { agent: set, turn } if set == agent => Some(turn.clone()),
            _ => None,
        });
        moved.unwrap_or_else(|| self.records.turn(agent))
    }

    fn held(&self, agent: &AgentRef) -> Vec<Held> {
        let mut held = self.records.held(agent);
        held.retain(|held| {
            !self.moved.iter().any(|change| {
                matches!(change, HomeChange::Release { held: gone, .. }
                    | HomeChange::Drop { held: gone, .. } if gone == &held.id())
            })
        });
        held
    }

    fn seen(&self, item: &InboxRef) -> bool {
        self.records.seen(item)
    }

    fn dropped(&self, item: &InboxRef) -> bool {
        self.records.dropped(item)
    }

    /// The host is this same backend: its own records say whether the
    /// message is still there, and whether the host still has the delivery
    /// as held here. A delivery it has not is given to nobody.
    fn withdrawn(&self, deliver: &Deliver) -> bool {
        let delivery = &deliver.delivery;
        let held = self
            .facts
            .delivery(&delivery.id)
            .is_some_and(|found| found.state == DeliveryState::Held);
        let there = self
            .facts
            .message(&delivery.conversation, delivery.seq)
            .is_some_and(|message| message.deleted_at_ms.is_some() == delivery.retracted());
        &deliver.organization == self.organization && !(held && there)
    }
}

/// Its one person, as its charter names them. A store kept in its place
/// that is not of the personal kind, such as a team organization's moved
/// there, is not served as it: a team organization lets in others.
async fn person(store: &TeamStore) -> Result<PrincipalId, PersonalError> {
    match look(store, |facts| facts.charter()).await? {
        Some(charter) if charter.kind == OrganizationKind::Personal => Ok(charter.root),
        Some(_) => Err(PersonalError::Unavailable(
            "the organization kept there is not a personal one".to_string(),
        )),
        None => Err(PersonalError::Unavailable(
            "it holds no charter".to_string(),
        )),
    }
}

async fn look<T: Send + 'static>(
    store: &TeamStore,
    read: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
) -> Result<T, PersonalError> {
    let seen = store.serve(move |host, _| Served {
        answer: Ok(read(host.facts)),
        changes: Vec::new(),
        effects: Vec::new(),
    });
    refused_as_unavailable(seen.await.map_err(PersonalError::Store)?)
}

/// What a read came to. A read answers whatever it found, so a refusal is
/// not its own: it is told as the workspace being out of reach.
fn refused_as_unavailable<T>(read: Result<T, Refusal>) -> Result<T, PersonalError> {
    read.map_err(|refusal| PersonalError::Unavailable(format!("{refusal:?}")))
}

async fn close(opened: Option<Opened>) {
    if let Some(opened) = opened
        && let Err(error) = opened.store.close().await
    {
        record_work_failed(WorkStep::Close, None, &PersonalError::Store(error));
    }
}
