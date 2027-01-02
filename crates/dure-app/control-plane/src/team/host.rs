use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dure_team::frame::Cursor;
use dure_team::host::{
    Answer, Caller, Change, Command, Effect, FEATURES, Founding, Greeted, Host, HostFacts,
    HostFrame, IdSource, JoinerFrame, MAX_PAGE_ITEMS, Query, Refusal, Reply, Route, SEAL_WITHIN_MS,
    Served, Watched, found, freeze, greeted, opened, serve_framed_query, serve_join, serve_query,
};
use dure_team::id::{ClientId, DeviceId, Handle, InviteId, OrgId, PrincipalId};
use dure_team::identity::{Credential, Opener, Session};
use dure_team::policy::{Attested, Context};
use dure_team::principal::{OrganizationKind, Standing};
use dure_team_sqlite::{Ports, StoreError, Stored, TeamStore};

use super::attested::SignedCommand;
use super::cursor::{CursorKey, SealedCursors};
use super::home::{self, NotKept, TeamHome};
use super::ports::{Clock, HostKeys, stand_in};
use super::watch::{Closer, Wake};
use crate::ControlPlaneError;
use crate::backend_log::event::{
    FileStep, OwnFile, Reason, SystemCode, SystemRefusal, TeamStep, team_store_failed,
};
use crate::backend_log::{record, record_file_failed};
use crate::phone_hub::HostLock;

/// The organizations kept in a home, open while this backend holds the
/// phone hub's host lock.
///
/// An organization is reached through the hub, so nothing is hosted until
/// the hub gives the route its members dial ([`TeamHost::set_route`]). Then
/// every organization is opened. One that could not be opened, or that was
/// made after, is opened when it is next asked for, so a file another backend
/// had not yet let go of, or a directory read that failed, costs one try and
/// not the organization. Once closed, nothing is opened again.
pub(crate) struct TeamHost {
    home: TeamHome,
    clock: Clock,
    /// How members reach this host, while the hub has a route for them.
    route: Mutex<Option<Route>>,
    /// What is open, or `None` once closed. Read for every request.
    open: Mutex<Option<BTreeMap<OrgId, TeamStore>>>,
    /// Held by whatever changes what is open: opening, making and closing
    /// happen one at a time, so a store is never opened twice or left open
    /// after the close.
    changing: tokio::sync::Mutex<()>,
    /// What wakes each organization's watchers, made when first asked for.
    wakes: Mutex<BTreeMap<OrgId, Arc<Wake>>>,
    /// What ends a removed device's connections, while the hub's team link
    /// runs. Each store's hook asks it after its commit.
    closer: Arc<Mutex<Option<Closer>>>,
    /// What seals the cursors of this hosting's watches.
    cursors: Arc<CursorKey>,
    /// What this backend offers the teams it hosts, by the contract's names
    /// (D0 10). Each store is given it, and a frame that relies on anything
    /// else is refused before its request is decided.
    features: &'static [&'static str],
    /// Whether a device with keys in a plain file counts as one the system
    /// binds its keys to, decided once as the host starts.
    test_keys: bool,
}

/// How many organizations one host keeps at most, unsealed ones included.
/// Any program of the home owner can ask for one, so there is a bound; and
/// the hub keeps four members' places for each organization it serves, up
/// to eight (lead ruling on #1405, places).
pub(crate) const MAX_HOSTED: usize = 8;

/// A new organization, as its founder's app is told of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Created {
    pub(crate) organization: OrgId,
    pub(crate) principal: PrincipalId,
    pub(crate) device: DeviceId,
    pub(crate) handle: Handle,
}

/// An organization hosted here, as the home owner is shown it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Listed {
    pub(crate) organization: OrgId,
    pub(crate) name: Option<String>,
    pub(crate) agent_questions: bool,
    pub(crate) state: State,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum State {
    /// Founded, and waiting for its founder to seal it.
    Unsealed,
    Active,
    /// Frozen by this host: read-only, until an owner opens it again by
    /// answering this freeze, the newest (D0 6).
    Frozen {
        freeze: u64,
    },
    /// Kept here and not opened, for this reason.
    Unavailable(String),
}

/// Who sends a request, as the transport proved them: the principal and the
/// device it signed in as. When it is sent is the host's to say. Nothing a
/// caller says makes its request attested: only a device's signature on
/// the request, which the host checks against that device's row, does.
#[derive(Clone, Debug)]
pub(crate) struct Proven {
    pub(crate) principal: PrincipalId,
    pub(crate) device: Option<DeviceId>,
}

impl Proven {
    pub(super) fn at(self, now_ms: i64) -> Caller {
        Caller {
            principal: self.principal,
            device: self.device,
            // A member's device reaches the host by itself: it is no
            // backend, and acts for no agent.
            home: None,
            acting: None,
            context: Context {
                now_ms,
                attested: Attested::No,
            },
        }
    }
}

/// Why a request could not be served. What the rules refuse is an answer,
/// not one of these.
#[derive(Debug)]
pub(crate) enum TeamHostError {
    /// No organization by that id is kept here.
    Unknown,
    /// It is kept here and could not be opened, for this reason.
    Unavailable(String),
    /// It is kept here, and its store refused to open.
    Unopened(StoreError),
    /// Its directory holds no organization: its making stopped half way.
    Unfounded,
    /// What was sent to seal an organization, or to open one again, is some
    /// other command than the one it names.
    NotThe(&'static str),
    /// This host has stopped hosting.
    Closed,
    /// The hub gives members no route to this host: it is off, or has no
    /// identity of its own.
    NoRoute,
    /// As many organizations are hosted here as one host keeps.
    TooMany,
    Store(StoreError),
    Storage(ControlPlaneError),
}

impl TeamHostError {
    /// Whether the host failed at something of its own, its store or its
    /// disk, rather than having nothing by that name to serve.
    pub(crate) fn is_fault(&self) -> bool {
        match self {
            Self::Unknown | Self::Unfounded | Self::Closed | Self::NoRoute => false,
            Self::Unavailable(_)
            | Self::Unopened(_)
            | Self::NotThe(_)
            | Self::TooMany
            | Self::Store(_)
            | Self::Storage(_) => true,
        }
    }
}

impl fmt::Display for TeamHostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => formatter.write_str("no such organization is hosted here"),
            Self::Unavailable(why) => write!(formatter, "the organization cannot be opened: {why}"),
            Self::Unopened(error) => {
                write!(formatter, "the organization cannot be opened: {error}")
            }
            Self::Unfounded => formatter.write_str("no organization is stored here"),
            Self::NotThe(what) => write!(formatter, "the command is no {what}"),
            Self::Closed => formatter.write_str("this backend no longer hosts organizations"),
            Self::NoRoute => {
                formatter.write_str("the phone hub gives members no route to this host")
            }
            Self::TooMany => write!(
                formatter,
                "this host keeps at most {MAX_HOSTED} organizations"
            ),
            Self::Store(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TeamHostError {}

/// Records that a team's store failed at `step`.
pub(super) fn record_team_failed(step: TeamStep, error: &impl SystemRefusal) {
    record(team_store_failed(step, error.reason(), error.system_code()));
}

pub(super) fn store_system_code(error: &StoreError) -> Option<SystemCode> {
    match error {
        StoreError::Io(error) => error.system_code(),
        _ => None,
    }
}

impl SystemRefusal for TeamHostError {
    fn system_code(&self) -> Option<SystemCode> {
        match self {
            Self::Unopened(error) | Self::Store(error) => store_system_code(error),
            Self::Storage(error) => error.system_code(),
            _ => None,
        }
    }

    fn reason(&self) -> Option<Reason> {
        match self {
            Self::Unknown => Reason::of("unknown"),
            Self::Unavailable(_) => Reason::of("unavailable"),
            Self::Unfounded => Reason::of("unfounded"),
            Self::NotThe(_) => Reason::of("other_command"),
            Self::Closed => Reason::of("not_hosted"),
            Self::NoRoute => Reason::of("no_route"),
            Self::TooMany => Reason::of("too_many"),
            Self::Unopened(error) | Self::Store(error) => Reason::of(error.code()),
            Self::Storage(_) => Reason::of("storage"),
        }
    }
}

impl TeamHost {
    pub(crate) fn protected(&self) -> bool {
        self.home.protected()
    }

    /// A status refresh verifies the directory, without recreating it,
    /// syncing it or dropping connections while everything is intact.
    pub(crate) fn needs_protection(&self) -> bool {
        !self.protected() || self.closed() || !matches!(self.home.parent(), Ok(Some(_)))
    }

    pub(crate) fn closed(&self) -> bool {
        self.stores().is_none()
    }

    /// Hosts the organizations kept in `home` for as long as `lock` is held,
    /// once it has a route.
    pub(crate) fn open(home: TeamHome, _lock: &HostLock, clock: Clock) -> Self {
        home.sweep_tombstones();
        let test_keys = home.takes_test_keys();
        // A key that cannot be kept still seals: its cursors last as long as
        // this host does.
        let cursors = home.cursor_key().map_or_else(
            |error| {
                record_file_failed(OwnFile::WatchKey, FileStep::Write, &error);
                CursorKey::new()
            },
            |key| CursorKey::of(&key),
        );
        Self {
            home,
            clock,
            route: Mutex::new(None),
            open: Mutex::new(Some(BTreeMap::new())),
            changing: tokio::sync::Mutex::new(()),
            wakes: Mutex::new(BTreeMap::new()),
            closer: Arc::new(Mutex::new(None)),
            cursors: Arc::new(cursors),
            features: FEATURES,
            test_keys,
        }
    }

    /// What wakes the watchers of `organization`.
    pub(crate) fn wake(&self, organization: &OrgId) -> Arc<Wake> {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(wakes.entry(organization.clone()).or_default())
    }

    /// Has every organization's watchers look again.
    pub(super) fn wake_every_watch(&self) {
        let wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        wakes.values().for_each(|wake| wake.rise());
    }

    /// Gives what ends a removed device's connections, or takes it away
    /// when the team link stops.
    pub(crate) fn set_closer(&self, closer: Option<Closer>) {
        *self.closer.lock().unwrap_or_else(PoisonError::into_inner) = closer;
    }

    /// What each store of `organization` is given: the keys members sign
    /// with, the route, and a hook that, once a change is stored, ends the
    /// connections of each device the rules said to close, and wakes the
    /// organization's watchers.
    fn ports_for(&self, organization: &OrgId, route: Route) -> Ports {
        let wake = self.wake(organization);
        let closer = Arc::clone(&self.closer);
        let organization = organization.clone();
        let stored = move |stored: Stored| {
            for effect in &stored.effects {
                let Effect::CloseConnections { devices } = effect;
                let closer = closer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(closer) = closer {
                    for device in devices {
                        closer(&organization, device);
                    }
                }
            }
            // Only what a watcher could be told wakes it: an entry of the
            // organization's log, or a connection to end. The counts of
            // hellos and the like are stored all the time.
            let logged = stored
                .changes
                .iter()
                .any(|change| matches!(change, Change::Log { .. }));
            if logged || !stored.effects.is_empty() {
                wake.rise();
            }
        };
        Ports {
            stored: Box::new(stored),
            keys: Box::new(HostKeys),
            cursors: Box::new(SealedCursors(Arc::clone(&self.cursors))),
            route,
            features: self.features,
            test_keys: self.test_keys,
        }
    }

    /// Takes the route the hub now gives, and hosts by it: every store is
    /// opened again under it, since each answers with the route it was
    /// opened with. With none, nothing is hosted. One that cannot be opened
    /// is said why, and the others are served.
    pub(crate) async fn set_route(&self, route: Option<Route>) {
        let _changing = self.changing.lock().await;
        if *self.route.lock().unwrap_or_else(PoisonError::into_inner) == route {
            return;
        }
        let stores = match self.stores().as_mut() {
            Some(stores) => std::mem::take(stores),
            // Closed: nothing is hosted again.
            None => return,
        };
        close_each(stores).await;
        *self.route.lock().unwrap_or_else(PoisonError::into_inner) = route.clone();
        if route.is_none() {
            return;
        }
        match self.home.kept() {
            Ok(kept) => {
                for organization in kept {
                    if let Err(error) = self.open_kept(&organization).await {
                        record_team_failed(TeamStep::Open, &error);
                    }
                }
            }
            Err(error) => record_file_failed(OwnFile::TeamFolder, FileStep::Read, &error),
        }
    }

    /// The route members reach this host by, while there is one.
    pub(crate) fn route(&self) -> Option<Route> {
        self.route
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Founds a new organization for the home owner's app, always under a
    /// new id, and hosts it unsealed. The same request sent again answers
    /// the organization it made. Unsealed organizations that waited too long
    /// are deleted first, and then at most [`MAX_HOSTED`] are hosted.
    pub(crate) async fn create(
        &self,
        client_id: ClientId,
        founding: Founding,
    ) -> Result<Result<Created, Refusal>, TeamHostError> {
        let _changing = self.changing.lock().await;
        if self.stores().is_none() {
            return Err(TeamHostError::Closed);
        }
        let route = self.route().ok_or(TeamHostError::NoRoute)?;
        self.sweep().await;
        let kept = self.home.kept().map_err(TeamHostError::Storage)?;
        let mut hosted = kept.len();
        for organization in &kept {
            let asked = self
                .home
                .directory_of(organization)
                .ok()
                .and_then(|directory| self.home.created(&directory));
            if asked.is_some_and(|asked| asked.client_id == client_id) {
                match self.founded(organization, founding.name.kind()).await {
                    // Its making stopped before it held anything: nobody was
                    // answered, and it is made again.
                    Err(TeamHostError::Unfounded) => {
                        self.remove(organization).await?;
                        hosted -= 1;
                    }
                    found => return found,
                }
            }
        }
        if hosted >= MAX_HOSTED {
            return Err(TeamHostError::TooMany);
        }
        let (organization, directory) = self.home.make_new().map_err(TeamHostError::Storage)?;
        let now_ms = (self.clock)();
        let asked = home::Created {
            client_id: client_id.clone(),
            at_ms: now_ms,
        };
        let decide = move |host: &Host<'_>, ids: &mut dyn IdSource| match found(
            host, ids, now_ms, &founding,
        ) {
            Ok(founded) => Served {
                changes: founded.changes.clone(),
                answer: Ok(founded),
                effects: Vec::new(),
            },
            Err(refusal) => Served {
                answer: Err(refusal),
                changes: Vec::new(),
                effects: Vec::new(),
            },
        };
        let made = self
            .home
            .record_created(&directory, &asked)
            .map_err(TeamHostError::Storage);
        let made = match made {
            Ok(()) => {
                let ports = self.ports_for(&organization, route);
                TeamStore::found(&directory, organization.clone(), ports, decide)
                    .await
                    .map_err(TeamHostError::Store)
            }
            Err(error) => Err(error),
        };
        match made {
            Ok(Ok((store, founded))) => {
                self.hold(&organization, store);
                self.audit("create", &organization, Some(client_id), None, now_ms);
                Ok(Ok(Created {
                    organization,
                    principal: founded.principal,
                    device: founded.device,
                    handle: founded.handle,
                }))
            }
            Ok(Err(refusal)) => {
                // The directory was made for this organization a moment ago
                // and nothing has it open, so nothing is lost with it.
                let _ = std::fs::remove_dir_all(&directory);
                Ok(Err(refusal))
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&directory);
                Err(error)
            }
        }
    }

    /// The organization a request already made, as its creation answered.
    async fn founded(
        &self,
        organization: &OrgId,
        kind: OrganizationKind,
    ) -> Result<Result<Created, Refusal>, TeamHostError> {
        let store = self.store_held(organization).await?;
        let organization = organization.clone();
        let now_ms = (self.clock)();
        let seen = look(&store, move |facts| {
            let charter = facts.charter()?;
            if charter.kind != kind {
                return Some(Err(Refusal::ClientIdReused));
            }
            let root = charter.root;
            let handle = facts.person_record(&root)?.handle;
            let device = facts.devices_of(&root, now_ms, 1).into_iter().next()?;
            Some(Ok(Created {
                organization,
                principal: root,
                device,
                handle,
            }))
        });
        seen.await?.ok_or(TeamHostError::Unavailable(
            "the organization holds no founder".to_string(),
        ))
    }

    /// Seals an organization its founder created, with the command their
    /// device signed: the first entry of its membership log and the
    /// founder's word on their device.
    pub(crate) async fn seal(
        &self,
        organization: &OrgId,
        signed: SignedCommand,
    ) -> Result<Result<Reply, Refusal>, TeamHostError> {
        if !matches!(signed.command, Command::Seal { .. }) {
            return Err(TeamHostError::NotThe("seal"));
        }
        let client_id = signed.client_id.clone();
        let device = signed.attestation.device.clone();
        let sealed = self.run_signed(organization, signed).await?;
        if sealed.is_ok() {
            let by = self.signer(organization, device).await;
            self.audit(
                "seal",
                organization,
                Some(client_id),
                Some(by),
                (self.clock)(),
            );
        }
        Ok(sealed)
    }

    /// Freezes an organization hosted here, as the home owner asks (D0 6):
    /// from then on it is read-only, but for what its owners do about an
    /// incident. It takes only away, so it needs no key. One that is frozen
    /// already stays as it is; either way the home audit says it was asked.
    ///
    /// It never waits for a route: an incident is answered with the hub off
    /// or its home copied too. With no route nothing is hosted, so the kept
    /// store is opened for the freeze alone, and is frozen when it is hosted
    /// again (lead review of #1514).
    pub(crate) async fn freeze(&self, organization: &OrgId) -> Result<(), TeamHostError> {
        match self.route() {
            Some(_) => freeze_in(&self.store(organization).await?).await?,
            None => self.freeze_unhosted(organization).await?,
        }
        self.audit("freeze", organization, None, None, (self.clock)());
        Ok(())
    }

    /// Freezes an organization while nothing is hosted: its store is opened
    /// under no route of its own, frozen, and closed again. A route that came
    /// meanwhile found the store opened and held, and that one is frozen.
    async fn freeze_unhosted(&self, organization: &OrgId) -> Result<(), TeamHostError> {
        let _changing = self.changing.lock().await;
        if let Some(store) = self.open_store(organization)? {
            return freeze_in(&store).await;
        }
        let directory = self.directory(organization)?;
        let unrouted = Route {
            server_id: String::new(),
            relay: String::new(),
        };
        let ports = self.ports_for(organization, unrouted);
        let store = TeamStore::open(&directory, organization.clone(), ports)
            .await
            .map_err(|error| match error {
                StoreError::Missing => TeamHostError::Unfounded,
                error => TeamHostError::Unopened(error),
            })?;
        let frozen = freeze_in(&store).await;
        let closed = store.close().await.map_err(TeamHostError::Store);
        frozen.and(closed)
    }

    /// Opens again an organization this host froze, with the command an
    /// owner's device signed with them present (D0 6). It is carried as the
    /// seal is: the local socket brings it, and the rules decide it.
    pub(crate) async fn unfreeze(
        &self,
        organization: &OrgId,
        signed: SignedCommand,
    ) -> Result<Result<Reply, Refusal>, TeamHostError> {
        if !matches!(signed.command, Command::Unfreeze { .. }) {
            return Err(TeamHostError::NotThe("unfreeze"));
        }
        let client_id = signed.client_id.clone();
        let device = signed.attestation.device.clone();
        let unfrozen = self.run_signed(organization, signed).await?;
        if unfrozen.is_ok() {
            let by = self.signer(organization, device).await;
            self.audit(
                "unfreeze",
                organization,
                Some(client_id),
                Some(by),
                (self.clock)(),
            );
        }
        Ok(unfrozen)
    }

    /// Carries out a command a device signed, as that device's, or refuses
    /// it: every command a member sends comes this way.
    pub(crate) async fn run_signed(
        &self,
        organization: &OrgId,
        signed: SignedCommand,
    ) -> Result<Result<Reply, Refusal>, TeamHostError> {
        let store = self.store(organization).await?;
        let clock = Arc::clone(&self.clock);
        store
            .serve(move |host, ids| signed.serve(host, ids, clock()))
            .await
            .map_err(TeamHostError::Store)
    }

    /// Who a hello proves, decided in one transaction with its counting
    /// (D0 3.2, 3.3); `Ok(None)` when the host says nothing (3.4), and an
    /// error when it could not tell for a fault of its own. A key that is
    /// not on record is still checked, against a stand-in, so the time it
    /// takes does not tell an unknown device from a wrong signature, nor an
    /// organization hosted here from one that is not.
    pub(crate) async fn admit(
        &self,
        organization: &OrgId,
        credential: Credential,
        session: Session,
        joining: bool,
    ) -> Result<Option<Admitted>, TeamHostError> {
        let store = match self.store(organization).await {
            Ok(store) => store,
            Err(error) if !error.is_fault() => {
                std::hint::black_box(credential.opens(&session, &stand_in(), &HostKeys));
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let now_ms = (self.clock)();
        let admitted = store.serve(move |host, _| {
            let (admitted, changes) = match admission(host, &credential, &session, joining, now_ms)
            {
                Some((admitted, changes)) => (Some(admitted), changes),
                None => (None, Vec::new()),
            };
            Served {
                answer: Ok(admitted),
                changes,
                effects: Vec::new(),
            }
        });
        match admitted.await.map_err(TeamHostError::Store)? {
            Ok(admitted) => Ok(admitted),
            Err(refusal) => unreachable!("admission refuses nothing: {refusal:?}"),
        }
    }

    /// Counts a session that the holder of `invite`'s key opened, or says
    /// why the invite takes nobody in any more (D0 3.3).
    pub(crate) async fn open_invite(
        &self,
        organization: &OrgId,
        invite: InviteId,
    ) -> Result<Result<(), Refusal>, TeamHostError> {
        let store = self.store(organization).await?;
        let clock = Arc::clone(&self.clock);
        let counted = store.serve(move |host, _| match opened(host, &invite, clock()) {
            Ok(changes) => Served {
                answer: Ok(()),
                changes,
                effects: Vec::new(),
            },
            Err(refusal) => Served {
                answer: Err(refusal),
                changes: Vec::new(),
                effects: Vec::new(),
            },
        });
        counted.await.map_err(TeamHostError::Store)
    }

    /// How many organizations are kept here: each keeps a few places of the
    /// hub's for its members.
    pub(crate) fn hosted(&self) -> usize {
        self.home.kept().map_or(0, |kept| kept.len())
    }

    /// Decides one frame of a join, for whoever holds the key of `invite`.
    pub(crate) async fn join(
        &self,
        organization: &OrgId,
        invite: InviteId,
        frame: JoinerFrame,
    ) -> Result<Result<HostFrame, Refusal>, TeamHostError> {
        let store = self.store(organization).await?;
        let clock = Arc::clone(&self.clock);
        let joined = store.serve(move |host, ids| serve_join(host, ids, &invite, clock(), &frame));
        joined.await.map_err(TeamHostError::Store)
    }

    /// Every organization hosted here, with its state, after unsealed ones
    /// that waited too long are deleted.
    pub(crate) async fn list(&self) -> Result<Vec<Listed>, TeamHostError> {
        let _changing = self.changing.lock().await;
        if self.stores().is_none() {
            return Err(TeamHostError::Closed);
        }
        self.sweep().await;
        let kept = self.home.kept().map_err(TeamHostError::Storage)?;
        let mut listed = Vec::with_capacity(kept.len());
        for organization in kept {
            let (charter, state) = match self.store_held(&organization).await {
                Ok(store) => {
                    let seen = look(&store, |facts| {
                        let sealed = facts.head().seq > 0;
                        let frozen = facts.frozen().then(|| facts.freezes());
                        (facts.charter(), sealed, frozen)
                    });
                    match seen.await {
                        Ok((charter, _, Some(freeze))) => (charter, State::Frozen { freeze }),
                        Ok((charter, true, None)) => (charter, State::Active),
                        Ok((charter, false, None)) => (charter, State::Unsealed),
                        Err(error) => (None, State::Unavailable(error.to_string())),
                    }
                }
                Err(error) => (None, State::Unavailable(error.to_string())),
            };
            listed.push(Listed {
                organization,
                agent_questions: charter
                    .as_ref()
                    .is_some_and(|it| it.kind == OrganizationKind::AgentQuestions),
                name: charter.map(|it| it.name),
                state,
            });
        }
        Ok(listed)
    }

    /// Deletes an organization hosted here, store and all. It takes only
    /// away, so it needs no key.
    pub(crate) async fn delete(&self, organization: &OrgId) -> Result<(), TeamHostError> {
        let _changing = self.changing.lock().await;
        if self.stores().is_none() {
            return Err(TeamHostError::Closed);
        }
        self.remove(organization).await?;
        self.audit("delete", organization, None, None, (self.clock)());
        Ok(())
    }

    /// Closes an organization's store if it is open, and removes it. The
    /// caller holds `changing`.
    async fn remove(&self, organization: &OrgId) -> Result<(), TeamHostError> {
        let open = self
            .stores()
            .as_mut()
            .and_then(|stores| stores.remove(organization));
        if let Some(store) = open {
            store.close().await.map_err(TeamHostError::Store)?;
        }
        self.home
            .remove(organization)
            .map_err(|error| match self.home.directory_of(organization) {
                Err(NotKept::Missing) => TeamHostError::Unknown,
                _ => TeamHostError::Storage(error),
            })
    }

    /// Deletes every unsealed organization that waited longer than
    /// [`SEAL_WITHIN_MS`] since it was asked for, or whose asking was never
    /// recorded. The caller holds `changing`.
    async fn sweep(&self) {
        self.home.sweep_tombstones();
        let Ok(kept) = self.home.kept() else {
            return;
        };
        let now_ms = (self.clock)();
        for organization in kept {
            let Ok(directory) = self.home.directory_of(&organization) else {
                continue;
            };
            let waited_out = self
                .home
                .created(&directory)
                .is_none_or(|asked| now_ms.saturating_sub(asked.at_ms) > SEAL_WITHIN_MS);
            if !waited_out {
                continue;
            }
            // Only what is known to hold nobody goes: a store that opens with
            // an empty membership log, or a directory that holds no store.
            // One that does not open now, in use or newer or broken, stays.
            let unsealed = match self.store_held(&organization).await {
                Ok(store) => look(&store, |facts| facts.head().seq == 0).await.ok(),
                Err(TeamHostError::Unfounded) => Some(true),
                Err(_) => None,
            };
            if unsealed == Some(true) && self.remove(&organization).await.is_ok() {
                self.audit("expire", &organization, None, None, now_ms);
            }
        }
    }

    /// Who signed a command the rules carried out, for the home audit: the
    /// device its verified attestation names, and the principal that device
    /// is on record for.
    async fn signer(&self, organization: &OrgId, device: DeviceId) -> home::Signer {
        let principal = match self.store(organization).await {
            Ok(store) => {
                let of = device.clone();
                let principal = look(&store, move |facts| {
                    facts.device_record(&of).map(|record| record.principal)
                });
                principal.await.ok().flatten()
            }
            Err(_) => None,
        };
        home::Signer { device, principal }
    }

    /// Adds a row to the home audit. An operation that was carried out
    /// stays carried out if the row cannot be written; that is said.
    fn audit(
        &self,
        operation: &str,
        organization: &OrgId,
        client_id: Option<ClientId>,
        by: Option<home::Signer>,
        at_ms: i64,
    ) {
        let row = home::Audited {
            at_ms,
            operation: operation.to_string(),
            organization: organization.clone(),
            client_id,
            by,
        };
        if let Err(error) = self.home.audit(&row) {
            record_file_failed(OwnFile::TeamAudit, FileStep::Write, &error);
        }
    }

    /// How the core greets `who` now: `Ok` while it may go on, or why not
    /// (gone, turned away). Asked at the moment a session opens, not when
    /// its hello was admitted, which may have been a while before.
    pub(crate) async fn greet(
        &self,
        organization: &OrgId,
        who: Proven,
    ) -> Result<Result<(), Refusal>, TeamHostError> {
        let greeted = self.ask(organization, who, &[], Query::Hello).await?;
        Ok(greeted.map(drop))
    }

    /// One page of what `who` may see of `organization` since `cursor`,
    /// read in one snapshot with where it stands: a member removed by then
    /// is refused, and never shown what was logged after. Each page is a
    /// query of the watch's frame, which `requires` what it does.
    pub(crate) async fn watch_page(
        &self,
        organization: &OrgId,
        who: Proven,
        cursor: Option<Cursor>,
        requires: &[String],
    ) -> Result<Result<Watched, Refusal>, TeamHostError> {
        let limit = MAX_PAGE_ITEMS;
        let watch = Query::Watch { cursor, limit };
        let answer = self.ask(organization, who, requires, watch).await?;
        Ok(answer.map(|answer| match answer {
            Answer::Watched(watched) => watched,
            other => unreachable!("a watch is answered with what was watched: {other:?}"),
        }))
    }

    /// Answers one query in `organization`, or says why not. Whether its
    /// host offers what the query's frame `requires` (D0 9.2) is asked in
    /// the same transaction, as the core asks what the query relies on:
    /// once where the caller stands is settled.
    pub(crate) async fn ask(
        &self,
        organization: &OrgId,
        who: Proven,
        requires: &[String],
        query: Query,
    ) -> Result<Result<Answer, Refusal>, TeamHostError> {
        let requires = requires.to_vec();
        self.serve(organization, who, move |host, _, caller| {
            serve_framed_query(host, caller, &query, &requires)
        })
        .await
    }

    /// Serves one request on its organization's thread. Its time is read
    /// there, when its turn comes, so a request is decided at the time it is
    /// decided, however long it waited behind others.
    async fn serve<T: Send + 'static>(
        &self,
        organization: &OrgId,
        who: Proven,
        decide: impl FnOnce(&Host<'_>, &mut dyn IdSource, &Caller) -> Served<T> + Send + 'static,
    ) -> Result<Result<T, Refusal>, TeamHostError> {
        let store = self.store(organization).await?;
        let clock = Arc::clone(&self.clock);
        store
            .serve(move |host, ids| decide(host, ids, &who.at(clock())))
            .await
            .map_err(TeamHostError::Store)
    }

    /// The open store of `organization`, opened now if it is kept here and
    /// was not open yet. The caller holds `changing`.
    async fn store_held(&self, organization: &OrgId) -> Result<TeamStore, TeamHostError> {
        match self.open_store(organization)? {
            Some(store) => Ok(store),
            None => self.open_kept(organization).await,
        }
    }

    /// The open store of `organization`, opened now if it is kept here and
    /// was not open yet.
    async fn store(&self, organization: &OrgId) -> Result<TeamStore, TeamHostError> {
        if let Some(store) = self.open_store(organization)? {
            return Ok(store);
        }
        let _changing = self.changing.lock().await;
        // Another request may have opened it, or the host closed, while
        // this one waited.
        if let Some(store) = self.open_store(organization)? {
            return Ok(store);
        }
        self.open_kept(organization).await
    }

    fn open_store(&self, organization: &OrgId) -> Result<Option<TeamStore>, TeamHostError> {
        let stores = self.stores();
        let stores = stores.as_ref().ok_or(TeamHostError::Closed)?;
        Ok(stores.get(organization).cloned())
    }

    /// The directory an organization kept here is in.
    fn directory(&self, organization: &OrgId) -> Result<PathBuf, TeamHostError> {
        self.home
            .directory_of(organization)
            .map_err(|not_kept| match not_kept {
                NotKept::Missing => TeamHostError::Unknown,
                NotKept::Refused(why) => TeamHostError::Unavailable(why),
            })
    }

    /// Opens an organization kept here and holds it. The caller holds
    /// `changing`.
    async fn open_kept(&self, organization: &OrgId) -> Result<TeamStore, TeamHostError> {
        let directory = self.directory(organization)?;
        let route = self.route().ok_or(TeamHostError::NoRoute)?;
        let ports = self.ports_for(organization, route);
        let store = TeamStore::open(&directory, organization.clone(), ports)
            .await
            .map_err(|error| match error {
                StoreError::Missing => TeamHostError::Unfounded,
                error => TeamHostError::Unopened(error),
            })?;
        self.hold(organization, store.clone());
        Ok(store)
    }

    /// Keeps a store that was just opened. The caller holds `changing`, and
    /// only `close`, which takes it too, ends hosting.
    fn hold(&self, organization: &OrgId, store: TeamStore) {
        if let Some(stores) = self.stores().as_mut() {
            stores.insert(organization.clone(), store);
        }
    }

    /// Lets go of every organization, once each finished what it was asked
    /// before. Nothing is served, opened or made afterwards.
    pub(crate) async fn close(&self) {
        let _changing = self.changing.lock().await;
        let stores = self.stores().take().unwrap_or_default();
        close_each(stores).await;
    }

    fn stores(&self) -> MutexGuard<'_, Option<BTreeMap<OrgId, TeamStore>>> {
        // Each change under the lock is one whole step, so a panic leaves
        // nothing half done.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Lets go of each store, once it finished what it was asked before.
async fn close_each(stores: BTreeMap<OrgId, TeamStore>) {
    for store in stores.into_values() {
        if let Err(error) = store.close().await {
            record_team_failed(TeamStep::Close, &TeamHostError::Store(error));
        }
    }
}

/// Reads an organization as it is, through the rules' own lookups.
async fn look<T: Send + 'static>(
    store: &TeamStore,
    read: impl FnOnce(&dyn HostFacts) -> T + Send + 'static,
) -> Result<T, TeamHostError> {
    let seen = store.serve(move |host, _| Served {
        answer: Ok(read(host.facts)),
        changes: Vec::new(),
        effects: Vec::new(),
    });
    match seen.await.map_err(TeamHostError::Store)? {
        Ok(seen) => Ok(seen),
        Err(refusal) => Err(TeamHostError::Unavailable(format!("{refusal:?}"))),
    }
}

/// Who a hello proved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Admitted {
    /// A member's device, and how often its key said hello, this one
    /// included.
    Device {
        principal: PrincipalId,
        device: DeviceId,
        uses: u64,
        /// Whose places its connection takes.
        class: DeviceClass,
    },
    /// Whoever holds an invite's key, which may ask to join and nothing
    /// else. A spent or expired invite is told so: its key was proved.
    Invite {
        invite: InviteId,
        /// Whether the session asks to join, the one kind an invite opens.
        joining: bool,
    },
}

/// Whose places a device's connection takes (H4, #1469): a member's, those
/// of someone who only waits or was turned away, or those of someone who is
/// gone. Whoever holds a link gets as far as waiting alone, so a waiting
/// device never takes a member's place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeviceClass {
    Member,
    Waiting,
    Removed,
}

/// What a hello proves in an organization as it is, and what proving it
/// changes. `None` is the host's silence.
fn admission(
    host: &Host<'_>,
    credential: &Credential,
    session: &Session,
    joining: bool,
    now_ms: i64,
) -> Option<(Admitted, Vec<Change>)> {
    // An organization nobody sealed serves nothing (D0 3.4, 6).
    let sealed = host.facts.head().seq > 0;
    match &credential.opener {
        Opener::Device(device) => {
            let record = host.facts.device_record(device);
            let key = record.as_ref().map_or_else(stand_in, |record| record.key);
            let proved = credential.opens(session, &key, host.keys);
            let record = record.filter(|_| proved && sealed)?;
            // The key was used, whatever the host says next (D0 3.2).
            let Greeted { mut changes, uses } = greeted(host, device).ok()?;
            // Then the host greets the device as the core greets it: a
            // member who is gone is told so with the proof, and someone the
            // owner turned away is told that. What it is told also says
            // whose places its connection takes.
            let caller = Caller {
                principal: record.principal.clone(),
                device: Some(record.id.clone()),
                home: None,
                acting: None,
                context: Context {
                    now_ms,
                    attested: Attested::No,
                },
            };
            let greeting = serve_query(host, &caller, &Query::Hello);
            changes.extend(greeting.changes);
            let class = match &greeting.answer {
                Ok(Answer::Hello(hello)) if hello.you.standing == Standing::Active => {
                    DeviceClass::Member
                }
                Err(Refusal::Revoked { .. }) => DeviceClass::Removed,
                // Waiting, turned away, or anything else: no member's place.
                _ => DeviceClass::Waiting,
            };
            // Where it stands is judged again by each call it makes: the
            // greeting here says only whose places it takes.
            let admitted = Admitted::Device {
                principal: record.principal,
                device: record.id,
                uses,
                class,
            };
            Some((admitted, changes))
        }
        Opener::Invite(invite) => {
            let record = host.facts.invite(invite);
            let key = record
                .as_ref()
                .map_or_else(stand_in, |record| record.statement.statement.key);
            let proved = credential.opens(session, &key, host.keys);
            record.filter(|_| proved && sealed)?;
            // Its hello is counted when the session opens, which the hub
            // asks only once the caller has a place: a join told `busy`
            // spends none of the invite's ten (lead ruling on places). One
            // that asks for anything but a join is counted too, and refused.
            let admitted = Admitted::Invite {
                invite: invite.clone(),
                joining,
            };
            Some((admitted, Vec::new()))
        }
    }
}

/// Freezes the organization `store` holds, as its host does by itself.
async fn freeze_in(store: &TeamStore) -> Result<(), TeamHostError> {
    let frozen = store.serve(|host, _| Served {
        answer: Ok(()),
        changes: freeze(host),
        effects: Vec::new(),
    });
    match frozen.await.map_err(TeamHostError::Store)? {
        Ok(()) => Ok(()),
        Err(refusal) => Err(TeamHostError::Unavailable(format!("{refusal:?}"))),
    }
}
