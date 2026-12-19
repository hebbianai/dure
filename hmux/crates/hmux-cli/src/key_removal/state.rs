use super::{Connections, connection};
use fs2::FileExt;
use hmux_client::local_boot_identity;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const RECORD: &str = "key-removal.json";
const LOCK_PREFIX: &str = "gateways-";

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Removal {
    count: u64,
    boot: String,
    ticks: u64,
}

impl Removal {
    fn precedes(&self, boot: &str, started: u64) -> bool {
        self.boot != boot || self.ticks < started
    }
}

fn directory(home: &Path) -> io::Result<PathBuf> {
    let dir = home.join(".hmux");
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&dir)?;
    Ok(dir)
}

fn read(dir: &Path) -> io::Result<Option<Removal>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(RECORD))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 1024 {
        return Err(io::Error::other("expected a small regular file"));
    }
    let removal: Removal = serde_json::from_reader(file.take(1025)).map_err(io::Error::other)?;
    if removal.count == 0
        || uuid::Uuid::parse_str(&removal.boot)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != removal.boot)
    {
        return Err(io::Error::other("invalid key removal record"));
    }
    Ok(Some(removal))
}

fn lock_file(dir: &Path, count: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(format!("{LOCK_PREFIX}{count}")))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other("expected a private gateway lock file"));
    }
    Ok(file)
}

/// Called with the authorized_keys lock still held, after the rename.
pub(crate) fn raise(home: &Path, deadline: Instant) -> Connections {
    match publish(home, deadline) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("hmux: could not check phone connections: {error}");
            Connections::Unchecked
        }
    }
}

fn publish(home: &Path, deadline: Instant) -> io::Result<Connections> {
    let dir = directory(home)?;
    let previous = read(&dir)?.map_or(0, |r| r.count);
    let removal = Removal {
        count: previous
            .checked_add(1)
            .ok_or_else(|| io::Error::other("removal count overflow"))?,
        boot: local_boot_identity()?,
        ticks: connection::now()?,
    };
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(&mut file, &removal)?;
    file.as_file().sync_all()?;
    file.persist(dir.join(RECORD))?;

    // Include locks left behind by a previous timeout. All share one deadline.
    let mut result = Connections::Ended;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let Some(count) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(LOCK_PREFIX))
            .and_then(|number| number.parse::<u64>().ok())
            .filter(|count| *count < removal.count)
        else {
            continue;
        };
        if entry.file_name().to_str() != Some(&format!("{LOCK_PREFIX}{count}")) {
            continue;
        }
        let lock = lock_file(&dir, count)?;
        match crate::pairing::authorized_keys::lock_until(&lock, deadline) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                return Ok(Connections::Pending);
            }
            Err(error) => return Err(error),
        }
        if lock.metadata()?.len() != 0 {
            result = Connections::Unchecked;
        }
        fs::remove_file(entry.path())?;
    }
    if result == Connections::Ended && connection::other_gateway_binary()? {
        return Ok(Connections::Unchecked);
    }
    Ok(result)
}

struct Gateway {
    dir: PathBuf,
    mine: Option<Removal>,
    lock: File,
    connection: Option<Arc<connection::Connection>>,
}

impl Gateway {
    fn join(dir: PathBuf, connection: Option<Arc<connection::Connection>>) -> io::Result<Self> {
        let mine = read(&dir)?;
        let lock = lock_file(&dir, mine.as_ref().map_or(0, |r| r.count))?;
        FileExt::try_lock_shared(&lock)?;
        let gateway = Self {
            dir,
            mine,
            lock,
            connection,
        };
        // A channel can be new on a connection that predates this count.
        if let Some(removal) = &gateway.mine {
            let boot = local_boot_identity()?;
            if !gateway
                .connection
                .as_ref()
                .is_some_and(|c| removal.precedes(&boot, c.connection_started()))
            {
                gateway.end("cannot confirm the SSH connection started after key removal");
            }
        }
        // Close the race between reading the count and acquiring its lock.
        gateway.check();
        Ok(gateway)
    }

    fn check(&self) {
        match read(&self.dir) {
            Ok(current) if current == self.mine => {}
            Ok(_) => self.end("a phone key was removed"),
            Err(error) => self.end(&format!("could not read the key removal count: {error}")),
        }
    }

    fn end(&self, reason: &str) -> ! {
        if !self
            .connection
            .as_deref()
            .is_some_and(connection::Connection::end)
        {
            // Mark this count before releasing the shared lock.
            let _ = self.lock.set_len(1);
        }
        finish(reason)
    }
}

fn finish(reason: &str) -> ! {
    // Report on stderr only if it can take the diagnostic now.
    let mut stderr = libc::pollfd {
        fd: libc::STDERR_FILENO,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: poll reads and updates exactly one descriptor entry.
    if unsafe { libc::poll(&mut stderr, 1, 0) } == 1 && stderr.revents & libc::POLLOUT != 0 {
        let message = format!("hmux: mobile-gateway: {reason}\n");
        // SAFETY: message stays alive for this one best-effort write.
        unsafe {
            libc::write(stderr.fd, message.as_ptr().cast(), message.len());
        }
    }
    // A peer may have stopped reading while another thread owns stdout.
    // SAFETY: only the dedicated gateway process exits. The kernel closes
    // its attach socket and releases its count lock even with blocked I/O.
    unsafe { libc::_exit(1) }
}

#[derive(Clone, Default)]
pub(crate) struct Watch(Option<Arc<Gateway>>);

impl Watch {
    pub(crate) fn start() -> Self {
        let connection = connection::Connection::own().map(Arc::new);
        let joined = dirs::home_dir()
            .ok_or_else(|| io::Error::other("no home directory"))
            .and_then(|home| directory(&home))
            .and_then(|dir| Gateway::join(dir, connection.clone()));
        let gateway = match joined {
            Ok(gateway) => Arc::new(gateway),
            Err(error) => {
                if let Some(connection) = connection {
                    connection.end();
                }
                finish(&format!("could not check the key removal count: {error}"));
            }
        };
        let idle = Arc::clone(&gateway);
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(2));
                idle.check();
            }
        });
        Self(Some(gateway))
    }

    pub(crate) fn check(&self) {
        if let Some(gateway) = &self.0 {
            gateway.check();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_same_tick_is_earlier_and_a_new_boot_has_no_earlier_connections() {
        let removal = Removal {
            count: 7,
            boot: "first".into(),
            ticks: 10,
        };
        assert!(!removal.precedes("first", 9));
        assert!(!removal.precedes("first", 10));
        assert!(removal.precedes("first", 11));
        assert!(removal.precedes("second", 1));
    }

    #[test]
    fn only_a_missing_record_starts_at_zero() {
        let home = tempfile::tempdir().unwrap();
        let dir = directory(home.path()).unwrap();
        assert_eq!(read(&dir).unwrap(), None);
        for invalid in ["", "{}", r#"{"count":2,"boot":"unknown","ticks":4}"#] {
            fs::write(dir.join(RECORD), invalid).unwrap();
            assert!(read(&dir).is_err());
            assert_eq!(raise(home.path(), Instant::now()), Connections::Unchecked);
            assert_eq!(fs::read_to_string(dir.join(RECORD)).unwrap(), invalid);
        }
    }

    #[test]
    fn one_deadline_covers_a_stalled_gateway_even_across_removals() {
        let home = tempfile::tempdir().unwrap();
        let dir = directory(home.path()).unwrap();
        let lock = lock_file(&dir, 0).unwrap();
        FileExt::lock_shared(&lock).unwrap();
        for count in [1, 2] {
            let start = Instant::now();
            let deadline = start + Duration::from_millis(40);
            assert_eq!(raise(home.path(), deadline), Connections::Pending);
            assert!(Instant::now() >= deadline && start.elapsed() < Duration::from_secs(1));
            assert_eq!(read(&dir).unwrap().unwrap().count, count);
        }
        drop(lock);
        assert_eq!(raise(home.path(), Instant::now()), Connections::Ended);
        let mode = fs::metadata(dir.join(RECORD)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
