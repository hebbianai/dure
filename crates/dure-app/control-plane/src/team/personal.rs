//! The personal workspace of this backend's person (#2651): one organization
//! of the personal kind, kept in `team/personal/`, where the person and the
//! agents this backend runs talk. Nobody joins it and nobody signs there, so
//! it needs no relay route, no key and no team switch: only its own switch,
//! which the person turns on.
//!
//! The rules are the core's. The person's requests go through the home role
//! as a backend's do ([`for_person`], [`act`], [`outgoing`]), with this
//! backend as the home: its agents are those it runs, each known by the id
//! it gives them, and none is managed by another here yet.
//!
//! It is opened, and founded the first time, only while it is on and this
//! backend holds the phone hub's host lock, as the hosted organizations
//! are: one process has its file at a time.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_team::frame::Cursor;
use dure_team::home::{
    AgentSettings, Held, HomeAgent, HomeFacts, HomeRefusal, InboxRef, Origin, Turn, act,
    for_person, outgoing,
};
use dure_team::host::{
    Acting, Answer, Caller, Change, Command, Host, HostFacts, IdSource, PERSONAL_FEATURES, Query,
    Refusal, Reply, Route, Served, found_personal, serve_query,
};
use dure_team::id::{AgentRef, HomeId, OrgId, PrincipalId};
use dure_team::policy::{Attested, Context};
use dure_team::principal::OrganizationKind;
use dure_team_sqlite::{Ports, StoreError, Stored, TeamStore};

use super::cursor::{CursorKey, SealedCursors};
use super::home::{Audited, NotKept, TeamHome};
use super::ports::{Clock, HostKeys};
use super::watch::Wake;
use crate::ControlPlaneError;
use crate::phone_hub::HostLock;

/// What the workspace is called in its store. Each app names it in its own
/// words.
const NAME: &str = "Personal";

/// The person's personal workspace, while this backend hosts.
pub(crate) struct PersonalWorkspace {
    home: TeamHome,
    clock: Clock,
    /// What wakes its watchers: it rises each time the workspace logs
    /// something, whoever asked for it.
    wake: Arc<Wake>,
    /// One step at a time: opening, founding, turning off and closing.
    state: tokio::sync::Mutex<Kept>,
}

enum Kept {
    /// Its switch is off: nothing is opened.
    Off,
    /// On, and opened when first asked for.
    On(Option<Opened>),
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
    clock: Clock,
    wake: Arc<Wake>,
}

/// Why the workspace could not be reached.
#[derive(Debug)]
pub(crate) enum PersonalError {
    /// Its switch is off.
    Off,
    /// This backend no longer hosts.
    Closed,
    /// It is kept here and could not be opened, for this reason.
    Unavailable(String),
    Store(StoreError),
    Storage(ControlPlaneError),
}

impl std::fmt::Display for PersonalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => formatter.write_str("the personal workspace is off"),
            Self::Closed => formatter.write_str("this backend no longer hosts"),
            Self::Unavailable(why) => {
                write!(formatter, "the personal workspace cannot be opened: {why}")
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
    /// The workspace kept in `home`, while `lock` is held: on or off as its
    /// switch was kept.
    pub(crate) fn open(home: TeamHome, _lock: &HostLock, clock: Clock, on: bool) -> Self {
        home.sweep_tombstones();
        Self {
            home,
            clock,
            wake: Arc::default(),
            state: tokio::sync::Mutex::new(if on { Kept::On(None) } else { Kept::Off }),
        }
    }

    /// Whether its switch is on.
    pub(crate) async fn on(&self) -> bool {
        matches!(*self.state.lock().await, Kept::On(_))
    }

    /// Whether its switch is off, as against this backend no longer
    /// hosting.
    pub(crate) async fn off(&self) -> bool {
        matches!(*self.state.lock().await, Kept::Off)
    }

    /// Turns it on or off. Off lets go of its file; what it holds stays.
    pub(crate) async fn set(&self, on: bool) {
        let mut state = self.state.lock().await;
        match (&mut *state, on) {
            (Kept::Closed, _) | (Kept::On(_), true) | (Kept::Off, false) => {}
            (Kept::Off, true) => *state = Kept::On(None),
            (Kept::On(opened), false) => {
                let opened = opened.take();
                *state = Kept::Off;
                close(opened).await;
            }
        }
    }

    /// Lets go of its file. Nothing is opened afterwards.
    pub(crate) async fn close(&self) {
        let mut state = self.state.lock().await;
        if let Kept::On(opened) = std::mem::replace(&mut *state, Kept::Closed) {
            close(opened).await;
        }
    }

    /// The workspace, open: opened now if it was not, and founded if this
    /// home keeps none yet.
    pub(crate) async fn opened(&self) -> Result<Opened, PersonalError> {
        let mut state = self.state.lock().await;
        match &mut *state {
            Kept::Off => Err(PersonalError::Off),
            Kept::Closed => Err(PersonalError::Closed),
            Kept::On(Some(opened)) => Ok(opened.clone()),
            Kept::On(opened) => {
                let made = self.open_or_found().await?;
                *opened = Some(made.clone());
                Ok(made)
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
                let read = person(&store).await;
                match read {
                    Ok(person) => Ok(Opened {
                        organization,
                        person,
                        store,
                        clock: Arc::clone(&self.clock),
                        wake: Arc::clone(&self.wake),
                    }),
                    Err(error) => {
                        let _ = store.close().await;
                        Err(error)
                    }
                }
            }
            // Its founding stopped before it held anything: it is founded
            // again, under a new id.
            Err(StoreError::Missing) => {
                self.home
                    .remove(&organization)
                    .map_err(PersonalError::Storage)?;
                self.found().await
            }
            Err(error) => Err(PersonalError::Unavailable(error.to_string())),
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
                    eprintln!("[team-personal] Could not add to the home audit: {error}");
                }
                Ok(Opened {
                    organization,
                    person,
                    store,
                    clock: Arc::clone(&self.clock),
                    wake: Arc::clone(&self.wake),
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
    /// made when it is first opened: nothing is written for a person who
    /// never turns it on. Whatever it logs wakes whoever watches, from this
    /// computer: its windows ([`Opened::watch`]).
    fn ports(&self) -> Ports {
        let cursors = self.home.cursor_key().map_or_else(
            |error| {
                eprintln!("[team-personal] Could not keep the watch cursor key: {error}");
                CursorKey::new()
            },
            |key| CursorKey::of(&key),
        );
        let wake = Arc::clone(&self.wake);
        let stored = move |stored: Stored| {
            if stored
                .changes
                .iter()
                .any(|change| matches!(change, Change::Log { .. }))
            {
                wake.rise();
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
    /// Answers a query of `who`.
    pub(crate) async fn ask(
        &self,
        home: &HomeId,
        who: Who,
        query: Query,
    ) -> Result<Decided<Answer>, PersonalError> {
        let caller = match self.caller(home, &who).await? {
            Ok(caller) => caller,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let asked = self
            .store
            .serve(move |host, _| serve_query(host, &caller, &query))
            .await
            .map_err(PersonalError::Store)?;
        Ok(match asked {
            Ok(answer) => Decided::Done(answer),
            Err(refusal) => Decided::Refused(refusal),
        })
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
        if matches!(
            command,
            Command::SetManagers { .. } | Command::Settle { .. }
        ) {
            return Ok(Decided::RefusedAtHome(HomeRefusal::BackendOnly));
        }
        let caller = match self.caller(home, &who).await? {
            Ok(caller) => caller,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let commands = match &who {
            Who::Agent(_) => outgoing(&command).map(|command| vec![command]),
            Who::Person { present } => {
                let (organization, person, home) =
                    (self.organization.clone(), self.person.clone(), home.clone());
                let present = present.clone();
                self.look(move |facts| {
                    let home = Home::new(facts, &organization, &person, &home, &present);
                    for_person(&home, &organization, &command)
                })
                .await?
            }
        };
        let commands = match commands {
            Ok(commands) => commands,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let mut reply = Reply::Done;
        for command in commands {
            let caller = caller.clone();
            let ran = self
                .store
                .run(caller, command)
                .await
                .map_err(PersonalError::Store)?;
            match ran {
                Ok(done) => reply = done,
                Err(refusal) => return Ok(Decided::Refused(refusal)),
            }
        }
        Ok(Decided::Done(reply))
    }

    /// How a request of `who` reaches the rules: as the person, on this
    /// backend; or as one of its agents, which says neither who it is there
    /// nor which request it works on.
    async fn caller(
        &self,
        home: &HomeId,
        who: &Who,
    ) -> Result<Result<Caller, HomeRefusal>, PersonalError> {
        let acting = match who {
            Who::Person { .. } => None,
            Who::Agent(agent) => {
                let (organization, person, home) =
                    (self.organization.clone(), self.person.clone(), home.clone());
                let agent = agent.clone();
                let acting = self
                    .look(move |facts| {
                        let present = BTreeSet::from([agent.clone()]);
                        let home = Home::new(facts, &organization, &person, &home, &present);
                        act(&home, &agent, &organization)
                    })
                    .await?;
                match acting {
                    Ok(acting) => Some(acting),
                    Err(refusal) => return Ok(Err(refusal)),
                }
            }
        };
        Ok(Ok(local_caller(&self.person, home, acting, (self.clock)())))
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
    ) -> Result<Decided<Answer>, PersonalError> {
        let until = Instant::now() + wait;
        loop {
            // Read before asking, so that what is logged while the page is
            // read wakes the wait below.
            let seen = self.wake.count();
            let query = Query::Watch {
                cursor: cursor.clone(),
                limit,
            };
            let who = Who::Person {
                present: BTreeSet::new(),
            };
            let asked = self.ask(home, who, query).await?;
            let quiet = matches!(
                &asked,
                Decided::Done(Answer::Watched(watched)) if !watched.gap && watched.events.is_empty()
            );
            let left = until.saturating_duration_since(Instant::now());
            if !quiet || left.is_zero() {
                return Ok(asked);
            }
            let wake = Arc::clone(&self.wake);
            tokio::task::spawn_blocking(move || wake.wait_past(seen, left))
                .await
                .map_err(|_| PersonalError::Unavailable("its watch stopped".to_string()))?;
        }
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

    /// Which of `agents` of this backend are in the workspace, and which of
    /// `principals` are agents of this backend: each pair once, by the agent
    /// of this backend and its principal there.
    pub(crate) async fn agents(
        &self,
        home: &HomeId,
        agents: Vec<AgentRef>,
        principals: Vec<PrincipalId>,
    ) -> Result<Vec<(AgentRef, PrincipalId)>, PersonalError> {
        let (person, home) = (self.person.clone(), home.clone());
        self.look(move |facts| {
            let mut found = BTreeSet::new();
            for agent in agents {
                // One agent stands once here, for whoever owns it: it is
                // the person's only when they own it.
                let principal = facts.agent_principal(&home, &agent).filter(|principal| {
                    facts.principal(principal).and_then(|found| found.owner) == Some(person.clone())
                });
                if let Some(principal) = principal {
                    found.insert((agent, principal));
                }
            }
            for principal in principals {
                if let Some((at, agent)) = facts.agent_home(&principal)
                    && at == home
                {
                    found.insert((agent, principal));
                }
            }
            found.into_iter().collect()
        })
        .await
    }

    async fn look<T: Send + 'static>(
        &self,
        read: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
    ) -> Result<T, PersonalError> {
        look(&self.store, read).await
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
/// agent here belongs to that workspace alone, none manages another, and
/// nothing waits for an agent's turn, since nothing is delivered yet.
struct Home<'a> {
    facts: &'a dyn HostFacts,
    organization: &'a OrgId,
    person: &'a PrincipalId,
    home: &'a HomeId,
    present: &'a BTreeSet<AgentRef>,
}

impl<'a> Home<'a> {
    fn new(
        facts: &'a dyn HostFacts,
        organization: &'a OrgId,
        person: &'a PrincipalId,
        home: &'a HomeId,
        present: &'a BTreeSet<AgentRef>,
    ) -> Self {
        Self {
            facts,
            organization,
            person,
            home,
            present,
        }
    }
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

    fn turn(&self, _agent: &AgentRef) -> Turn {
        Turn::Idle {
            last: Origin::Direct,
        }
    }

    fn held(&self, _agent: &AgentRef) -> Vec<Held> {
        Vec::new()
    }

    fn seen(&self, _item: &InboxRef) -> bool {
        false
    }

    fn dropped(&self, _item: &InboxRef) -> bool {
        false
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
    match seen.await.map_err(PersonalError::Store)? {
        Ok(seen) => Ok(seen),
        Err(refusal) => Err(PersonalError::Unavailable(format!("{refusal:?}"))),
    }
}

async fn close(opened: Option<Opened>) {
    if let Some(opened) = opened
        && let Err(error) = opened.store.close().await
    {
        eprintln!("[team-personal] Could not close the personal workspace: {error}");
    }
}
