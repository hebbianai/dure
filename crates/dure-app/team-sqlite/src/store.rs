//! The handle others hold, and the one thread that has the file.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::thread;

use dure_team::home::HomeChange;
use dure_team::host::{
    Answer, Caller, Change, Command, Cursors, Effect, Host, IdSource, Query, Refusal, Reply, Route,
    Served, serve_command, serve_query, swept,
};
use dure_team::id::{AttachmentId, KeystoreClass, OrgId, ResourceId};
use dure_team::identity::IdentityKeys;
use dure_team::policy::Policy;
use dure_team::principal::OrganizationFacts;
use dure_team::retention::MAX_FILES_DROPPED_AT_ONCE;
use rusqlite::Connection;
use tokio::sync::{mpsc, oneshot};

use crate::apply::apply;
use crate::disk::Floors;
use crate::error::StoreError;
use crate::facts::Facts;
use crate::file;
use crate::home::{self, HomeRecords};
use crate::id::RandomIds;
use crate::row;
use crate::statement as sql;
use crate::upload::{self, Incoming, Staged};

/// How many requests wait for the thread before whoever sends another has
/// to wait to send it.
const WAITING: usize = 64;

/// What the store needs of whoever runs the organization.
pub struct Ports {
    /// Told what a request stored and what is to be done about it, once it
    /// is stored and before it is answered: to wake whoever watches what was
    /// logged, to send the alerts, which are kept nowhere, and to close the
    /// connections of whoever was taken out. It is told whether or not
    /// anybody still waits for the answer. It is called on the store's
    /// thread, so it passes on what it is told and waits for nothing.
    pub stored: Box<dyn FnMut(Stored) + Send>,
    /// What checks the signatures people send. A host signs nothing.
    pub keys: Box<dyn IdentityKeys + Send>,
    /// What makes and reads the cursors of whoever watches.
    pub cursors: Box<dyn Cursors + Send>,
    /// How the host is reached, as its members are told.
    pub route: Route,
    /// What the host does for them.
    pub features: &'static [&'static str],
    /// Whether a device that keeps its keys in a plain file, in a disposable
    /// test root, counts as one the system binds its keys to (D0 section 7,
    /// ruling 12). Only a host started for such a test says so, and only a
    /// development build of this store listens.
    pub test_keys: bool,
}

impl Ports {
    /// The rules this host decides by.
    fn policy(&self) -> Policy {
        let policy = Policy::v1();
        if !(cfg!(debug_assertions) && self.test_keys) {
            return policy;
        }
        policy
            .with_bound_keystore(KeystoreClass::FILE)
            .expect("the contract's classes are names")
    }
}

/// What one request stored, and what is to be done now that it is.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stored {
    pub changes: Vec<Change>,
    pub effects: Vec<Effect>,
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
    /// Its folder, where the bytes of its files come in.
    directory: PathBuf,
}

/// The local times recorded on a password card. Never sent to team members.
pub struct UsedSecret {
    pub seq: u64,
    pub given_at_ms: i64,
    pub used_at_ms: i64,
}

/// This computer's private record. Never part of a shared Message.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretOffer {
    pub label: String,
    pub source: String,
    pub phone_name: Option<String>,
    pub command: Option<String>,
    pub used_at_ms: Option<i64>,
    #[serde(default)]
    pub uses: Vec<SecretUse>,
    #[serde(default)]
    pub earlier: u64,
    #[serde(skip)]
    pub wait: Option<SecretWait>,
}

const KEPT_USES: i64 = 32;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretUse {
    pub at_ms: i64,
    pub command: String,
}

/// What became of a given card's value.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretEnd {
    Used,
    TakenBack,
    TimeUp,
    Stopped,
}

impl SecretEnd {
    pub fn name(self) -> &'static str {
        match self {
            Self::Used => "used",
            Self::TakenBack => "taken_back",
            Self::TimeUp => "time_up",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretWait {
    pub deadline_ms: i64,
    pub end: Option<SecretEnd>,
    pub ended_at_ms: Option<i64>,
}

pub struct SecretNotice {
    pub conversation: ResourceId,
    pub seq: u64,
    pub agent: String,
}

enum Work {
    Serve(Box<dyn FnOnce(&mut Organization) + Send>),
    Close(oneshot::Sender<Result<(), StoreError>>),
}

impl TeamStore {
    /// Stores a new organization in `directory`, which exists and holds
    /// none yet, with no more than what the policy needs to know of it.
    pub async fn create(
        directory: &Path,
        organization: OrgId,
        facts: OrganizationFacts,
        ports: Ports,
    ) -> Result<Self, StoreError> {
        let directory = directory.to_path_buf();
        let made = Self::start(directory.clone(), move || {
            let first = file::organization(&organization, &facts);
            let made = file::create(&directory, first)?;
            Ok(made.map(|(connection, ())| {
                (
                    Organization::new(connection, organization, directory, ports),
                    (),
                )
            }))
        })
        .await?;
        let Ok((store, ())) = made;
        Ok(store)
    }

    /// Stores a new organization in `directory`, which exists and holds
    /// none yet, as `decide` founds it: what it decides is in the file from
    /// the start, written with its tables in one step. When it refuses,
    /// nothing is kept and the file holds nothing.
    pub async fn found<T, D>(
        directory: &Path,
        organization: OrgId,
        ports: Ports,
        decide: D,
    ) -> Result<Result<(Self, T), Refusal>, StoreError>
    where
        T: Send + 'static,
        D: FnOnce(&Host<'_>, &mut dyn IdSource) -> Served<T> + Send + 'static,
    {
        let directory = directory.to_path_buf();
        Self::start(directory.clone(), move || {
            let policy = ports.policy();
            let first = |connection: &Connection| {
                let facts = Facts::new(connection, &organization, &directory, Floors::default());
                let host = Host {
                    policy: &policy,
                    facts: &facts,
                    organization: &organization,
                    keys: ports.keys.as_ref(),
                    cursors: ports.cursors.as_ref(),
                    route: &ports.route,
                    features: ports.features,
                };
                let Served {
                    answer,
                    changes,
                    effects,
                } = decide(&host, &mut RandomIds);
                facts.finish()?;
                Ok(match answer {
                    Ok(made) => {
                        // A new organization has no file whose bytes could go.
                        apply(connection, &organization, &changes)?;
                        upload::place(&directory, &changes, None)?;
                        Ok((made, Stored { changes, effects }))
                    }
                    Err(refusal) => Err(refusal),
                })
            };
            let made = file::create(&directory, first)?;
            Ok(made.map(|(connection, (made, stored))| {
                let mut organization =
                    Organization::new(connection, organization, directory, ports);
                organization.tell(stored);
                (organization, made)
            }))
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
        let opened = Self::start(directory.clone(), move || {
            let connection = file::open(&directory, &organization)?;
            upload::tidy(&connection, &directory)?;
            let organization = Organization::new(connection, organization, directory, ports);
            Ok(Ok::<_, std::convert::Infallible>((organization, ())))
        })
        .await?;
        let Ok((store, ())) = opened;
        Ok(store)
    }

    /// Starts the thread that holds the organization `open` gives, unless
    /// it gives none: then the thread ends, and what was said instead is
    /// answered.
    async fn start<T: Send + 'static, No: Send + 'static>(
        directory: PathBuf,
        open: impl FnOnce() -> Result<Result<(Organization, T), No>, StoreError> + Send + 'static,
    ) -> Result<Result<(Self, T), No>, StoreError> {
        let (work, waiting) = mpsc::channel(WAITING);
        let (started, start) = oneshot::channel();
        thread::Builder::new()
            .name("team-store".to_string())
            .spawn(move || match open() {
                Ok(Ok((organization, made))) => {
                    let _ = started.send(Ok(Ok(made)));
                    organization.work_through(waiting);
                }
                Ok(Err(no)) => {
                    let _ = started.send(Ok(Err(no)));
                }
                Err(error) => {
                    let _ = started.send(Err(error));
                }
            })?;
        let started = start.await.map_err(|_| StoreError::Failed)??;
        Ok(started.map(|made| (Self { work, directory }, made)))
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

    /// Serves what this backend decides as the home of the agents in the
    /// organization it hosts (#2651) together with what the host's rules
    /// decide: the home's records and the host's are stored in one
    /// transaction, or neither is. A delivery held at the home is so on disk
    /// before the host hears that it is.
    ///
    /// What the home decided goes with an answer the host gave, never with
    /// a refusal: the home holds nothing its host did not hear of.
    pub async fn serve_home<T, D>(&self, decide: D) -> Result<Result<T, Refusal>, StoreError>
    where
        T: Send + 'static,
        D: FnOnce(&Host<'_>, &HomeRecords<'_>, &mut dyn IdSource) -> (Served<T>, Vec<HomeChange>)
            + Send
            + 'static,
    {
        let (answered, answer) = oneshot::channel();
        let serve = move |organization: &mut Organization| {
            if !answered.is_closed() {
                let _ = answered.send(organization.serve_home(decide, None));
            }
        };
        self.send(Work::Serve(Box::new(serve))).await?;
        self.receive(answer).await
    }

    /// Bytes coming in for a file someone uploads (#2651). They are kept
    /// only by the request they are given to ([`Self::serve_home_keeping`]),
    /// and removed otherwise.
    pub fn incoming(&self) -> Result<Incoming, StoreError> {
        Incoming::begin(&self.directory)
    }

    /// The delivery records of one displayed page, including deliveries
    /// already handed to an inbox. This is a local read for the backend
    /// hosting the organization, after it has authorized the message page.
    pub async fn message_deliveries(
        &self,
        conversation: ResourceId,
        seqs: Vec<u64>,
    ) -> Result<Vec<dure_team::conversation::Delivery>, StoreError> {
        if seqs.len() > 200 {
            return Err(StoreError::Conflict(
                "a delivery read is limited to one message page",
            ));
        }
        self.on_connection(move |connection| {
            crate::agent::message_deliveries(connection, &conversation, &seqs)
        })
        .await
    }

    /// The newest message of one author in an authorized conversation.
    /// The existing conversation/sequence index walks backwards to it.
    pub async fn last_message_by(
        &self,
        conversation: ResourceId,
        author: dure_team::id::PrincipalId,
    ) -> Result<Option<dure_team::conversation::Message>, StoreError> {
        self.on_connection(move |connection| {
            sql::LAST_MESSAGE_BY.one(
                connection,
                [conversation.as_str(), author.as_str()],
                row::message,
            )
        })
        .await
    }

    /// Spend one local approval. The statement commits with the store's
    /// FULL sync before the caller receives success. No value reaches SQLite.
    pub async fn use_secret(&self, message: ResourceId, at_ms: i64) -> Result<(), StoreError> {
        self.on_connection(move |connection| {
            sql::USE_SECRET.write_one(connection, rusqlite::params![message.as_str(), at_ms])
        })
        .await
    }

    pub async fn secret_wait(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<(SecretWait, i64)>, StoreError> {
        self.on_connection(move |db| {
            sql::SECRET_WAIT.one(
                db,
                rusqlite::params![conversation.as_str(), row::bound(seq)],
                |r| Ok((row::decoded(r, "secret_wait")?, r.get(1)?)),
            )
        })
        .await
    }

    /// Each unreadable record has its own place so recovery can continue.
    pub async fn waiting_secrets(&self) -> Result<Vec<Option<(ResourceId, i64)>>, StoreError> {
        self.on_connection(|db| {
            sql::WAITING_SECRETS.many(db, [], |r| Ok(row::id(r).ok().zip(r.get(1).ok())))
        })
        .await
    }

    /// A stopped wait and its pending notice are the same durable change.
    pub async fn end_wait(
        &self,
        message: ResourceId,
        how: SecretEnd,
        at_ms: i64,
    ) -> Result<bool, StoreError> {
        self.on_connection(move |db| {
            sql::END_WAIT
                .write(
                    db,
                    rusqlite::params![
                        message.as_str(),
                        how.name(),
                        at_ms,
                        how != SecretEnd::Stopped
                    ],
                )
                .map(|changed| changed == 1)
        })
        .await
    }

    pub async fn secret_notices(
        &self,
        since: i64,
        limit: usize,
    ) -> Result<Vec<SecretNotice>, StoreError> {
        self.on_connection(move |db| {
            sql::AGE_ENDS.write(db, [since])?;
            sql::UNTOLD.many(db, [row::bound(limit)], |r| {
                Ok(SecretNotice {
                    conversation: row::token(r, "conversation")?,
                    seq: row::number(r, "seq")?,
                    agent: r.get(2)?,
                })
            })
        })
        .await
    }

    pub async fn told_secret_end(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<(), StoreError> {
        self.on_connection(move |db| {
            sql::SEEN_END
                .write(
                    db,
                    rusqlite::params![conversation.as_str(), row::bound(seq)],
                )
                .map(drop)
        })
        .await
    }

    /// The personal card's local record, deliberately outside Message.
    pub async fn secret_offer(
        &self,
        message: ResourceId,
    ) -> Result<Option<SecretOffer>, StoreError> {
        self.on_connection(move |connection| {
            sql::SECRET_OFFER.one(connection, [message.as_str()], |row| {
                let mut offer: SecretOffer = row::decoded(row, "secret_offer")?;
                offer.wait = row::maybe_decoded(row, "secret_wait")?;
                Ok(offer)
            })
        })
        .await
    }

    /// Record what requested the offer and spend Once in the same synced write.
    pub async fn release_offer(
        &self,
        message: ResourceId,
        at_ms: i64,
        command: String,
    ) -> Result<(), StoreError> {
        self.on_connection(move |connection| {
            sql::RELEASE_OFFER.write_one(
                connection,
                rusqlite::params![message.as_str(), at_ms, command, KEPT_USES],
            )
        })
        .await
    }

    /// The most recent local releases in this conversation, newest first.
    pub async fn used_secrets(
        &self,
        conversation: ResourceId,
        seq: Option<u64>,
        limit: usize,
    ) -> Result<Vec<UsedSecret>, StoreError> {
        let (first, last) = seq.map_or((0, i64::MAX), |seq| (row::bound(seq), row::bound(seq)));
        self.on_connection(move |connection| {
            sql::USED_SECRETS.many(
                connection,
                rusqlite::params![conversation.as_str(), row::bound(limit), first, last],
                |r| {
                    Ok(UsedSecret {
                        seq: row::number(r, "seq")?,
                        given_at_ms: r.get(1)?,
                        used_at_ms: r.get(2)?,
                    })
                },
            )
        })
        .await
    }

    /// Run a local store operation on the organization's own thread.
    async fn on_connection<T: Send + 'static>(
        &self,
        act: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let (answered, answer) = oneshot::channel();
        let work = move |organization: &mut Organization| {
            if !answered.is_closed() {
                let _ = answered.send(act(&organization.connection));
            }
        };
        self.send(Work::Serve(Box::new(work))).await?;
        self.receive(answer).await
    }

    /// [`Self::serve_home`] for a request that brings a file's bytes: the
    /// core's upload of `file`, as [`Staged::received`] tells it. When the
    /// rules keep the file, its bytes are in their place before its row is
    /// committed. Otherwise they are removed: refused, or the same file sent
    /// again and kept once.
    pub async fn serve_home_keeping<T, D>(
        &self,
        file: Staged,
        decide: D,
    ) -> Result<Result<T, Refusal>, StoreError>
    where
        T: Send + 'static,
        D: FnOnce(&Host<'_>, &HomeRecords<'_>, &mut dyn IdSource) -> (Served<T>, Vec<HomeChange>)
            + Send
            + 'static,
    {
        let (answered, answer) = oneshot::channel();
        let serve = move |organization: &mut Organization| {
            if !answered.is_closed() {
                let _ = answered.send(organization.serve_home(decide, Some(file)));
            }
        };
        self.send(Work::Serve(Box::new(serve))).await?;
        self.receive(answer).await
    }

    /// Up to `limit` bytes from `offset` of a file the rules said may be
    /// fetched ([`Query::Attachment`]): fewer only at its end. It is read
    /// off the store's thread, as it is now; a file whose message was
    /// deleted meanwhile is not there any more.
    pub fn read_file(
        &self,
        file: &AttachmentId,
        offset: u64,
        limit: usize,
    ) -> Result<Vec<u8>, StoreError> {
        upload::read(&self.directory, file, offset, limit)
    }

    /// Copies a file the rules said may be fetched to `to`, whole or not at
    /// all: for an agent to open it where it runs.
    pub fn copy_file(&self, file: &AttachmentId, to: &Path) -> Result<(), StoreError> {
        upload::copy(&self.directory, file, to)
    }

    /// Whether the bytes of `file` are kept here: once the file goes, they
    /// do too.
    pub fn keeps_file(&self, file: &AttachmentId) -> bool {
        upload::kept(&self.directory, file).is_ok_and(|path| path.is_file())
    }

    /// Drops the files that waited a day for a message to carry them, as
    /// the core's sweep of each conversation that holds some decides
    /// ([`swept`]), and says how many went. Whoever runs the organization
    /// calls this now and then.
    pub async fn sweep_files(&self, now_ms: i64) -> Result<usize, StoreError> {
        let (swept, answer) = oneshot::channel();
        let sweep = move |organization: &mut Organization| {
            let _ = swept.send(organization.sweep_files(now_ms));
        };
        self.send(Work::Serve(Box::new(sweep))).await?;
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
    pub(crate) ids: Box<dyn IdSource + Send>,
    pub(crate) floors: Floors,
}

impl Organization {
    fn new(connection: Connection, id: OrgId, directory: PathBuf, ports: Ports) -> Self {
        Self {
            connection,
            id,
            directory,
            policy: ports.policy(),
            ports,
            ids: Box::new(RandomIds),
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
        self.serve_home(|host, _, ids| (decide(host, ids), Vec::new()), None)
    }

    fn serve_home<T>(
        &mut self,
        decide: impl FnOnce(
            &Host<'_>,
            &HomeRecords<'_>,
            &mut dyn IdSource,
        ) -> (Served<T>, Vec<HomeChange>),
        file: Option<Staged>,
    ) -> Result<Result<T, Refusal>, StoreError> {
        let transaction = self.connection.transaction()?;
        let facts = Facts::new(&transaction, &self.id, &self.directory, self.floors);
        let records = HomeRecords::new(&transaction);
        let host = Host {
            policy: &self.policy,
            facts: &facts,
            organization: &self.id,
            keys: self.ports.keys.as_ref(),
            cursors: self.ports.cursors.as_ref(),
            route: &self.ports.route,
            features: self.ports.features,
        };
        let (
            Served {
                answer,
                changes,
                effects,
            },
            at_home,
        ) = decide(&host, &records, self.ids.as_mut());
        facts.finish()?;
        records.finish()?;
        let gone = apply(&transaction, &self.id, &changes)?;
        upload::place(&self.directory, &changes, file)?;
        let at_home = if answer.is_ok() { at_home } else { Vec::new() };
        for change in &at_home {
            home::write(&transaction, change)?;
        }
        transaction.commit()?;
        upload::remove(&self.directory, &gone);
        if changes.iter().any(takes_text_away) || at_home.iter().any(home::takes_text_away) {
            // It is deleted whether or not this works. If it does not, the
            // text goes with the next request that takes some away, or when
            // the file is next opened or closed.
            let _ = file::forget(&self.connection);
        }
        self.tell(Stored { changes, effects });
        Ok(answer)
    }

    /// Sweeps each conversation that holds a file no message carries, one
    /// after another, and each again while a sweep drops as many as one
    /// drops at most.
    fn sweep_files(&mut self, now_ms: i64) -> Result<usize, StoreError> {
        let mut after = String::new();
        let mut dropped = 0;
        loop {
            let next = sql::UNATTACHED_AFTER.one(&self.connection, [after.as_str()], row::id);
            let Some(conversation) = next? else {
                return Ok(dropped);
            };
            let conversation: ResourceId = conversation;
            loop {
                let at = conversation.clone();
                let sweep = move |host: &Host<'_>, _: &mut dyn IdSource| {
                    let changes = swept(host, &at, now_ms);
                    let drops = |change: &&Change| matches!(change, Change::DropUpload { .. });
                    Served {
                        answer: Ok(changes.iter().filter(drops).count()),
                        changes,
                        effects: Vec::new(),
                    }
                };
                let made = self.serve(sweep)?.unwrap_or(0);
                dropped += made;
                if made < MAX_FILES_DROPPED_AT_ONCE {
                    break;
                }
            }
            after = conversation.into();
        }
    }

    /// Tells whoever runs the organization what a request stored, once it
    /// is. A fault of theirs is not the request's.
    fn tell(&mut self, stored: Stored) {
        if !stored.changes.is_empty() || !stored.effects.is_empty() {
            let tell = || (self.ports.stored)(stored);
            let _ = catch_unwind(AssertUnwindSafe(tell));
        }
    }
}

/// Whether it leaves text behind that nobody is to read any more.
fn takes_text_away(change: &Change) -> bool {
    matches!(
        change,
        Change::DeleteMessage { .. }
            | Change::EditMessage { .. }
            | Change::Purge { .. }
            | Change::SettleDelivery { .. }
    )
}
