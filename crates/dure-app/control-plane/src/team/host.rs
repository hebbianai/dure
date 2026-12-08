//! The organizations this backend hosts, each open in its store, and the one
//! way a request reaches one.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use dure_team::host::{
    Answer, Caller, Command, Host, IdSource, Query, Refusal, Reply, Served, serve_command,
    serve_query,
};
use dure_team::id::{DeviceId, OrgId, PrincipalId};
use dure_team::policy::Context;
use dure_team::principal::OrganizationFacts;
use dure_team_sqlite::{Ports, StoreError, TeamStore};

use super::home::{Kept, TeamHome};
use super::ports::{Clock, RandomIds};
use crate::ControlPlaneError;
use crate::phone_hub::HostLock;

/// Every organization kept in a home, open for as long as this backend
/// holds the phone hub's host lock.
pub(crate) struct TeamHost {
    home: TeamHome,
    clock: Clock,
    hosted: Mutex<BTreeMap<OrgId, Hosted>>,
}

/// An organization as this host has it.
enum Hosted {
    Open(TeamStore),
    /// It is kept here, and could not be opened. Nothing of it is served.
    Unavailable(String),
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
    fn at(self, now_ms: i64) -> Caller {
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
    Store(StoreError),
    Storage(ControlPlaneError),
}

impl fmt::Display for TeamHostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => formatter.write_str("no such organization is hosted here"),
            Self::Unavailable(why) => write!(formatter, "the organization cannot be opened: {why}"),
            Self::Store(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TeamHostError {}

impl TeamHost {
    /// Opens every organization kept in `home`. One that cannot be opened is
    /// kept as unavailable, with why, and the others are served.
    pub(crate) async fn open(home: TeamHome, _lock: &HostLock, clock: Clock) -> Self {
        let mut hosted = BTreeMap::new();
        match home.kept() {
            Ok(kept) => {
                for Kept {
                    organization,
                    directory,
                } in kept
                {
                    let opened = match directory {
                        Ok(directory) => TeamStore::open(&directory, organization.clone(), ports())
                            .await
                            .map_err(|error| error.to_string()),
                        Err(why) => Err(why),
                    };
                    let state = opened.map_or_else(
                        |why| {
                            eprintln!(
                                "[team-host] Could not open organization {organization}: {why}"
                            );
                            Hosted::Unavailable(why)
                        },
                        Hosted::Open,
                    );
                    hosted.insert(organization, state);
                }
            }
            Err(error) => eprintln!("[team-host] Could not read the team home: {error}"),
        }
        Self {
            home,
            clock,
            hosted: Mutex::new(hosted),
        }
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
        let organization = RandomIds::organization().map_err(|error| {
            TeamHostError::Storage(ControlPlaneError::Message(format!(
                "random generation failed: {error}"
            )))
        })?;
        let directory = self
            .home
            .make(&organization)
            .map_err(TeamHostError::Storage)?;
        let store = match TeamStore::create(&directory, organization.clone(), facts, ports()).await
        {
            Ok(store) => store,
            Err(error) => {
                // The directory was made for this organization a moment ago
                // and nothing has it open, so nothing is lost with it.
                let _ = std::fs::remove_dir_all(&directory);
                return Err(TeamHostError::Store(error));
            }
        };
        self.hosted()
            .insert(organization.clone(), Hosted::Open(store));
        Ok(organization)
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
        let store = match self.hosted().get(organization) {
            Some(Hosted::Open(store)) => store.clone(),
            Some(Hosted::Unavailable(why)) => {
                return Err(TeamHostError::Unavailable(why.clone()));
            }
            None => return Err(TeamHostError::Unknown),
        };
        let clock = Arc::clone(&self.clock);
        store
            .serve(move |host, ids| decide(host, ids, &who.at(clock())))
            .await
            .map_err(TeamHostError::Store)
    }

    /// Lets go of every organization, once each finished what it was asked
    /// before. Whatever is asked afterwards is not served.
    pub(crate) async fn close(&self) {
        let hosted = std::mem::take(&mut *self.hosted());
        for (organization, hosted) in hosted {
            if let Hosted::Open(store) = hosted
                && let Err(error) = store.close().await
            {
                eprintln!("[team-host] Could not close organization {organization}: {error}");
            }
        }
    }

    fn hosted(&self) -> std::sync::MutexGuard<'_, BTreeMap<OrgId, Hosted>> {
        // Nothing is left half-written while the lock is held.
        self.hosted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What each store is given. Its watchers come with the team gate.
fn ports() -> Ports {
    Ports {
        ids: Box::new(RandomIds),
        stored: Box::new(|_| {}),
    }
}
