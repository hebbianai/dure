//! The organizations this backend hosts, each open in its store, and the one
//! way a request reaches one.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dure_team::host::{
    Answer, Caller, Command, Host, IdSource, Query, Refusal, Reply, Served, serve_command,
    serve_query,
};
use dure_team::id::{DeviceId, OrgId, PrincipalId};
use dure_team::policy::Context;
use dure_team::principal::OrganizationFacts;
use dure_team_sqlite::{Ports, StoreError, TeamStore};

use super::home::{NotKept, TeamHome};
use super::ports::{Clock, RandomIds};
use crate::ControlPlaneError;
use crate::phone_hub::HostLock;

/// The organizations kept in a home, open while this backend holds the
/// phone hub's host lock.
///
/// Each is opened when hosting begins. One that could not be opened then,
/// or that was made after, is opened when it is next asked for, so a file
/// another backend had not yet let go of, or a directory read that failed,
/// costs one try and not the organization. Once closed, nothing is opened
/// again.
pub(crate) struct TeamHost {
    home: TeamHome,
    clock: Clock,
    /// What is open, or `None` once closed. Read for every request.
    open: Mutex<Option<BTreeMap<OrgId, TeamStore>>>,
    /// Held by whatever changes what is open: opening, making and closing
    /// happen one at a time, so a store is never opened twice or left open
    /// after the close.
    changing: tokio::sync::Mutex<()>,
}

/// Who sends a request, as the transport proved them: the principal and the
/// device it signed in as, and whether the device signed this request. When
/// it is sent is the host's to say.
#[derive(Clone, Debug)]
pub(crate) struct Proven {
    pub(crate) principal: PrincipalId,
    pub(crate) device: Option<DeviceId>,
    pub(crate) attested: bool,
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
                attested: self.attested,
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
    /// This host has stopped hosting.
    Closed,
    Store(StoreError),
    Storage(ControlPlaneError),
}

impl fmt::Display for TeamHostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => formatter.write_str("no such organization is hosted here"),
            Self::Unavailable(why) => write!(formatter, "the organization cannot be opened: {why}"),
            Self::Closed => formatter.write_str("this backend no longer hosts organizations"),
            Self::Store(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TeamHostError {}

impl TeamHost {
    /// Opens every organization kept in `home`. One that cannot be opened
    /// is said why, and the others are served.
    pub(crate) async fn open(home: TeamHome, _lock: &HostLock, clock: Clock) -> Self {
        let host = Self {
            home,
            clock,
            open: Mutex::new(Some(BTreeMap::new())),
            changing: tokio::sync::Mutex::new(()),
        };
        match host.home.kept() {
            Ok(kept) => {
                let _changing = host.changing.lock().await;
                for organization in kept {
                    if let Err(error) = host.open_kept(&organization).await {
                        eprintln!(
                            "[team-host] Could not open organization {organization}: {error}"
                        );
                    }
                }
            }
            Err(error) => eprintln!("[team-host] Could not read the team home: {error}"),
        }
        host
    }

    /// Stores a new organization, always under a new id, and hosts it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the host operations create organizations (#1433 PR 2)"
        )
    )]
    pub(crate) async fn create(&self, facts: OrganizationFacts) -> Result<OrgId, TeamHostError> {
        let _changing = self.changing.lock().await;
        if self.stores().is_none() {
            return Err(TeamHostError::Closed);
        }
        let organization = RandomIds::organization().map_err(|error| {
            TeamHostError::Storage(ControlPlaneError::Message(format!(
                "random generation failed: {error}"
            )))
        })?;
        let directory = self
            .home
            .make(&organization)
            .map_err(TeamHostError::Storage)?;
        match TeamStore::create(&directory, organization.clone(), facts, ports()).await {
            Ok(store) => {
                self.hold(&organization, store);
                Ok(organization)
            }
            Err(error) => {
                // The directory was made for this organization a moment ago
                // and nothing has it open, so nothing is lost with it.
                let _ = std::fs::remove_dir_all(&directory);
                Err(TeamHostError::Store(error))
            }
        }
    }

    /// Carries out one command in `organization`, or says why not.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the team gate serves commands (#1433 PR 3)")
    )]
    pub(crate) async fn run(
        &self,
        organization: &OrgId,
        who: Proven,
        command: Command,
    ) -> Result<Result<Reply, Refusal>, TeamHostError> {
        self.serve(organization, who, move |host, ids, caller| {
            serve_command(host, ids, caller, &command)
        })
        .await
    }

    /// Answers one query in `organization`, or says why not.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the team gate serves queries (#1433 PR 3)")
    )]
    pub(crate) async fn ask(
        &self,
        organization: &OrgId,
        who: Proven,
        query: Query,
    ) -> Result<Result<Answer, Refusal>, TeamHostError> {
        self.serve(organization, who, move |host, _, caller| {
            serve_query(host, caller, &query)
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

    /// Opens an organization kept here and holds it. The caller holds
    /// `changing`.
    async fn open_kept(&self, organization: &OrgId) -> Result<TeamStore, TeamHostError> {
        let directory =
            self.home
                .directory_of(organization)
                .map_err(|not_kept| match not_kept {
                    NotKept::Missing => TeamHostError::Unknown,
                    NotKept::Refused(why) => TeamHostError::Unavailable(why),
                })?;
        let store = TeamStore::open(&directory, organization.clone(), ports())
            .await
            .map_err(|error| TeamHostError::Unavailable(error.to_string()))?;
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
        for (organization, store) in stores {
            if let Err(error) = store.close().await {
                eprintln!("[team-host] Could not close organization {organization}: {error}");
            }
        }
    }

    fn stores(&self) -> MutexGuard<'_, Option<BTreeMap<OrgId, TeamStore>>> {
        // Each change under the lock is one whole step, so a panic leaves
        // nothing half done.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What each store is given. Its watchers come with the team gate.
fn ports() -> Ports {
    Ports {
        ids: Box::new(RandomIds),
        stored: Box::new(|_| {}),
    }
}
