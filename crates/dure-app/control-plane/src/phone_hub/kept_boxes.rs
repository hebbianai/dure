//! How this hub reaches the sidebar's remote boxes once its screen is gone
//! (#1246): what the screen last told of them, in memory and in [`FILE`].
//!
//! It holds addresses, accounts and key paths, and never a secret
//! (`dure_phone_hub::box_access`). So it lives apart from the kept sidebar
//! (`kept_layout.rs`), which phones' catalogs are made of, and only while the
//! hub may need it:
//!
//! - each sidebar the screen publishes replaces it whole, in memory at once
//!   and in the file right after, so a box that is gone or that moved is not
//!   reached by what was told before;
//! - once it is off ([`Switch::Off`]) memory is clear, the file is deleted, and
//!   nothing is kept until it is on again. A file that could not be deleted is
//!   never read: it is deleted first, however late;
//! - starting over deletes the file before the broken home is set aside, where
//!   nothing would.
//!
//! A backend from before this file knows nothing of it. One that hosts in
//! between leaves it as it was, until the screen publishes to this one again.
//!
//! # Who waits on the disk
//!
//! What publishes never does: the screen link calls it under its own lock. A
//! thread of its own writes the file. It and whoever deletes the file hold one
//! lock over each change, so no write that is under way brings back what was
//! deleted.

use crate::{ControlPlaneError, private_record};
use dure_phone_hub::box_access::BoxAccess;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// The file's name in the hub's home.
pub(crate) const FILE: &str = "box-access.json";
/// How the temporary files it is replaced through begin (`private_record`).
const TEMPORARY_PREFIX: &str = "box-access.tmp-";
const VERSION: u16 = 1;
/// The largest file read: the screen tells it in one control message.
const MAX_FILE_BYTES: u64 = dure_phone_hub::screen_link::wire::MAX_CONTROL_BYTES as u64;

#[derive(Serialize)]
struct KeptFile<'a> {
    box_access_version: u16,
    boxes: &'a [BoxAccess],
}

#[derive(Deserialize)]
struct ReadFile {
    box_access_version: u16,
    boxes: Vec<serde_json::Value>,
}

/// Whether this hub may keep how servers are reached: while the person keeps
/// it on, and a phone is there to use it or may still pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Switch {
    On,
    Off,
    /// The home can't be read, so neither is known. Nothing is taken, and the
    /// file stays as it is until the home can be read again.
    Unknown,
}

pub(super) struct KeptBoxes {
    record: Arc<Record>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

struct Record {
    directory: PathBuf,
    /// Held over every change of the file. Taken before `state`.
    disk: Mutex<()>,
    state: Mutex<State>,
    /// The writer has something to do.
    wake: Condvar,
}

struct State {
    switch: Switch,
    /// Whether the disk is as `switch` wants it: read once it is on, and
    /// deleted once it is off.
    settled: bool,
    boxes: Vec<BoxAccess>,
    /// Whether the screen told `boxes` since it is on.
    told: bool,
    /// Whether the file says what `boxes` does.
    written: bool,
    /// Whether the file says what must not be gone by any more, and could not
    /// be deleted. Nothing reads it until it is.
    owed: bool,
    /// `boxes` waits for the writer.
    pending: bool,
    closed: bool,
    /// Whether a failure was said since the last thing that worked.
    said: bool,
}

impl KeptBoxes {
    /// For the hub's home at `directory`. It reads nothing until it hears
    /// whether it is on.
    pub(super) fn new(directory: &Path) -> Self {
        let record = Arc::new(Record {
            directory: directory.to_path_buf(),
            disk: Mutex::default(),
            state: Mutex::new(State {
                switch: Switch::Unknown,
                settled: true,
                boxes: Vec::new(),
                told: false,
                written: false,
                owed: false,
                pending: false,
                closed: false,
                said: false,
            }),
            wake: Condvar::new(),
        });
        let writer = std::thread::Builder::new()
            .name("phone-hub-kept-boxes".to_string())
            .spawn({
                let record = Arc::clone(&record);
                move || record.write_as_told()
            })
            .inspect_err(|error| {
                eprintln!("[phone-hub] Could not start writing how servers are reached: {error}");
            })
            .ok();
        Self {
            record,
            writer: Mutex::new(writer),
        }
    }

    /// It is `switch` from now on. Off fails while the file can't be deleted,
    /// and tries again each time it is said.
    pub(super) fn follow(&self, switch: Switch) -> Result<(), ControlPlaneError> {
        self.record.follow(switch)
    }

    /// [`Self::follow`], for a caller that has nobody to tell of a failure.
    pub(super) fn follow_or_say(&self, switch: Switch) {
        if let Err(error) = self.follow(switch) {
            self.record.say("delete", &error);
        }
    }

    /// Off, before the broken home is set aside. Its folder is opened to its
    /// owner first where its own mode keeps even them out: starting over is the
    /// one way on from there, and leaves nothing of this behind.
    pub(super) fn leave_home(&self) -> Result<(), ControlPlaneError> {
        let refused = match self.follow(Switch::Off) {
            Err(ControlPlaneError::Io(error))
                if error.kind() == io::ErrorKind::PermissionDenied =>
            {
                ControlPlaneError::Io(error)
            }
            left => return left,
        };
        let directory = &self.record.directory;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).map_err(|_| refused)?;
        self.follow(Switch::Off)
    }

    /// The screen published a sidebar whose remote boxes are reached by
    /// `boxes`: they are all there is from now on.
    pub(super) fn publish(&self, boxes: Vec<BoxAccess>) {
        let mut state = self.record.state();
        let known = state.boxes == boxes && (state.written || state.pending);
        if state.switch != Switch::On || state.closed || known {
            return;
        }
        state.boxes = boxes;
        state.told = true;
        state.written = false;
        state.pending = true;
        self.record.wake.notify_one();
    }

    /// Write what is pending and stop. Before the host lock goes.
    pub(super) fn close(&self) {
        self.record.state().closed = true;
        self.record.wake.notify_one();
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        // What no thread wrote.
        self.record.write_pending();
    }

    #[cfg(test)]
    pub(super) fn boxes(&self) -> Vec<BoxAccess> {
        self.record.state().boxes.clone()
    }

    /// Until the file is as it was last told.
    #[cfg(test)]
    pub(super) fn flush(&self) {
        self.record.write_pending();
    }
}

impl Drop for KeptBoxes {
    fn drop(&mut self) {
        self.close();
    }
}

impl Record {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn disk(&self) -> MutexGuard<'_, ()> {
        self.disk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Say `error` once, until something works again.
    fn say(&self, what: &str, error: &ControlPlaneError) {
        if !std::mem::replace(&mut self.state().said, true) {
            eprintln!("[phone-hub] Could not {what} how servers are reached: {error}");
        }
    }

    fn follow(&self, switch: Switch) -> Result<(), ControlPlaneError> {
        {
            let state = self.state();
            if state.switch == switch && state.settled {
                return Ok(());
            }
        }
        let _disk = self.disk();
        {
            let mut state = self.state();
            if state.switch != switch || switch != Switch::On {
                state.boxes.clear();
                state.told = false;
                state.written = false;
                state.pending = false;
            }
            state.switch = switch;
            state.settled = false;
        }
        match switch {
            Switch::Unknown => {}
            Switch::Off => self.delete()?,
            Switch::On => self.load(),
        }
        let mut state = self.state();
        state.settled |= switch != Switch::On;
        state.said &= !state.settled;
        Ok(())
    }

    /// Take what the host before this one kept, unless the screen told it since.
    /// A file that could not be read for now is read the next time; one that is
    /// not good is replaced by what the screen tells next.
    fn load(&self) {
        // Let go of before deleting, which takes it.
        let owed = self.state().owed;
        if owed && let Err(error) = self.delete() {
            self.say("delete", &error);
            return;
        }
        // What a crash left of a file being written says where a server was.
        let swept = self.sweep();
        let kept = read(&self.directory.join(FILE));
        let mut state = self.state();
        let mut said = swept.err();
        match kept {
            Ok((boxes, whole)) => {
                state.settled = said.is_none();
                if !state.told {
                    state.boxes = boxes;
                    state.written = whole;
                }
            }
            Err(error) => {
                state.settled = said.is_none() && !matches!(error, ControlPlaneError::Io(_));
                said = Some(error);
            }
        }
        drop(state);
        if let Some(error) = said {
            self.say("read", &error);
        }
    }

    /// The writer: each change the screen told, until this closes.
    fn write_as_told(&self) {
        loop {
            {
                let mut state = self.state();
                while !state.pending && !state.closed {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if !state.pending {
                    return;
                }
            }
            self.write_pending();
        }
    }

    fn write_pending(&self) {
        let _disk = self.disk();
        let boxes = {
            let mut state = self.state();
            if !std::mem::take(&mut state.pending) {
                return;
            }
            state.boxes.clone()
        };
        let kept = if boxes.is_empty() {
            self.delete()
        } else {
            write(&self.directory.join(FILE), &boxes)
        };
        match kept {
            Ok(()) => {
                let mut state = self.state();
                state.written = !state.pending;
                state.owed = false;
                state.said = false;
            }
            Err(error) => {
                self.say("keep", &error);
                // The file says what was true before. The next host must not go
                // by that, so it finds none. The next sidebar tries again.
                let _ = self.delete();
            }
        }
    }

    /// Whether there is a folder here for this hub to keep anything in. A file,
    /// a link to another hub's home and another user's folder hold nothing of
    /// this one's.
    fn has_home(&self) -> Result<bool, ControlPlaneError> {
        match fs::symlink_metadata(&self.directory) {
            // SAFETY: geteuid has no preconditions.
            Ok(home) => Ok(home.is_dir() && home.uid() == unsafe { libc::geteuid() }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    /// Delete the file, and what a crash left of one being written. One that
    /// can't be deleted is owed, and emptied where that can be done: the next
    /// host does not know that it is owed.
    fn delete(&self) -> Result<(), ControlPlaneError> {
        if !self.has_home()? {
            self.state().owed = false;
            return Ok(());
        }
        let file = self.directory.join(FILE);
        let deleted = match fs::remove_file(&file) {
            Ok(()) => fs::File::open(&self.directory).and_then(|home| home.sync_all()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                let _ = empty(&file);
                Err(error)
            }
        };
        self.state().owed = deleted.is_err();
        let swept = self.sweep();
        deleted?;
        swept
    }

    fn sweep(&self) -> Result<(), ControlPlaneError> {
        if !self.has_home()? {
            return Ok(());
        }
        let mut swept = Ok(());
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(TEMPORARY_PREFIX)
                && let Err(error) = fs::remove_file(entry.path())
            {
                swept = Err(error.into());
            }
        }
        swept
    }
}

/// What the file keeps, nothing without one, and whether that is all it says:
/// a later version's entry this one can't read is left out. An error never
/// carries what the file holds.
fn read(path: &Path) -> Result<(Vec<BoxAccess>, bool), ControlPlaneError> {
    let Some(bytes) = private_record::read_bounded(path, MAX_FILE_BYTES)? else {
        return Ok((Vec::new(), true));
    };
    let file: ReadFile = serde_json::from_slice(&bytes)
        .map_err(|_| ControlPlaneError::Invalid("the record is not readable"))?;
    if file.box_access_version != VERSION {
        return Err(ControlPlaneError::Invalid("the record has another version"));
    }
    let said = file.boxes.len();
    let boxes: Vec<BoxAccess> = file
        .boxes
        .into_iter()
        .filter_map(|one| serde_json::from_value(one).ok())
        .collect();
    let whole = boxes.len() == said;
    Ok((boxes, whole))
}

/// Leave nothing in the file at `path`, never through a link.
fn empty(path: &Path) -> io::Result<()> {
    let file = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    file.set_len(0)?;
    file.sync_all()
}

fn write(path: &Path, boxes: &[BoxAccess]) -> Result<(), ControlPlaneError> {
    private_record::write(
        path,
        &KeptFile {
            box_access_version: VERSION,
            boxes,
        },
    )
}

#[cfg(test)]
#[path = "kept_boxes_tests.rs"]
mod tests;
