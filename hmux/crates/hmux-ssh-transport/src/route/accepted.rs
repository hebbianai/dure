//! The host keys a person accepted in Dure, as a file more than one process
//! changes.
//!
//! The app adds a key once a person accepted it, and takes it back. Any process
//! that logs in to a Host with these keys also takes one out, once the person's
//! own files hold a key for the name ([`AcceptedKeys::retire_superseded`]).
//!
//! One writer at a time, across processes: a change happens under the lock file,
//! after reading the file again, and lands by a rename.
//!
//! What is trusted never waits for a change here. While the person's own files
//! hold a key for a name, theirs are the only ones that count for it
//! ([`super::trusted`]), also where the file can't be locked or written.

use super::known_host::KnownHost;
use super::trusted::{forget_known_host_lookups, superseded_in_dure};
use fs2::FileExt as _;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long taking a key out waits for another process that changes the folder.
const RETIRE_WAIT: Duration = Duration::from_secs(2);
/// The largest file read back.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Dure's folder of SSH trust, `<Dure home>/ssh`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedKeys {
    dir: PathBuf,
}

/// Held while one process changes what is in the folder.
#[derive(Debug)]
pub struct AcceptedKeysLock {
    dir: PathBuf,
    _lock: File,
}

impl AcceptedKeys {
    /// Those in the folder `dir`.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The keys, as a known_hosts file.
    #[must_use]
    pub fn known_hosts(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }

    /// Takes the lock every change in the folder happens under, and waits for
    /// it. The folder is the app's to make.
    pub fn lock(&self) -> io::Result<AcceptedKeysLock> {
        let lock = self.lock_file()?;
        lock.lock_exclusive()?;
        Ok(self.locked(lock))
    }

    /// [`Self::lock`], waiting no longer than `limit`: a connection goes on
    /// without it, also while the process that holds it is stopped.
    fn lock_within(&self, limit: Duration) -> io::Result<AcceptedKeysLock> {
        let lock = self.lock_file()?;
        let until = Instant::now() + limit;
        loop {
            match lock.try_lock_exclusive() {
                Ok(()) => return Ok(self.locked(lock)),
                Err(error)
                    if error.raw_os_error() != fs2::lock_contended_error().raw_os_error() =>
                {
                    return Err(error);
                }
                Err(error) if Instant::now() >= until => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    fn lock_file(&self) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        owner_only(&mut options);
        options.open(self.dir.join(".lock"))
    }

    fn locked(&self, lock: File) -> AcceptedKeysLock {
        AcceptedKeysLock {
            dir: self.dir.clone(),
            _lock: lock,
        }
    }

    /// Takes the keys accepted in Dure for `known_host` out of the file once the
    /// person's own files hold a key for its name: they never fill a gap again
    /// when theirs goes. Answers whether any went.
    ///
    /// Called before the keys are read for a connection. Where it fails, theirs
    /// still are the only keys for that connection, and the next one tries it
    /// again.
    pub fn retire_superseded(&self, known_host: &KnownHost) -> io::Result<bool> {
        if !superseded_in_dure(known_host).unwrap_or(false) {
            return Ok(false);
        }
        let locked = self.lock_within(RETIRE_WAIT)?;
        // Again under the lock, with the files as they are now.
        match superseded_in_dure(known_host) {
            Ok(true) => locked.retire(&known_host.entry),
            _ => Ok(false),
        }
    }
}

impl AcceptedKeysLock {
    fn path(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }

    /// The file's bytes as they are now, `None` where there is no file.
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let path = self.path();
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            let too_large = format!("{} is larger than Dure reads", path.display());
            return Err(io::Error::new(io::ErrorKind::InvalidData, too_large));
        }
        Ok(Some(bytes))
    }

    /// Makes `bytes` the whole file, by a rename, owner-only.
    fn replace(&self, bytes: &[u8]) -> io::Result<()> {
        let mut file = tempfile::Builder::new()
            .prefix(".write-")
            .tempfile_in(&self.dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.path()).map_err(|error| error.error)?;
        // What was looked up in the file before is read again.
        forget_known_host_lookups();
        Ok(())
    }

    /// Takes every line filed under exactly `name` out of the file. Answers
    /// whether a line went.
    pub fn retire(&self, name: &str) -> io::Result<bool> {
        let Some(bytes) = self.read()? else {
            return Ok(false);
        };
        let text = String::from_utf8_lossy(&bytes);
        let (gone, kept): (Vec<&str>, Vec<&str>) = text
            .lines()
            .partition(|line| line.split_whitespace().next() == Some(name));
        if gone.is_empty() {
            return Ok(false);
        }
        let kept: String = kept.iter().flat_map(|line| [*line, "\n"]).collect();
        self.replace(kept.as_bytes())?;
        Ok(true)
    }
}

#[cfg(unix)]
fn owner_only(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt as _;
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
}

#[cfg(not(unix))]
fn owner_only(_options: &mut OpenOptions) {}

#[cfg(all(test, unix))]
mod tests;
