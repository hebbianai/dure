//! One file of what this hub keeps for its phones (#1246, #2485): in memory, and
//! in the hub's home for the next host.
//!
//! It is kept only while a phone may use it ([`Switch::On`]):
//!
//! - each new value replaces the last whole, in memory at once and in the file
//!   right after;
//! - once it is off ([`Switch::Off`]) memory is clear at once, the file is
//!   deleted right after, and nothing is kept until it is on again.
//!
//! # What the file may say
//!
//! A change makes the file [`Saved::Stale`] until the disk follows: what it says
//! is not to be gone by any more. Where something a little older is still good
//! ([`Kept::OLDER_IS_GOOD`]), the file is [`Saved::Older`] instead while this is
//! on. A stale file is never read, only replaced or deleted, again and again
//! until that works. The next host can't know that a file is stale, so one that
//! can't be deleted is emptied. Only a file that can be neither, such as one
//! somebody locked, can be read by it.
//!
//! # Who waits on the disk
//!
//! Neither what tells a new value, which the screen link calls under its own
//! lock, nor the hub as phones come and go. They say what should be, and a
//! thread of its own makes the disk follow. Only turning the hub off, starting
//! over and beginning to host wait, since they answer for what is on the disk.

use crate::backend_log::event::{FileStep, OwnFile};
use crate::backend_log::record_file_failed;
use crate::{ControlPlaneError, private_record};
use dure_private_files::Entry;
use std::fs;
use std::io;
#[cfg(all(test, unix))]
use std::os::unix::fs::MetadataExt as _;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// What one such file keeps.
pub(super) trait Kept: Clone + PartialEq + Send + 'static {
    /// The file's name in the hub's home.
    const FILE: &'static str;
    /// What it is, as the backend's log names it.
    const LOGGED_AS: OwnFile;
    /// The largest file read.
    const MAX_FILE_BYTES: u64;
    /// Whether what was told before may still be gone by where what was told
    /// since could not be written. Never once it is off.
    const OLDER_IS_GOOD: bool;

    /// Nothing to keep: there is no file for it.
    fn nothing() -> Self;

    /// What a file says, and whether that is all of it: what a later version
    /// wrote and this one can't read is left out. The reason it is not good
    /// never carries what it holds.
    fn read(file: &[u8]) -> Result<(Self, bool), &'static str>;

    fn write(&self) -> serde_json::Result<Vec<u8>>;
}

/// Whether this hub may keep anything for its phones: while it is on, and a
/// phone is there to use it or may still pair.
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
    /// What was told before, which is good until the file says what is in memory
    /// ([`Kept::OLDER_IS_GOOD`]).
    Older,
    /// What is not to be gone by any more.
    Stale,
}

/// Told what the last host kept, once it is read.
type Heard<T> = Box<dyn Fn(&T) + Send + Sync>;

pub(super) struct KeptFile<T: Kept> {
    record: Arc<Record<T>>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

struct Record<T> {
    directory: PathBuf,
    heard: Heard<T>,
    /// Held by whoever makes the disk follow `state`, and taken before it.
    disk: Mutex<()>,
    /// Never held while anything waits on the disk.
    state: Mutex<State<T>>,
    wake: Condvar,
}

struct State<T> {
    switch: Switch,
    /// Nothing unless it is on.
    value: T,
    saved: Saved,
    /// Whether the file says more than this version could read of it, so that
    /// the next value replaces it even where it is the same.
    more: bool,
    /// Counts what was said, so whoever worked on the disk sees that something
    /// else was said meanwhile.
    change: u64,
    /// The writer has something to do.
    awake: bool,
    closed: bool,
}

impl<T: Kept> State<T> {
    fn turn(&mut self, switch: Switch) {
        if self.switch == switch {
            return;
        }
        self.saved = match (switch, self.saved) {
            (Switch::Off, _) => Saved::Stale,
            // What it says is as good as what is in memory, and is read again.
            (Switch::Unknown, Saved::Current | Saved::Older) => Saved::Unread,
            (_, saved) => saved,
        };
        self.switch = switch;
        self.value = T::nothing();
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

impl<T: Kept> KeptFile<T> {
    /// For the hub's home at `directory`. It reads nothing until it hears
    /// whether it is on. `heard` is told what it then read.
    pub(super) fn new(directory: &Path, heard: Heard<T>) -> Self {
        let record = Arc::new(Record {
            directory: directory.to_path_buf(),
            heard,
            disk: Mutex::default(),
            state: Mutex::new(State {
                switch: Switch::Unknown,
                value: T::nothing(),
                saved: Saved::Unread,
                more: false,
                change: 0,
                awake: false,
                closed: false,
            }),
            wake: Condvar::new(),
        });
        let writer = std::thread::Builder::new()
            .name("phone-hub-kept-file".to_string())
            .spawn({
                let record = Arc::clone(&record);
                move || record.run()
            })
            .inspect_err(|error| {
                record_file_failed(T::LOGGED_AS, FileStep::Create, error);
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
        // Only Unix can reopen a read-only home by restoring its mode.
        #[cfg(windows)]
        return self.follow(Switch::Off);
        #[cfg(unix)]
        {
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
    }

    /// `value` is all there is from now on, while it is on.
    pub(super) fn tell(&self, value: T) {
        let mut state = self.record.state();
        let known = state.value == value && state.saved == Saved::Current && !state.more;
        if state.switch != Switch::On || state.closed || known {
            return;
        }
        state.value = value;
        state.saved = if T::OLDER_IS_GOOD && state.saved != Saved::Stale {
            Saved::Older
        } else {
            Saved::Stale
        };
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
        let _ = self.record.settle();
    }

    /// What is kept now, or nothing while it is off or not read yet.
    pub(super) fn value(&self) -> T {
        self.record.state().value.clone()
    }

    /// Nothing here touches the disk while this is held.
    #[cfg(test)]
    pub(super) fn hold_disk(&self) -> MutexGuard<'_, ()> {
        self.record
            .disk
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Until the disk followed what was said so far, where it can.
    #[cfg(test)]
    pub(super) fn flush(&self) {
        let _ = self.record.settle();
    }
}

impl<T: Kept> Drop for KeptFile<T> {
    fn drop(&mut self) {
        self.close();
    }
}

impl<T: Kept> Record<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake_writer(&self, state: &mut State<T>) {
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
            let _ = self.settle();
        }
    }

    /// Make the disk follow what was said, also what is said meanwhile. The
    /// step that fails is in the backend's log.
    fn settle(&self) -> Result<(), ControlPlaneError> {
        let failed =
            |step| move |error: &ControlPlaneError| record_file_failed(T::LOGGED_AS, step, error);
        let _disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let (switch, saved, value, change) = {
                let mut state = self.state();
                if !state.owes_the_disk() {
                    if !state.closed {
                        state.awake = false;
                    }
                    return Ok(());
                }
                let value = state.value.clone();
                (state.switch, state.saved, value, state.change)
            };
            let read = if switch == Switch::On && saved == Saved::Unread {
                Some(self.load().inspect_err(failed(FileStep::Read))?)
            } else if value == T::nothing() {
                self.delete().inspect_err(failed(FileStep::Remove))?;
                None
            } else {
                self.write(&value).inspect_err(|error| {
                    failed(FileStep::Write)(error);
                    if saved == Saved::Stale {
                        // The next host can't know that it is.
                        let _ = self.delete();
                    }
                })?;
                None
            };
            let mut state = self.state();
            if state.change != change {
                continue;
            }
            state.saved = Saved::Current;
            if let Some((value, whole)) = read {
                (self.heard)(&value);
                state.value = value;
                state.more = !whole;
            }
        }
    }

    /// Whether there is a folder here for this hub to keep anything in. A file,
    /// a link to another hub's home and another user's folder are not this
    /// hub's to read or to change.
    fn has_home(&self) -> Result<bool, ControlPlaneError> {
        Ok(is_own_folder(&self.directory)?)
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
    /// is not good counts as nothing, and the next value replaces it. Fails
    /// for one that can't be read for now.
    fn load(&self) -> Result<(T, bool), ControlPlaneError> {
        self.require_home()?;
        // What a crash left of a file being written.
        if let Err(error) = self.sweep() {
            record_file_failed(T::LOGGED_AS, FileStep::Remove, &error);
        }
        let path = self.directory.join(T::FILE);
        match read(&path) {
            // A link is none of this hub's, as a file others can read is.
            Err(ControlPlaneError::Io(error)) if !is_link_error(&error, &path) => Err(error.into()),
            Err(error) => {
                record_file_failed(T::LOGGED_AS, FileStep::Read, &error);
                Ok((T::nothing(), false))
            }
            read => read,
        }
    }

    fn write(&self, value: &T) -> Result<(), ControlPlaneError> {
        self.require_home()?;
        let mut file = value
            .write()
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        file.push(b'\n');
        private_record::write_bytes(&self.directory.join(T::FILE), &file)
    }

    /// Delete the file, and what a crash left of one being written. One that
    /// can't be deleted is emptied where that can be done.
    fn delete(&self) -> Result<(), ControlPlaneError> {
        if !self.has_home()? {
            return Ok(());
        }
        let file = self.directory.join(T::FILE);
        let deleted = match fs::remove_file(&file) {
            Ok(()) => {
                // It is gone for everybody now, whether or not this works.
                let _ = private_record::sync_directory(&self.directory);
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

    /// Deletes the temporary files that `private_record` replaces it through.
    fn sweep(&self) -> Result<(), ControlPlaneError> {
        let temporary = T::FILE.replace(".json", ".tmp-");
        let mut swept = Ok(());
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with(&temporary)
                && let Err(error) = fs::remove_file(entry.path())
            {
                swept = Err(error.into());
            }
        }
        swept
    }
}

/// What the file at `path` keeps, nothing without one, and whether that is all
/// it says.
fn read<T: Kept>(path: &Path) -> Result<(T, bool), ControlPlaneError> {
    match private_record::read_bounded(path, T::MAX_FILE_BYTES)? {
        None => Ok((T::nothing(), true)),
        Some(file) => T::read(&file).map_err(ControlPlaneError::Invalid),
    }
}

/// Whether `directory` is a folder of this user's, and no link to one.
pub(super) fn is_own_folder(directory: &Path) -> io::Result<bool> {
    match Entry::at(directory) {
        Ok(home) => Ok(home.metadata().is_dir()
            && !home.is_link()
            && home.is_this_accounts()
            && (cfg!(unix) || home.owner_only())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn is_link_error(error: &io::Error, path: &Path) -> bool {
    #[cfg(unix)]
    {
        let _ = path;
        error.raw_os_error() == Some(libc::ELOOP)
    }
    // Windows has one answer for a link and for a file that can't be read.
    #[cfg(windows)]
    {
        error.kind() == io::ErrorKind::PermissionDenied
            && Entry::at(path).is_ok_and(|entry| entry.is_link())
    }
}

/// Leave nothing in the file at `path`, never through a link.
pub(super) fn empty(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let file = {
        let file =
            dure_private_files::open_without_following(path, fs::OpenOptions::new().write(true))?;
        if !private_record::private_file(&Entry::of(&file)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file
    };
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt as _;
    #[cfg(unix)]
    let file = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    file.set_len(0)?;
    file.sync_all()
}

#[cfg(test)]
#[path = "kept_file_tests.rs"]
mod tests;
