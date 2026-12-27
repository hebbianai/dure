//! Files in the personal workspace (#2651): bytes that come in for one, in
//! parts and in order, kept once the rules keep the file; and the bytes of
//! a file read through the message that carries it.
//!
//! An upload whose next part doesn't come within [`UPLOAD_WAITS`] is
//! dropped, and at most [`MOST_AT_ONCE`] come in at a time: whatever sends
//! them is on this computer, and its disk is the person's. One begun again
//! by its sender, for its conversation under its client ID, takes the place
//! of the one still coming in.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dure_team::file::{
    Attachment, MAX_FILE_BYTES, MAX_FILE_NAME_BYTES, MAX_PART_BYTES, check_named,
};
use dure_team::host::{
    Answer, Caller, Command, Host, IdSource, Query, Refusal, Reply, serve_command, serve_query,
};
use dure_team::id::{AttachmentId, ClientId, HomeId, ResourceId};
use dure_team_sqlite::{Incoming, Staged, StoreError, TeamStore};

use super::{Decided, Opened, PersonalError, Turn, Who};

/// The folder beside the store where an agent finds the files its person
/// sent it.
pub(super) const RECEIVED: &str = "received";
/// How long an upload waits for its next part, or its end: a slow link
/// takes as long as it needs, part by part.
const UPLOAD_WAITS: Duration = Duration::from_secs(60);
/// Copies `file` into the store's own folder, a part at a time. None when it
/// is not done by `until`. One that grows past the largest file is refused by
/// the rules for its size.
fn copy_until(
    store: &TeamStore,
    mut file: File,
    until: Instant,
) -> Result<Option<Staged>, StoreError> {
    let mut incoming = store.incoming()?;
    let mut part = vec![0_u8; MAX_PART_BYTES];
    while incoming.bytes() <= MAX_FILE_BYTES {
        if Instant::now() >= until {
            return Ok(None);
        }
        let read = file.read(&mut part)?;
        if read == 0 {
            break;
        }
        incoming.write(&part[..read])?;
    }
    incoming.finish().map(Some)
}

/// How many uploads come in at once.
const MOST_AT_ONCE: usize = 8;

/// A file as the message that carries it names it.
pub(crate) struct Carried {
    pub(crate) conversation: ResourceId,
    pub(crate) seq: u64,
    pub(crate) attachment: AttachmentId,
}

/// Why an upload did not go on. What the rules refuse is not here: that is
/// an answer.
#[derive(Debug)]
pub(crate) enum UploadError {
    /// More than [`MOST_AT_ONCE`] come in already.
    TooMany,
    /// No upload is coming in under that id: it ended, or waited too long.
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
    /// Drops what waited too long.
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|_, coming| now.duration_since(coming.last) < UPLOAD_WAITS);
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
    /// When it began, or its last part came.
    last: Instant,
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
    /// Begins an upload, and says the id its parts and its end name. A name
    /// or a size the rules refuse is refused before any byte comes.
    pub(crate) fn begin_upload(
        &self,
        beginning: Beginning,
    ) -> Result<Decided<String>, UploadError> {
        if let Err(why) = check_named(&beginning.name, beginning.bytes) {
            return Ok(Decided::Refused(Refusal::InvalidFile(why.into())));
        }
        let mut uploads = self.uploads();
        uploads.expire(Instant::now());
        // Begun again, as after a break: it takes the place of the one before.
        let again = uploads.0.iter().find_map(|(id, coming)| {
            let same = same_sender(&coming.who, &beginning.who)
                && coming.conversation == beginning.conversation
                && coming.client_id == beginning.client_id;
            same.then(|| id.clone())
        });
        let before = again.and_then(|id| uploads.0.remove(&id));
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
            last: Instant::now(),
        };
        uploads.0.insert(id.clone(), coming);
        drop(uploads);
        // Its bytes go once the list is let go of.
        drop(before);
        Ok(Decided::Done(id))
    }

    /// Adds the part of an upload that comes next, at `offset`, and says how
    /// many of its bytes came so far. One that is there already, sent again
    /// as after a broken connection, is answered alike and not written
    /// twice: the bytes' hash at the end still says whether it was the same.
    pub(crate) fn upload_part(
        &self,
        upload: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<u64, UploadError> {
        let now = Instant::now();
        let mut uploads = self.uploads();
        uploads.expire(now);
        let coming = uploads.0.get_mut(upload).ok_or(UploadError::Unknown)?;
        if data.len() > MAX_PART_BYTES {
            return Err(UploadError::BadPart);
        }
        let more = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let received = coming.incoming.bytes();
        if offset.saturating_add(more) <= received {
            coming.last = now;
            return Ok(received);
        }
        if offset != received || received.saturating_add(more) > coming.bytes {
            return Err(UploadError::BadPart);
        }
        coming.incoming.write(data).map_err(UploadError::Store)?;
        coming.last = now;
        Ok(coming.incoming.bytes())
    }

    /// Lets go of an upload that will not end, and of what came of it: says
    /// whether one was coming in under that id.
    pub(crate) fn cancel_upload(&self, upload: &str) -> bool {
        // Its bytes go once the list is let go of.
        let coming = self.uploads().0.remove(upload);
        coming.is_some()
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
        // Its bytes reach the disk off the async threads.
        let staged = tokio::task::spawn_blocking(move || coming.incoming.finish())
            .await
            .map_err(|_| UploadError::Store(StoreError::Failed))?
            .map_err(UploadError::Store)?;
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

    /// Keeps a file the agent of `turn` named in its response, from its open
    /// `file`, in parts and off the async threads. None when it is not read
    /// by `until`.
    pub(crate) async fn keep_file(
        &self,
        turn: &Turn,
        name: String,
        client_id: ClientId,
        file: File,
        until: Instant,
    ) -> Result<Option<Decided<AttachmentId>>, PersonalError> {
        let store = self.store.clone();
        let read = tokio::task::spawn_blocking(move || copy_until(&store, file, until));
        let staged = tokio::time::timeout_at(until.into(), read).await;
        let Ok(staged) = staged else {
            return Ok(None);
        };
        let staged = staged
            .map_err(|_| PersonalError::Store(StoreError::Failed))?
            .map_err(PersonalError::Store)?;
        let Some(staged) = staged else {
            return Ok(None);
        };
        let command = Command::Upload {
            conversation: turn.conversation.clone(),
            name,
            received: staged.received().clone(),
            client_id,
        };
        let upload = move |host: &Host<'_>, caller: &Caller, ids: &mut dyn IdSource| {
            serve_command(host, ids, caller, &command)
        };
        let who = Who::Agent(turn.agent.clone());
        let kept = self
            .serve_bringing(&turn.home, &who, upload, Vec::new(), Some(staged))
            .await?;
        Ok(Some(match kept {
            Decided::Done(Reply::Uploaded { attachment }) => Decided::Done(attachment),
            Decided::Done(_) => return Err(PersonalError::Unavailable("not a file".to_string())),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        }))
    }

    /// Up to `limit` bytes from `offset` of a file a message carries, for
    /// `who` to read where the rules let them, with what the file is.
    pub(crate) async fn read_file(
        &self,
        home: &HomeId,
        who: Who,
        file: Carried,
        offset: u64,
        limit: usize,
    ) -> Result<Decided<(Attachment, Vec<u8>)>, PersonalError> {
        let query = Query::Attachment {
            conversation: file.conversation,
            seq: file.seq,
            attachment: file.attachment,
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
        let limit = limit.min(MAX_PART_BYTES);
        let read = tokio::task::spawn_blocking(move || store.read_file(&id, offset, limit))
            .await
            .map_err(|_| PersonalError::Store(StoreError::Failed))?
            .map_err(PersonalError::Store)?;
        Ok(Decided::Done((file, read)))
    }

    /// Puts a file a message carries where an agent opens it, and says where
    /// that is: `received/<file id>/<its name>`, kept once. The name is one
    /// any system takes ([`local_name`]).
    pub(crate) async fn receive(&self, file: &Attachment) -> Result<PathBuf, PersonalError> {
        let to = self
            .received
            .join(file.id.as_str())
            .join(local_name(&file.name));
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

/// `name` as a file of every system a backend runs on may be called: the
/// characters Windows refuses in a name made `_`, no dot or space at its
/// end, and no device's name. What the core lets a name hold stays.
pub(crate) fn local_name(name: &str) -> String {
    let refused = |character: char| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    };
    let mut local: String = name
        .chars()
        .map(|character| if refused(character) { '_' } else { character })
        .collect();
    while local.ends_with(['.', ' ']) {
        local.pop();
    }
    let stem = local
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |port: &str| {
        stem.strip_prefix(port)
            .is_some_and(|rest| rest.len() == 1 && rest.chars().all(|digit| digit.is_ascii_digit()))
    };
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered("COM")
        || numbered("LPT");
    if local.is_empty() || device {
        local.insert(0, '_');
    }
    // Still a name a folder holds.
    while local.len() > MAX_FILE_NAME_BYTES {
        local.pop();
    }
    local
}

/// Whether two requests come from the same sender: the person, whichever
/// agents are here, or one agent.
fn same_sender(one: &Who, other: &Who) -> bool {
    match (one, other) {
        (Who::Person { .. }, Who::Person { .. }) => true,
        (Who::Agent(one), Who::Agent(other)) => one == other,
        _ => false,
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

#[cfg(test)]
mod tests {
    use super::local_name;

    #[test]
    fn a_name_is_one_every_system_takes() {
        assert_eq!(local_name("plan.png"), "plan.png");
        assert_eq!(local_name("계획 v2.png"), "계획 v2.png");
        assert_eq!(local_name("What?.png"), "What_.png");
        assert_eq!(local_name("\"final\" <1>|*.pdf"), "_final_ _1___.pdf");
        assert_eq!(local_name("notes. "), "notes");
        assert_eq!(local_name("..."), "_");
        for device in ["CON", "aux.c", "nul.txt", "COM1.log", "lpt9"] {
            assert!(local_name(device).starts_with('_'), "{device}");
        }
        for kept in ["COM10.log", "console.txt", "auxiliary"] {
            assert_eq!(local_name(kept), kept);
        }
        let long = format!("{}.png", "가".repeat(83));
        assert!(long.len() <= 255);
        assert_eq!(local_name(&long), long);
    }
}
