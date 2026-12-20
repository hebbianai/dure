//! Files in the personal workspace (#2651): bytes that come in for one, in
//! parts and in order, kept once the rules keep the file; and the bytes of
//! a file read through the message that carries it.
//!
//! An upload nobody finishes within [`UPLOAD_LASTS`] is dropped, and at most
//! [`MOST_AT_ONCE`] come in at a time: whatever sends them is on this
//! computer, and its disk is the person's.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dure_team::file::{Attachment, MAX_FILE_BYTES};
use dure_team::host::{
    Answer, Caller, Command, Host, IdSource, Query, Reply, serve_command, serve_query,
};
use dure_team::id::{AttachmentId, ClientId, HomeId, ResourceId};
use dure_team_sqlite::{Incoming, Staged, StoreError, TeamStore};

use super::{Decided, Opened, PersonalError, Who};

/// The most bytes one part brings, and one read gives.
pub(crate) const MOST_READ_BYTES: usize = 128 * 1024;
/// The folder beside the store where an agent finds the files its person
/// sent it.
pub(super) const RECEIVED: &str = "received";
/// How much of a file on this computer is read at a time.
const CHUNK_BYTES: usize = 1024 * 1024;
/// How long an upload may take from its beginning to its end.
const UPLOAD_LASTS: Duration = Duration::from_secs(10 * 60);
/// How many uploads come in at once.
const MOST_AT_ONCE: usize = 8;

/// Why an upload did not go on. What the rules refuse is not here: that is
/// an answer.
#[derive(Debug)]
pub(crate) enum UploadError {
    /// More than [`MOST_AT_ONCE`] come in already.
    TooMany,
    /// Larger than any file the workspace keeps.
    TooLarge,
    /// No file can be read at that path on this computer.
    Unreadable,
    /// No upload is coming in under that id: it ended, or took too long.
    Unknown,
    /// A part that does not come next, or that is larger than a part may be.
    BadPart,
    /// What came is not what its beginning said: more or fewer bytes, or
    /// other ones.
    Mismatch,
    Store(StoreError),
    Workspace(PersonalError),
}

/// The uploads coming in, by the id each was given.
#[derive(Default)]
pub(crate) struct Uploads(BTreeMap<String, Coming>);

impl Uploads {
    /// Drops what took too long.
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|_, coming| now.duration_since(coming.began) < UPLOAD_LASTS);
    }
}

/// One file coming in, and what its beginning said of it.
struct Coming {
    incoming: Incoming,
    who: Who,
    conversation: ResourceId,
    name: String,
    client_id: ClientId,
    bytes: u64,
    sha256: String,
    began: Instant,
}

/// What a beginning says of a file before its bytes come.
pub(crate) struct Beginning {
    pub(crate) who: Who,
    pub(crate) conversation: ResourceId,
    pub(crate) name: String,
    pub(crate) client_id: ClientId,
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
}

impl Opened {
    /// Begins an upload, and says the id its parts and its end name.
    pub(crate) fn begin_upload(&self, beginning: Beginning) -> Result<String, UploadError> {
        if beginning.bytes > MAX_FILE_BYTES {
            return Err(UploadError::TooLarge);
        }
        let mut uploads = self.uploads();
        uploads.expire(Instant::now());
        if uploads.0.len() >= MOST_AT_ONCE {
            return Err(UploadError::TooMany);
        }
        let incoming = self.store.incoming().map_err(UploadError::Store)?;
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id).map_err(|_| UploadError::Store(StoreError::Failed))?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let Beginning {
            who,
            conversation,
            name,
            client_id,
            bytes,
            sha256,
        } = beginning;
        let coming = Coming {
            incoming,
            who,
            conversation,
            name,
            client_id,
            bytes,
            sha256,
            began: Instant::now(),
        };
        uploads.0.insert(id.clone(), coming);
        Ok(id)
    }

    /// Adds the part of an upload that comes next, at `offset`, and says how
    /// many of its bytes came so far.
    pub(crate) fn upload_part(
        &self,
        upload: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<u64, UploadError> {
        let mut uploads = self.uploads();
        uploads.expire(Instant::now());
        let coming = uploads.0.get_mut(upload).ok_or(UploadError::Unknown)?;
        let more = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let fits = coming.incoming.bytes().saturating_add(more) <= coming.bytes;
        if offset != coming.incoming.bytes() || data.len() > MOST_READ_BYTES || !fits {
            return Err(UploadError::BadPart);
        }
        coming.incoming.write(data).map_err(UploadError::Store)?;
        Ok(coming.incoming.bytes())
    }

    /// Ends an upload: the file is kept as the rules decide, or its bytes go.
    pub(crate) async fn end_upload(
        &self,
        home: &HomeId,
        upload: &str,
    ) -> Result<Decided<Reply>, UploadError> {
        let coming = {
            let mut uploads = self.uploads();
            uploads.expire(Instant::now());
            uploads.0.remove(upload).ok_or(UploadError::Unknown)?
        };
        let staged = coming.incoming.finish().map_err(UploadError::Store)?;
        let received = staged.received();
        if received.bytes != coming.bytes || received.sha256 != coming.sha256 {
            return Err(UploadError::Mismatch);
        }
        let command = Command::Upload {
            conversation: coming.conversation,
            name: coming.name,
            received: received.clone(),
            client_id: coming.client_id,
        };
        let upload = move |host: &Host<'_>, caller: &Caller, ids: &mut dyn IdSource| {
            serve_command(host, ids, caller, &command)
        };
        self.serve_bringing(home, &coming.who, upload, Vec::new(), Some(staged))
            .await
            .map_err(UploadError::Workspace)
    }

    /// Up to `limit` bytes from `offset` of a file a message carries, for
    /// `who` to read where the rules let them, with what the file is.
    pub(crate) async fn read_file(
        &self,
        home: &HomeId,
        who: Who,
        conversation: ResourceId,
        seq: u64,
        attachment: AttachmentId,
        offset: u64,
        limit: usize,
    ) -> Result<Decided<(Attachment, Vec<u8>)>, PersonalError> {
        let query = Query::Attachment {
            conversation,
            seq,
            attachment,
        };
        let asked = move |host: &Host<'_>, caller: &Caller, _: &mut dyn IdSource| {
            serve_query(host, caller, &query)
        };
        let file = match self.serve_as(home, &who, asked, Vec::new()).await? {
            Decided::Done(Answer::Attachment(file)) => file,
            Decided::Done(_) => {
                return Err(PersonalError::Unavailable("not a file".to_string()));
            }
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let (store, id) = (self.store.clone(), file.id.clone());
        let limit = limit.min(MOST_READ_BYTES);
        let read = tokio::task::spawn_blocking(move || store.read_file(&id, offset, limit))
            .await
            .map_err(|_| PersonalError::Store(StoreError::Failed))?
            .map_err(PersonalError::Store)?;
        Ok(Decided::Done((file, read)))
    }

    /// Keeps the file at `path` on this computer for `conversation`, as
    /// `who` uploads it, under its own name: what an agent sends with
    /// `dure notify --file`. It is read here, so nothing but its path
    /// crosses the link. Says the file's id, or why it is not kept.
    pub(crate) async fn upload_path(
        &self,
        home: &HomeId,
        who: Who,
        conversation: ResourceId,
        path: PathBuf,
        client_id: ClientId,
    ) -> Result<Decided<AttachmentId>, UploadError> {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or(UploadError::Unreadable)?;
        let incoming = self.store.incoming().map_err(UploadError::Store)?;
        let staged = tokio::task::spawn_blocking(move || read_into(&path, incoming))
            .await
            .map_err(|_| UploadError::Store(StoreError::Failed))??;
        let command = Command::Upload {
            conversation,
            name,
            received: staged.received().clone(),
            client_id,
        };
        let upload = move |host: &Host<'_>, caller: &Caller, ids: &mut dyn IdSource| {
            serve_command(host, ids, caller, &command)
        };
        let uploaded = self
            .serve_bringing(home, &who, upload, Vec::new(), Some(staged))
            .await
            .map_err(UploadError::Workspace)?;
        Ok(match uploaded {
            Decided::Done(Reply::Uploaded { attachment }) => Decided::Done(attachment),
            Decided::Done(_) => return Err(UploadError::Store(StoreError::Failed)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }

    /// Puts a file a message carries where an agent opens it, and says where
    /// that is: `received/<file id>/<its name>`, kept once.
    pub(crate) async fn receive(&self, file: &Attachment) -> Result<PathBuf, PersonalError> {
        let to = self.received.join(file.id.as_str()).join(&file.name);
        let there = tokio::fs::metadata(&to).await;
        if there.is_ok_and(|there| there.is_file() && there.len() == file.bytes) {
            return Ok(to);
        }
        self.copy_file(file.id.clone(), &to).await?;
        Ok(to)
    }

    /// The files a message carries, as its store holds them now.
    pub(crate) async fn files_of(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Vec<Attachment>, PersonalError> {
        self.look(move |facts| {
            facts
                .message(&conversation, seq)
                .map(|message| message.attachments)
                .unwrap_or_default()
        })
        .await
    }

    /// Copies a file's bytes to `to`, whole, for an agent to open there.
    pub(crate) async fn copy_file(
        &self,
        file: AttachmentId,
        to: &Path,
    ) -> Result<(), PersonalError> {
        let (store, to) = (self.store.clone(), to.to_path_buf());
        tokio::task::spawn_blocking(move || store.copy_file(&file, &to))
            .await
            .map_err(|_| PersonalError::Store(StoreError::Failed))?
            .map_err(PersonalError::Store)
    }

    /// Drops the files that waited a day for a message to carry them, and
    /// the copies agents were given of files that are gone.
    pub(crate) async fn sweep_files(&self) -> Result<usize, PersonalError> {
        let now_ms = (self.clock)();
        let swept = self
            .store
            .sweep_files(now_ms)
            .await
            .map_err(PersonalError::Store)?;
        let (store, received) = (self.store.clone(), self.received.clone());
        tokio::task::spawn_blocking(move || forget_received(&store, &received))
            .await
            .map_err(|_| PersonalError::Store(StoreError::Failed))?;
        Ok(swept)
    }

    fn uploads(&self) -> std::sync::MutexGuard<'_, Uploads> {
        // An upload that panicked midway leaves the others as they were.
        self.uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Removes the copies agents were given of files the workspace keeps no
/// more: each in `received/<file id>`. Only a folder named as a file id is
/// one of them.
fn forget_received(store: &TeamStore, received: &Path) {
    let Ok(entries) = std::fs::read_dir(received) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let id = name.to_str().and_then(|name| AttachmentId::new(name).ok());
        if id.is_some_and(|id| !store.keeps_file(&id)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The bytes of the file at `path`, read into `incoming`. Only a file is
/// read, and no more of it than the largest file a store keeps and one byte.
fn read_into(path: &Path, mut incoming: Incoming) -> Result<Staged, UploadError> {
    let file = std::fs::File::open(path).map_err(|_| UploadError::Unreadable)?;
    let metadata = file.metadata().map_err(|_| UploadError::Unreadable)?;
    if !metadata.is_file() {
        return Err(UploadError::Unreadable);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(UploadError::TooLarge);
    }
    let mut bytes = file.take(MAX_FILE_BYTES + 1);
    let mut chunk = vec![0_u8; CHUNK_BYTES];
    loop {
        let read = bytes
            .read(&mut chunk)
            .map_err(|_| UploadError::Unreadable)?;
        if read == 0 {
            break;
        }
        incoming.write(&chunk[..read]).map_err(UploadError::Store)?;
    }
    incoming.finish().map_err(UploadError::Store)
}
