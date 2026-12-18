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
//! - once it is off ([`Switch::Off`]) memory is clear at once, the file is
//!   deleted right after, and nothing is kept until it is on again;
//! - starting over deletes the file before the broken home is set aside, where
//!   nothing would.
//!
//! # What the file may say
//!
//! A change makes the file [`Saved::Stale`] until the disk follows: what it says
//! is not to be gone by any more. A stale file is never read, only replaced or
//! deleted, again and again until that works. The next host can't know that a
//! file is stale, so one that can't be deleted is emptied. Only a file that can
//! be neither, such as one somebody locked, can be read by it.
//!
//! A backend from before this file knows nothing of it. One that hosts in
//! between leaves it as it was, until the screen publishes to this one again.
//!
//! # Who waits on the disk
//!
//! Neither what publishes, which the screen link calls under its own lock, nor
//! the hub as phones come and go. They say what should be, and a thread of its
//! own makes the disk follow. Only turning the hub off and starting over wait,
//! since they answer for what is on the disk.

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
    /// The home can't be read, so neither is known. Nothing is taken, and a
    /// file that is not stale waits until the home can be read again.
    Unknown,
}

/// What the file says, as far as this hub knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Saved {
    /// What the last host kept. It is read once this is on.
    Unread,
    /// What is in memory. There is no file where that is nothing.
    Current,
    /// What is not to be gone by any more.
    Stale,
}

pub(super) struct KeptBoxes {
    record: Arc<Record>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

struct Record {
    directory: PathBuf,
    /// Held by whoever makes the disk follow `state`, and taken before it.
    disk: Mutex<()>,
    /// Never held while anything waits on the disk.
    state: Mutex<State>,
    wake: Condvar,
}

struct State {
    switch: Switch,
    /// Nothing unless it is on.
    boxes: Vec<BoxAccess>,
    saved: Saved,
    /// Whether the file says more than this version could read of it, so that
    /// the next sidebar replaces it even where it tells the same.
    more: bool,
    /// Counts what was said, so whoever worked on the disk sees that something
    /// else was said meanwhile.
    change: u64,
    /// The writer has something to do.
    awake: bool,
    closed: bool,
    /// Whether a failure was said since the last thing that worked.
    said: bool,
}

impl State {
    fn turn(&mut self, switch: Switch) {
        if self.switch == switch {
            return;
        }
        self.saved = match (switch, self.saved) {
            (Switch::Off, _) => Saved::Stale,
            // What it says is as good as what is in memory, and is read again.
            (Switch::Unknown, Saved::Current) => Saved::Unread,
            (_, saved) => saved,
        };
        self.switch = switch;
        self.boxes.clear();
        self.more = false;
        self.change += 1;
    }

    /// Whether the disk is not as it should be.
    fn owes_the_disk(&self) -> bool {
        !matches!(
            (self.switch, self.saved),
            (_, Saved::Current) | (Switch::Unknown, Saved::Unread)
        )
    }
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
                boxes: Vec::new(),
                saved: Saved::Unread,
                more: false,
                change: 0,
                awake: false,
                closed: false,
                said: false,
            }),
            wake: Condvar::new(),
        });
        let writer = std::thread::Builder::new()
            .name("phone-hub-kept-boxes".to_string())
            .spawn({
                let record = Arc::clone(&record);
                move || record.run()
            })
            .inspect_err(|error| {
                eprintln!("[phone-hub] Could not start keeping how servers are reached: {error}");
            })
            .ok();
        Self {
            record,
            writer: Mutex::new(writer),
        }
    }

    /// It is `switch` now. Memory follows at once and the disk right after.
    /// Saying the same again tries again what did not work.
    pub(super) fn tend(&self, switch: Switch) {
        let mut state = self.record.state();
        if state.closed {
            return;
        }
        state.turn(switch);
        if state.owes_the_disk() {
            self.record.wake_writer(&mut state);
        }
    }

    /// [`Self::tend`], once the disk followed too, or why it could not.
    pub(super) fn follow(&self, switch: Switch) -> Result<(), ControlPlaneError> {
        self.record.state().turn(switch);
        self.record.settle()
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
        if !self.record.has_home()? {
            return Err(refused);
        }
        let opened = fs::Permissions::from_mode(0o700);
        fs::set_permissions(&self.record.directory, opened).map_err(|_| refused)?;
        self.follow(Switch::Off)
    }

    /// The screen published a sidebar whose remote boxes are reached by
    /// `boxes`: they are all there is from now on.
    pub(super) fn publish(&self, boxes: Vec<BoxAccess>) {
        let mut state = self.record.state();
        let known = state.boxes == boxes && state.saved == Saved::Current && !state.more;
        if state.switch != Switch::On || state.closed || known {
            return;
        }
        state.boxes = boxes;
        state.saved = Saved::Stale;
        state.more = false;
        state.change += 1;
        self.record.wake_writer(&mut state);
    }

    /// Make the disk follow a last time and stop. Before the host lock goes:
    /// nothing here touches the disk after that.
    pub(super) fn close(&self) {
        {
            let mut state = self.record.state();
            if std::mem::replace(&mut state.closed, true) {
                return;
            }
            self.record.wake_writer(&mut state);
        }
        let writer = self
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        // What no thread did, and once more what did not work.
        self.record.settle_or_say();
    }

    #[cfg(test)]
    pub(super) fn boxes(&self) -> Vec<BoxAccess> {
        self.record.state().boxes.clone()
    }

    /// Until the disk followed what was said so far, where it can.
    #[cfg(test)]
    pub(super) fn flush(&self) {
        let _ = self.record.settle();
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

    fn wake_writer(&self, state: &mut State) {
        state.awake = true;
        self.wake.notify_one();
    }

    /// The writer, until this closes.
    fn run(&self) {
        loop {
            {
                let mut state = self.state();
                while !state.awake {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                if state.closed {
                    return;
                }
                state.awake = false;
            }
            self.settle_or_say();
        }
    }

    /// [`Self::settle`], saying a failure once until something works again.
    fn settle_or_say(&self) {
        if let Err(error) = self.settle() {
            self.say(&error);
        }
    }

    fn say(&self, error: &ControlPlaneError) {
        let said = std::mem::replace(&mut self.state().said, true);
        if !said {
            eprintln!("[phone-hub] Could not keep how servers are reached as it is now: {error}");
        }
    }

    /// Make the disk follow what was said, also what is said meanwhile.
    fn settle(&self) -> Result<(), ControlPlaneError> {
        let _disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let (switch, saved, boxes, change) = {
                let state = self.state();
                if !state.owes_the_disk() {
                    return Ok(());
                }
                let boxes = state.boxes.clone();
                (state.switch, state.saved, boxes, state.change)
            };
            let read = if switch == Switch::On && saved == Saved::Unread {
                Some(self.load()?)
            } else if boxes.is_empty() {
                self.delete()?;
                None
            } else {
                self.write(&boxes)?;
                None
            };
            let mut state = self.state();
            if state.change != change {
                continue;
            }
            state.saved = Saved::Current;
            state.said = false;
            if let Some((boxes, whole)) = read {
                state.boxes = boxes;
                state.more = !whole;
            }
        }
    }

    /// Whether there is a folder here for this hub to keep anything in. A file,
    /// a link to another hub's home and another user's folder are not this
    /// hub's to read or to change.
    fn has_home(&self) -> Result<bool, ControlPlaneError> {
        match fs::symlink_metadata(&self.directory) {
            // SAFETY: geteuid has no preconditions.
            Ok(home) => Ok(home.is_dir() && home.uid() == unsafe { libc::geteuid() }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn require_home(&self) -> Result<(), ControlPlaneError> {
        if self.has_home()? {
            return Ok(());
        }
        Err(ControlPlaneError::Invalid(
            "the phone hub's home is not a folder of its own",
        ))
    }

    /// What the last host kept, and whether that is all the file says. One that
    /// is not good counts as nothing, and the next sidebar replaces it. Fails
    /// for one that can't be read for now.
    fn load(&self) -> Result<(Vec<BoxAccess>, bool), ControlPlaneError> {
        self.require_home()?;
        // What a crash left of a file being written says where a server was.
        if let Err(error) = self.sweep() {
            self.say(&error);
        }
        match read(&self.directory.join(FILE)) {
            // A link is none of this hub's, as a file others can read is.
            Err(ControlPlaneError::Io(error)) if error.raw_os_error() != Some(libc::ELOOP) => {
                Err(error.into())
            }
            Err(error) => {
                self.say(&error);
                Ok((Vec::new(), false))
            }
            read => read,
        }
    }

    fn write(&self, boxes: &[BoxAccess]) -> Result<(), ControlPlaneError> {
        self.require_home()?;
        let file = KeptFile {
            box_access_version: VERSION,
            boxes,
        };
        private_record::write(&self.directory.join(FILE), &file).inspect_err(|_| {
            // What it says is stale, and the next host can't know that.
            let _ = self.delete();
        })
    }

    /// Delete the file, and what a crash left of one being written. One that
    /// can't be deleted is emptied where that can be done.
    fn delete(&self) -> Result<(), ControlPlaneError> {
        if !self.has_home()? {
            return Ok(());
        }
        let file = self.directory.join(FILE);
        let deleted = match fs::remove_file(&file) {
            Ok(()) => {
                // It is gone for everybody now, whether or not this works.
                let _ = fs::File::open(&self.directory).and_then(|home| home.sync_all());
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                let _ = empty(&file);
                Err(error)
            }
        };
        let swept = self.sweep();
        deleted?;
        swept
    }

    fn sweep(&self) -> Result<(), ControlPlaneError> {
        let mut swept = Ok(());
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with(TEMPORARY_PREFIX)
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
    let told = file.boxes.len();
    let boxes: Vec<BoxAccess> = file
        .boxes
        .into_iter()
        .filter_map(|one| serde_json::from_value(one).ok())
        .collect();
    let whole = boxes.len() == told;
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

#[cfg(test)]
#[path = "kept_boxes_tests.rs"]
mod tests;
