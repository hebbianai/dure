//! The bytes of the files received for conversations (#2651).
//!
//! - A kept file's bytes lie whole in `files/<attachment id>` in the
//!   organization's folder.
//! - They come in beside them, in `files/incoming/`, and are moved to their
//!   place before the file's row is committed: a row is kept only once its
//!   bytes are.
//! - When a file goes, its row goes first and its bytes after. Bytes that
//!   stay without a row are removed when the store next opens; a row
//!   without its bytes would name a file nobody can open.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use dure_team::conversation::Message;
use dure_team::file::{MAX_FILE_BYTES, Received};
use dure_team::host::Change;
use dure_team::id::AttachmentId;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::error::StoreError;
use crate::row::{self, bound};
use crate::statement as sql;

const FOLDER: &str = "files";
const INCOMING: &str = "incoming";
/// How much of a file's beginning is read to say what it is.
const HEAD_BYTES: usize = 8 * 1024;

/// Where a kept file's bytes lie. Only an id of the store's own making names
/// one: letters, digits and dashes, so that no system reads it as anything
/// but one file in the folder.
pub(crate) fn kept(directory: &Path, id: &AttachmentId) -> Result<PathBuf, StoreError> {
    let plain = id
        .as_str()
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !plain {
        return Err(StoreError::Conflict("attachment id"));
    }
    Ok(directory.join(FOLDER).join(id.as_str()))
}

/// The message, with the files it carries. One that was deleted carries
/// none: they went with it.
pub(crate) fn with_files(
    connection: &Connection,
    mut message: Message,
) -> Result<Message, StoreError> {
    if message.deleted_at_ms.is_none() {
        let values = params![message.conversation.as_str(), bound(message.seq)];
        message.attachments = sql::FILES_OF_MESSAGE.many(connection, values, row::attachment)?;
    }
    Ok(message)
}

/// Puts the bytes of each file a request keeps in their place, before its
/// rows are committed: `staged`'s, for the one file a request that brought
/// bytes keeps. A file whose bytes are nowhere is not kept.
pub(crate) fn place(
    directory: &Path,
    changes: &[Change],
    mut staged: Option<Staged>,
) -> Result<(), StoreError> {
    for change in changes {
        let Change::PutUpload(upload) = change else {
            continue;
        };
        let path = kept(directory, &upload.file.id)?;
        match staged.take() {
            Some(staged)
                if staged.received.bytes == upload.file.bytes
                    && staged.received.sha256 == upload.file.sha256 =>
            {
                staged.keep(&path)?;
            }
            _ if path.try_exists()? => {}
            _ => return Err(StoreError::Conflict("file bytes")),
        }
    }
    Ok(())
}

/// Removes the bytes of files whose rows are gone. What cannot be removed
/// now is removed when the store next opens.
pub(crate) fn remove(directory: &Path, gone: &[AttachmentId]) {
    for id in gone {
        if let Ok(path) = kept(directory, id) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Removes what no row keeps: bytes that came in and were never kept, and
/// bytes whose row went while they stayed. Run as the store opens, before
/// anything comes in. What can't be removed now is left for the next time:
/// it never keeps the store from opening.
pub(crate) fn tidy(connection: &Connection, directory: &Path) -> Result<(), StoreError> {
    let folder = directory.join(FOLDER);
    let Ok(entries) = fs::read_dir(&folder) else {
        return Ok(());
    };
    let _ = fs::remove_dir_all(folder.join(INCOMING));
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        // Only bytes this store put here are its to remove.
        let Some(id) = name.to_str().and_then(|name| AttachmentId::new(name).ok()) else {
            continue;
        };
        if kept(directory, &id).is_err() {
            continue;
        }
        if sql::UPLOAD_KEPT
            .one(connection, [id.as_str()], |_| Ok(()))?
            .is_none()
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Up to `limit` of a kept file's bytes from `offset`: fewer only at its end.
pub(crate) fn read(
    directory: &Path,
    id: &AttachmentId,
    offset: u64,
    limit: usize,
) -> Result<Vec<u8>, StoreError> {
    let mut file = File::open(kept(directory, id)?)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Copies a kept file's bytes to `to`, whole or not at all: they are
/// written beside it first, and take its name once they all are.
pub(crate) fn copy(directory: &Path, id: &AttachmentId, to: &Path) -> Result<(), StoreError> {
    let from = kept(directory, id)?;
    let folder = to.parent().ok_or(StoreError::Conflict("file copy"))?;
    fs::create_dir_all(folder)?;
    let written = folder.join(format!(".{}.part", id.as_str()));
    let mut partial = Waiting(Some(written.clone()));
    fs::copy(&from, &written)?;
    fs::rename(&written, to)?;
    partial.0 = None;
    Ok(())
}

/// A file's bytes as they come in, before anybody says what they are. They
/// are removed unless a request keeps them.
#[derive(Debug)]
pub struct Incoming {
    // Closed before it is removed: a system that removes no open file
    // removes it then.
    file: File,
    path: Waiting,
    hash: Sha256,
    bytes: u64,
    head: Vec<u8>,
}

impl Incoming {
    pub(crate) fn begin(directory: &Path) -> Result<Self, StoreError> {
        let folder = directory.join(FOLDER).join(INCOMING);
        fs::create_dir_all(&folder)?;
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| StoreError::Failed)?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = folder.join(name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            file,
            path: Waiting(Some(path)),
            hash: Sha256::new(),
            bytes: 0,
            head: Vec::new(),
        })
    }

    /// Adds the next of its bytes. Past the largest file a store keeps they
    /// are only counted: the file is refused for its size, and nothing more
    /// of it is written. Bytes whose writing failed, as on a full disk, can
    /// be added again: they take the place of what was written of them.
    pub fn write(&mut self, data: &[u8]) -> Result<(), StoreError> {
        let room = MAX_FILE_BYTES.saturating_sub(self.bytes);
        let fits = usize::try_from(room).map_or(data.len(), |room| room.min(data.len()));
        let written = &data[..fits];
        self.file.seek(SeekFrom::Start(self.bytes))?;
        self.file.write_all(written)?;
        self.hash.update(written);
        let head = HEAD_BYTES
            .saturating_sub(self.head.len())
            .min(written.len());
        self.head.extend_from_slice(&written[..head]);
        let more = u64::try_from(data.len()).unwrap_or(u64::MAX);
        self.bytes = self.bytes.saturating_add(more);
        Ok(())
    }

    /// How many bytes came so far.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Its bytes, on the disk, and what they are.
    pub fn finish(self) -> Result<Staged, StoreError> {
        self.file.sync_all()?;
        let Self {
            file,
            path,
            hash,
            bytes,
            head,
        } = self;
        drop(file);
        let sha256 = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Staged {
            path,
            received: Received {
                media_type: media_type(&head, bytes).to_string(),
                bytes,
                sha256,
            },
        })
    }
}

/// A file's bytes, whole on the disk, and what they are: what the core is
/// told of a file that was received. They are removed unless the request
/// they are given to keeps them.
#[derive(Debug)]
pub struct Staged {
    path: Waiting,
    received: Received,
}

impl Staged {
    pub fn received(&self) -> &Received {
        &self.received
    }

    /// Moves them to `to`, and makes the move last.
    fn keep(mut self, to: &Path) -> Result<(), StoreError> {
        let Some(from) = self.path.0.take() else {
            return Err(StoreError::Conflict("file bytes"));
        };
        if let Err(error) = fs::rename(&from, to) {
            self.path.0 = Some(from);
            return Err(error.into());
        }
        settle(to)
    }
}

/// A file that came in and is not kept: it is removed with this.
#[derive(Debug)]
struct Waiting(Option<PathBuf>);

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Makes a file that was moved into a folder stay there through a crash.
#[cfg(unix)]
fn settle(path: &Path) -> Result<(), StoreError> {
    let folder = path.parent().ok_or(StoreError::Conflict("file bytes"))?;
    File::open(folder)?.sync_all()?;
    Ok(())
}

/// Windows keeps a moved file's name with its folder as it moves it.
#[cfg(not(unix))]
fn settle(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// What a file is by its own beginning: a few kinds an app shows as they
/// are, then text, then bytes. What the uploader called it says nothing.
fn media_type(head: &[u8], bytes: u64) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"%PDF-", "application/pdf"),
        (b"PK\x03\x04", "application/zip"),
    ];
    if let Some((_, kind)) = SIGNATURES
        .iter()
        .find(|(signature, _)| head.starts_with(signature))
    {
        return kind;
    }
    if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        return "image/webp";
    }
    if is_text(head, bytes) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// Whether a file's beginning is text: UTF-8 with no NUL in it. A character
/// that the beginning cuts in two still counts.
fn is_text(head: &[u8], bytes: u64) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(error) => {
            let cut = u64::try_from(head.len()).is_ok_and(|read| read < bytes);
            error.error_len().is_none() && cut
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_what_its_beginning_says() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        assert_eq!(media_type(png, 20), "image/png");
        assert_eq!(media_type(b"\xff\xd8\xff\xe0", 4), "image/jpeg");
        assert_eq!(media_type(b"GIF89a....", 10), "image/gif");
        assert_eq!(media_type(b"RIFF\0\0\0\0WEBPVP8 ", 16), "image/webp");
        assert_eq!(media_type(b"%PDF-1.7", 8), "application/pdf");
        assert_eq!(media_type(b"PK\x03\x04", 4), "application/zip");
        assert_eq!(media_type("plan: 한 줄".as_bytes(), 14), "text/plain");
        // An SVG is text: no app shows it as a picture that runs.
        assert_eq!(media_type(b"<svg onload='x'/>", 17), "text/plain");
        assert_eq!(media_type(b"a\0b", 3), "application/octet-stream");
        assert_eq!(media_type(b"\xff\xfe", 2), "application/octet-stream");
        // A character cut where the beginning ends is still text, unless
        // the file ends there too.
        let cut = &"한".as_bytes()[..2];
        assert_eq!(media_type(cut, 9_000), "text/plain");
        assert_eq!(media_type(cut, 2), "application/octet-stream");
    }

    #[test]
    fn bytes_that_are_not_kept_are_removed() {
        let directory = tempfile::tempdir().expect("a directory");
        let incoming = directory.path().join(FOLDER).join(INCOMING);
        let mut file = Incoming::begin(directory.path()).expect("begun");
        file.write(b"hello").expect("written");
        assert_eq!(fs::read_dir(&incoming).expect("listed").count(), 1);
        let staged = file.finish().expect("finished");
        assert_eq!(staged.received().bytes, 5);
        assert_eq!(
            staged.received().sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(staged.received().media_type, "text/plain");
        drop(staged);
        assert_eq!(fs::read_dir(&incoming).expect("listed").count(), 0);

        // Nor are those that never finished coming.
        let mut file = Incoming::begin(directory.path()).expect("begun");
        file.write(b"half").expect("written");
        drop(file);
        assert_eq!(fs::read_dir(&incoming).expect("listed").count(), 0);
    }

    #[test]
    fn bytes_added_again_take_the_place_of_those_a_failed_write_left() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut file = Incoming::begin(directory.path()).expect("begun");
        file.write(b"one, ").expect("written");
        // What a write that fails halfway leaves.
        file.file.write_all(b"tw").expect("left");
        file.write(b"two").expect("written");
        let path = file.path.0.clone().expect("waiting");
        let staged = file.finish().expect("finished");
        assert_eq!(staged.received().bytes, 8);
        assert_eq!(fs::read(&path).expect("there"), b"one, two");
    }

    #[test]
    fn past_the_largest_file_bytes_are_counted_and_not_written() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut file = Incoming::begin(directory.path()).expect("begun");
        let chunk = vec![7_u8; 1024 * 1024];
        let chunks = MAX_FILE_BYTES / 1024 / 1024;
        for _ in 0..chunks {
            file.write(&chunk).expect("written");
        }
        file.write(b"one more").expect("counted");
        let path = file.path.0.clone().expect("waiting");
        assert_eq!(file.bytes(), MAX_FILE_BYTES + 8);
        assert_eq!(fs::metadata(&path).expect("there").len(), MAX_FILE_BYTES);
        let staged = file.finish().expect("finished");
        assert_eq!(staged.received().bytes, MAX_FILE_BYTES + 8);
    }

    #[test]
    fn only_an_id_of_the_stores_making_names_a_file() {
        let directory = Path::new("org");
        let id = |id: &str| AttachmentId::new(id).expect("an id");
        assert!(kept(directory, &id("att-0123abcd")).is_ok());
        for odd in ["att:stream", "att.exe", "a..b"] {
            assert!(kept(directory, &id(odd)).is_err(), "{odd}");
        }
    }
}
