//! The handle others hold, and the one thread that has the file.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::thread;

use dure_team::host::{
    Answer, Caller, Change, Command, Host, IdSource, Query, Refusal, Reply, Served, serve_command,
    serve_query,
};
use dure_team::id::OrgId;
use dure_team::policy::Policy;
use dure_team::principal::OrganizationFacts;
use rusqlite::Connection;
use tokio::sync::{mpsc, oneshot};

use crate::apply::apply;
use crate::disk::Floors;
use crate::error::StoreError;
use crate::facts::Facts;
use crate::file;

/// How many requests wait for the thread before whoever sends another has
/// to wait to send it.
const WAITING: usize = 64;

/// What the store needs of whoever runs the organization.
pub struct Ports {
    /// Where new records get their ids. They are random: a source that
    /// counts would give an id again once the file is opened anew, or a copy
    /// of it is put back.
    pub ids: Box<dyn IdSource + Send>,
    /// Told what a request stored, once it is stored and before it is
    /// answered: to wake whoever watches what was logged, and to send the
    /// alerts, which are kept nowhere. It is told whether or not anybody
    /// still waits for the answer. It is called on the store's thread, so it
    /// passes on what it is told and waits for nothing.
    pub stored: Box<dyn FnMut(Vec<Change>) + Send>,
}

/// One organization, open. Every clone is the same one.
///
/// Requests are served one after another, each in one transaction: the
/// rules read the organization as it is, and what they decide is stored
/// whole or not at all. A request that was begun is finished, even when
/// nobody waits for its answer any more. One nobody waits for when its turn
/// comes is passed over.
#[derive(Clone, Debug)]
pub struct TeamStore {
    work: mpsc::Sender<Work>,
}

enum Work {
    Serve(Box<dyn FnOnce(&mut Organization) + Send>),
    Close(oneshot::Sender<Result<(), StoreError>>),
}

impl TeamStore {
    /// Stores a new organization in `directory`, which exists and holds
    /// none yet.
    pub async fn create(
        directory: &Path,
        organization: OrgId,
        facts: OrganizationFacts,
        ports: Ports,
    ) -> Result<Self, StoreError> {
        let directory = directory.to_path_buf();
        Self::start(move || {
            let connection = file::create(&directory, &organization, &facts)?;
            Ok(Organization::new(
                connection,
                organization,
                directory,
                ports,
            ))
        })
        .await
    }

    /// Opens `organization`, stored in `directory` before.
    pub async fn open(
        directory: &Path,
        organization: OrgId,
        ports: Ports,
    ) -> Result<Self, StoreError> {
        let directory = directory.to_path_buf();
        Self::start(move || {
            let connection = file::open(&directory, &organization)?;
            Ok(Organization::new(
                connection,
                organization,
                directory,
                ports,
            ))
        })
        .await
    }

    async fn start(
        open: impl FnOnce() -> Result<Organization, StoreError> + Send + 'static,
    ) -> Result<Self, StoreError> {
        let (work, waiting) = mpsc::channel(WAITING);
        let (started, start) = oneshot::channel();
        thread::Builder::new()
            .name("team-store".to_string())
            .spawn(move || match open() {
                Ok(organization) => {
                    let _ = started.send(Ok(()));
                    organization.work_through(waiting);
                }
                Err(error) => {
                    let _ = started.send(Err(error));
                }
            })?;
        start.await.map_err(|_| StoreError::Failed)??;
        Ok(Self { work })
    }

    /// Carries out one command, or says why not.
    pub async fn run(
        &self,
        caller: Caller,
        command: Command,
    ) -> Result<Result<Reply, Refusal>, StoreError> {
        self.serve(move |host, ids| serve_command(host, ids, &caller, &command))
            .await
    }

    /// Answers one query, or says why not.
    pub async fn ask(
        &self,
        caller: Caller,
        query: Query,
    ) -> Result<Result<Answer, Refusal>, StoreError> {
        self.serve(move |host, _| serve_query(host, &caller, &query))
            .await
    }

    /// Serves anything the rules decide from one organization as it is:
    /// reads it, stores the changes, and then answers.
    pub async fn serve<T, D>(&self, decide: D) -> Result<Result<T, Refusal>, StoreError>
    where
        T: Send + 'static,
        D: FnOnce(&Host<'_>, &mut dyn IdSource) -> Served<T> + Send + 'static,
    {
        let (answered, answer) = oneshot::channel();
        let serve = move |organization: &mut Organization| {
            if !answered.is_closed() {
                let _ = answered.send(organization.serve(decide));
            }
        };
        self.send(Work::Serve(Box::new(serve))).await?;
        self.receive(answer).await
    }

    /// Finishes what was asked before, and lets go of the file. Every other
    /// handle finds the store closed.
    pub async fn close(self) -> Result<(), StoreError> {
        let (closed, close) = oneshot::channel();
        self.send(Work::Close(closed)).await?;
        self.receive(close).await
    }

    async fn send(&self, work: Work) -> Result<(), StoreError> {
        self.work.send(work).await.map_err(|_| StoreError::Closed)
    }

    /// An answer that is lost was lost with the thread, or with the one
    /// request it was for.
    async fn receive<T>(
        &self,
        answer: oneshot::Receiver<Result<T, StoreError>>,
    ) -> Result<T, StoreError> {
        answer.await.unwrap_or_else(|_| {
            Err(if self.work.is_closed() {
                StoreError::Closed
            } else {
                StoreError::Failed
            })
        })
    }

    /// Does something to the organization on its own thread, past the
    /// rules.
    #[cfg(test)]
    pub(crate) async fn with<T: Send + 'static>(
        &self,
        act: impl FnOnce(&mut Organization) -> T + Send + 'static,
    ) -> T {
        let (done, outcome) = oneshot::channel();
        let act = move |organization: &mut Organization| {
            let _ = done.send(act(organization));
        };
        let _ = self.send(Work::Serve(Box::new(act))).await;
        outcome.await.expect("the store is open")
    }
}

/// What the thread holds.
pub(crate) struct Organization {
    pub(crate) connection: Connection,
    id: OrgId,
    directory: PathBuf,
    policy: Policy,
    ports: Ports,
    pub(crate) floors: Floors,
}

impl Organization {
    fn new(connection: Connection, id: OrgId, directory: PathBuf, ports: Ports) -> Self {
        Self {
            connection,
            id,
            directory,
            policy: Policy::v1(),
            ports,
            floors: Floors::default(),
        }
    }

    /// Serves what waits until the store is closed, or nobody holds it.
    fn work_through(mut self, mut waiting: mpsc::Receiver<Work>) {
        while let Some(work) = waiting.blocking_recv() {
            match work {
                // A request that panics takes its own transaction with it,
                // and leaves the organization open for everyone else. Its
                // answer is gone, which tells whoever waits for it.
                Work::Serve(serve) => {
                    let _ = catch_unwind(AssertUnwindSafe(|| serve(&mut self)));
                }
                Work::Close(closed) => {
                    let done = self.connection.close().map_err(|(_, error)| error.into());
                    let _ = closed.send(done);
                    return;
                }
            }
        }
    }

    fn serve<T>(
        &mut self,
        decide: impl FnOnce(&Host<'_>, &mut dyn IdSource) -> Served<T>,
    ) -> Result<Result<T, Refusal>, StoreError> {
        let transaction = self.connection.transaction()?;
        let facts = Facts::new(&transaction, &self.id, &self.directory, self.floors);
        let host = Host {
            policy: &self.policy,
            facts: &facts,
            organization: &self.id,
        };
        let Served { answer, changes } = decide(&host, self.ports.ids.as_mut());
        facts.finish()?;
        apply(&transaction, &self.id, &changes)?;
        transaction.commit()?;
        if changes.iter().any(takes_text_away) {
            // It is deleted whether or not this works. If it does not, the
            // text goes with the next request that takes some away, or when
            // SQLite next does the same by itself.
            let _ = file::forget(&self.connection);
        }
        if !changes.is_empty() {
            // It is stored. A fault of whoever is told of it is not this
            // request's.
            let tell = || (self.ports.stored)(changes);
            let _ = catch_unwind(AssertUnwindSafe(tell));
        }
        Ok(answer)
    }
}

/// Whether it leaves text behind that nobody is to read any more.
fn takes_text_away(change: &Change) -> bool {
    matches!(
        change,
        Change::DeleteMessage { .. } | Change::EditMessage { .. }
    )
}
