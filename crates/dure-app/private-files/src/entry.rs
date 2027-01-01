//! What stands at a path or behind an open file: which file it is, whose, and
//! who else may open it.
//!
//! macOS and Linux answer from the file's status (`stat`). Windows answers
//! from its access list, volume and file number, read through Hmux's private
//! storage, which also sets the lists of what this crate makes.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

/// One file, whatever its names: a second name (a hard link) has the same.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FileId {
    pub volume: u64,
    pub file: u128,
}

/// One file, folder or link, as it was when it was read.
#[derive(Clone, Debug)]
pub struct Entry {
    metadata: Metadata,
    #[cfg(windows)]
    facts: hmux_local_platform::private_storage::EntryFacts,
}

impl Entry {
    /// What stands at `path`. A link is read itself, not followed.
    ///
    /// # Errors
    /// When nothing is there or it cannot be read.
    pub fn at(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self {
            metadata: std::fs::symlink_metadata(path)?,
        });
        #[cfg(windows)]
        {
            refuse_a_stream(path)?;
            Self::read(
                path,
                &hmux_local_platform::private_storage::open_entry(path)?,
            )
        }
    }

    /// [`Self::at`], for what Dure keeps for this account alone. On Windows
    /// a program that runs with an administrator's rights can leave a file in
    /// Dure's folder that belongs to the Administrators group. This account
    /// becomes its owner here, where nothing but the owner is in the way: a
    /// plain file or folder with one name, that nobody else may open, in a
    /// folder nobody else may read or change. Anything else is answered as it is.
    ///
    /// # Errors
    /// As [`Self::at`].
    pub fn kept_at(path: &Path) -> io::Result<Self> {
        let entry = Self::at(path)?;
        #[cfg(windows)]
        if entry.only_lacks_its_owner() && Self::holds_only_ours(path) {
            // Where it fails, the person is told what to do, unless another
            // of Dure's programs did the same meanwhile.
            let _ = Self::take_from_administrators(path);
            return Self::at(path);
        }
        Ok(entry)
    }

    /// [`Self::kept_at`] for what another program can write anew without a list
    /// of its own, as Dure's command line on Windows does and a provider with
    /// its sign-in. Where its folder lets others read, so does the new file,
    /// until it is closed here: what is secret belongs in a closed folder.
    /// It is closed when nobody else can have changed it, and becomes this
    /// account's where the Administrators group had it; one that others can
    /// change stays as it is, for the caller to refuse.
    ///
    /// # Errors
    /// As [`Self::kept_at`].
    pub fn closed_at(path: &Path) -> io::Result<Self> {
        let entry = Self::kept_at(path)?;
        #[cfg(windows)]
        if !(entry.is_closed() && entry.owner_only())
            && entry.only_owner_changes()
            && path
                .parent()
                .is_some_and(|folder| Self::behind(folder).is_ok_and(|it| it.only_owner_changes()))
        {
            // Another of Dure's programs may do the same just now, so what
            // stands there afterwards counts.
            let _ = if entry.is_closed() {
                Self::take_from_administrators(path)
            } else {
                Self::close(path).and(Ok(()))
            };
            return Self::at(path);
        }
        Ok(entry)
    }

    /// Judges what it has open once more: whatever was put at `path` meanwhile,
    /// only such a file or folder changes hands.
    #[cfg(windows)]
    fn take_from_administrators(path: &Path) -> io::Result<()> {
        use hmux_local_platform::private_storage::{open_entry_to_own, own_entry};
        let file = open_entry_to_own(path)?;
        if Self::read(path, &file)?.only_lacks_its_owner() {
            own_entry(path, &file)?;
        }
        Ok(())
    }

    /// Lets nobody else open what stands at `path`, whatever its folder's
    /// own list says later. Whether that changed anything. A link stays as it
    /// is.
    ///
    /// # Errors
    /// Also for what another account owns or may change: it stays as it is.
    #[cfg(windows)]
    pub(crate) fn close(path: &Path) -> io::Result<bool> {
        use hmux_local_platform::private_storage::{close_entry, open_entry_to_close};
        if !Self::at(path)?.is_ours_to_close()? {
            return Ok(false);
        }
        let file = open_entry_to_close(path)?;
        // What is open is judged once more, whatever was put there meanwhile.
        let entry = Self::read(path, &file)?;
        if !entry.is_ours_to_close()? {
            return Ok(false);
        }
        if entry.metadata.is_dir() {
            Self::keep_what_others_may_change(path)?;
        }
        close_entry(path, &file)?;
        if Self::read(path, &file)?.only_lacks_its_owner() {
            // It is closed either way. Who needs the owner says what to do.
            let _ = Self::take_from_administrators(path);
        }
        Ok(true)
    }

    /// Closing `folder` ends what the entries in it took over from a folder they
    /// were moved from. One that others may change would then pass for this
    /// account's own, so it gets a list of its own first and stays as it is.
    /// What has one already takes nothing over, and neither does what is in it.
    /// Where this account can't change a list, Windows doesn't either.
    #[cfg(windows)]
    fn keep_what_others_may_change(folder: &Path) -> io::Result<()> {
        use hmux_local_platform::private_storage::{keep_entry_access, open_entry_to_close};
        let keep = |path: &Path| {
            let entry = Self::at(path)?;
            if entry.facts.own_list {
                return Ok(());
            }
            if entry.facts.others_may_write || entry.facts.others_may_write_inside {
                return Ok(keep_entry_access(path, &open_entry_to_close(path)?)?);
            }
            if entry.metadata.is_dir() && !entry.is_link() {
                return Self::keep_what_others_may_change(path);
            }
            Ok(())
        };
        for entry in std::fs::read_dir(folder)? {
            match keep(&entry?.path()) {
                Err(error)
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    return Err(error);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether nobody else may open it, whatever its folder's list says later.
    #[cfg(windows)]
    fn is_closed(&self) -> bool {
        self.facts.own_list && self.kept_from_others()
    }

    #[cfg(windows)]
    fn is_ours_to_close(&self) -> io::Result<bool> {
        if self.is_closed() || self.is_link() {
            return Ok(false);
        }
        if !self.is_this_accounts() {
            return Err(io::Error::other("another account owns it"));
        }
        // Somebody else may have written what is in it. Closed, it would pass
        // for this account's own.
        if self.facts.others_may_write_inside {
            return Err(io::Error::other("other accounts may change it"));
        }
        if self.metadata.is_file() && self.links() > 1 {
            return Err(io::Error::other("it has another name elsewhere"));
        }
        Ok(true)
    }

    #[cfg(windows)]
    fn only_lacks_its_owner(&self) -> bool {
        use hmux_local_platform::private_storage::PathOwner;
        let plain = self.metadata.is_dir() || (self.metadata.is_file() && self.links() == 1);
        plain
            && !self.is_link()
            && self.facts.owner == PathOwner::Administrators
            && self.kept_from_others()
    }

    /// Whether the folder `path` is in is this account's, and nobody else may
    /// read or change it. It can belong to the Administrators group itself: a
    /// program that runs with an administrator's rights makes folders too, and
    /// the group can change anything in any folder. A person's profile, where
    /// Dure's home is, belongs to Windows, which lets store apps pass through.
    #[cfg(windows)]
    fn holds_only_ours(path: &Path) -> bool {
        path.parent().is_some_and(|folder| {
            Self::at(folder).is_ok_and(|folder| {
                !folder.is_link()
                    && (folder.is_this_accounts() || folder.is_the_systems())
                    && !folder.others_may_open()
            })
        })
    }

    /// What `path` leads to, through any link.
    ///
    /// # Errors
    /// When a link leads nowhere or it cannot be read.
    pub fn behind(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self {
            metadata: std::fs::metadata(path)?,
        });
        #[cfg(windows)]
        Self::at(&std::fs::canonicalize(path)?)
    }

    /// What `file` has open, whatever its path names by now.
    ///
    /// # Errors
    /// When it cannot be read.
    pub fn of(file: &File) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self {
            metadata: file.metadata()?,
        });
        #[cfg(windows)]
        Self::read(Path::new("an open file"), file)
    }

    #[cfg(windows)]
    fn read(path: &Path, file: &File) -> io::Result<Self> {
        Ok(Self {
            metadata: file.metadata()?,
            facts: hmux_local_platform::private_storage::entry_facts(path, file)?,
        })
    }

    #[must_use]
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// A symbolic link, and on Windows also a junction or a mount point.
    #[must_use]
    pub fn is_link(&self) -> bool {
        self.metadata.file_type().is_symlink()
    }

    #[must_use]
    pub fn id(&self) -> FileId {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            FileId {
                volume: self.metadata.dev(),
                file: self.metadata.ino().into(),
            }
        }
        #[cfg(windows)]
        FileId {
            volume: self.facts.volume,
            file: self.facts.file,
        }
    }

    /// How many names (hard links) it has.
    #[must_use]
    pub fn links(&self) -> u64 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            self.metadata.nlink()
        }
        #[cfg(windows)]
        self.facts.links.into()
    }

    /// Whether this account owns it. On Windows the Administrators group
    /// counts too, by the rule the Dure home is kept by: what a program that
    /// runs as administrator makes can belong to the group.
    #[must_use]
    pub fn is_this_accounts(&self) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            // SAFETY: `geteuid` reads this process's effective user id and
            // cannot fail.
            self.metadata.uid() == unsafe { libc::geteuid() }
        }
        #[cfg(windows)]
        {
            use hmux_local_platform::private_storage::PathOwner;
            matches!(
                self.facts.owner,
                PathOwner::CurrentUser | PathOwner::Administrators
            )
        }
    }

    /// Whether the system owns it: root, or Windows itself.
    #[must_use]
    pub fn is_the_systems(&self) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            self.metadata.uid() == 0
        }
        #[cfg(windows)]
        {
            use hmux_local_platform::private_storage::PathOwner;
            self.facts.owner == PathOwner::LocalSystem
        }
    }

    /// Whether anyone but its owner and the system may change it, by its mode or
    /// its access list. Who owns it is a question of its own. On Windows the
    /// Administrators group and Windows' own installer don't count: they can
    /// change any program, as root can elsewhere.
    #[must_use]
    pub fn others_may_write(&self) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            self.metadata.mode() & 0o022 != 0
        }
        #[cfg(windows)]
        self.facts.others_may_write
    }

    /// [`Self::others_may_write`], or what is made in this folder from now on.
    #[cfg(windows)]
    #[must_use]
    pub fn others_may_write_inside(&self) -> bool {
        self.facts.others_may_write_inside
    }

    /// When it last changed in any way, its access included, in seconds from
    /// 1970 on and nanoseconds, as the file system stamped it: that clock can
    /// lag behind `SystemTime::now`.
    #[must_use]
    pub fn changed(&self) -> (i64, i64) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            (self.metadata.ctime(), self.metadata.ctime_nsec())
        }
        #[cfg(windows)]
        since_1970(self.facts.changed)
    }

    /// [`Self::changed`] in milliseconds.
    #[must_use]
    pub fn changed_unix_ms(&self) -> i64 {
        let (seconds, nanoseconds) = self.changed();
        seconds * 1000 + nanoseconds / 1_000_000
    }

    /// When its content was last written, in the same form.
    #[must_use]
    pub fn written(&self) -> (i64, i64) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            (self.metadata.mtime(), self.metadata.mtime_nsec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            since_1970(self.metadata.last_write_time() as i64)
        }
    }

    /// The device and the file in the numbers Node's `stat` gives for them. On
    /// Windows they are shorter than [`Self::id`], which tells files apart.
    #[must_use]
    pub fn node_id(&self) -> (u64, u64) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            (self.metadata.dev(), self.metadata.ino())
        }
        #[cfg(windows)]
        (self.facts.volume & u64::from(u32::MAX), self.facts.index)
    }

    /// Whether this account itself owns it and nobody else may open it: no
    /// access for its group or others, and on Windows an access list that
    /// names only this account, the system and the Administrators group, which
    /// can open any file, as root can elsewhere.
    #[must_use]
    pub fn owner_only(&self) -> bool {
        #[cfg(unix)]
        return crate::owner_only(&self.metadata);
        #[cfg(windows)]
        {
            use hmux_local_platform::private_storage::PathOwner;
            self.facts.owner == PathOwner::CurrentUser && self.kept_from_others()
        }
    }

    /// Whether nobody but this account can put anything into this folder, take
    /// it out or swap it. On Windows others may read the names in it: another
    /// program can let its own accounts read what is in the profile, and Dure's
    /// files keep lists of their own. Elsewhere this is [`Self::owner_only`].
    #[must_use]
    pub fn only_owner_changes(&self) -> bool {
        #[cfg(unix)]
        return self.owner_only();
        #[cfg(windows)]
        return self.is_this_accounts() && !self.others_may_write();
    }

    /// Whether its access list lets nobody else open it, whoever owns it.
    #[cfg(windows)]
    #[must_use]
    pub fn kept_from_others(&self) -> bool {
        use hmux_local_platform::private_storage::EntryAccess;
        self.facts.access == EntryAccess::OwnerOnly
    }

    /// Whether its access list lets another account read or change it, or what
    /// is made in it, by the rule for a folder a person chose
    /// (`WINDOWS_READ_OR_WRITE` in cli/lib/app-control-location.mjs).
    #[cfg(windows)]
    #[must_use]
    pub fn others_may_open(&self) -> bool {
        self.facts.others_may_open
    }

    /// What a person can do about an entry that is not [`Self::owner_only`],
    /// where the reason is one they can remove.
    #[must_use]
    pub fn way_out(&self) -> Option<&'static str> {
        #[cfg(unix)]
        return None;
        #[cfg(windows)]
        {
            use hmux_local_platform::private_storage::PathOwner;
            self.drive_way_out().or_else(|| {
                (self.facts.owner == PathOwner::Administrators && self.kept_from_others()).then_some(
                    "it belongs to the Administrators group, because a program running as administrator made it; make your account its owner under Properties, Security, Advanced",
                )
            })
        }
    }

    /// [`Self::way_out`] where the drive is the reason. Such a drive names no
    /// real owner either, so this comes before the owner is looked at.
    pub(crate) fn drive_way_out(&self) -> Option<&'static str> {
        #[cfg(unix)]
        return None;
        #[cfg(windows)]
        {
            use hmux_local_platform::private_storage::EntryAccess;
            (self.facts.access == EntryAccess::NoAccessLists).then_some(
                "its drive can't keep other accounts out; use a folder on a drive formatted with NTFS",
            )
        }
    }
}

/// Windows counts in steps of 100 nanoseconds from the year 1601 on.
#[cfg(windows)]
fn since_1970(steps: i64) -> (i64, i64) {
    const STEPS: i64 = 10_000_000;
    const SECONDS_TO_1970: i64 = 11_644_473_600;
    (
        steps.div_euclid(STEPS) - SECONDS_TO_1970,
        steps.rem_euclid(STEPS) * 100,
    )
}

/// Puts `source` in the place of `target` in one step, on the same drive.
///
/// On Windows a program that holds the old file open, such as a virus scanner,
/// keeps it in its place. That lasts a moment, for which this waits.
///
/// # Errors
/// The move's own error. `source` and `target` are as they were then.
pub fn replace_file(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let deadline = std::time::Instant::now() + HELD_WAIT;
        while std::time::Instant::now() < deadline {
            match std::fs::rename(source, target) {
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                    ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                moved => return moved,
            }
        }
    }
    std::fs::rename(source, target)
}

#[cfg(windows)]
const ERROR_ACCESS_DENIED: i32 = 5;
#[cfg(windows)]
const ERROR_SHARING_VIOLATION: i32 = 32;

/// How long [`replace_file`] waits for a program that holds the old file.
#[cfg(windows)]
const HELD_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Makes the names in `folder` last through a power cut.
///
/// # Errors
/// The system's, and on Windows `PermissionDenied` when `folder` is a link.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return File::open(folder)?.sync_all();
    #[cfg(windows)]
    {
        // The no-follow check reads the directory's attributes before
        // FlushFileBuffers uses its write access.
        open_without_following(folder, OpenOptions::new().read(true).write(true))?.sync_all()
    }
}

/// Open the file at `path` with `options`, never through a link and without
/// waiting on a pipe. `options` must not create: see
/// [`crate::create_private_file`].
///
/// # Errors
/// `PermissionDenied` when `path` is a link, also one that leads nowhere, or
/// on Windows names a stream of a file.
pub fn open_without_following(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|error| match error.raw_os_error() {
                Some(libc::ELOOP | libc::EMLINK) => refused("the file is a link"),
                _ => error,
            })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        /// Opens a link itself, which is then refused.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        /// Lets a folder be opened too, as it can be elsewhere.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        refuse_a_stream(path)?;
        let file = options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        if file.metadata()?.file_type().is_symlink() {
            return Err(refused("the file is a link"));
        }
        Ok(file)
    }
}

/// What was just made really keeps others out, which a drive without access
/// lists does not do.
#[cfg(windows)]
pub(crate) fn kept_private(made: io::Result<Entry>) -> io::Result<()> {
    let made = made?;
    if made.owner_only() {
        return Ok(());
    }
    Err(refused(
        made.way_out().unwrap_or("others may open what was made"),
    ))
}

pub(crate) fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why.to_string())
}

/// `file:stream` names a second content of `file`, which nothing that lists or
/// checks the file shows.
#[cfg(windows)]
pub(crate) fn refuse_a_stream(path: &Path) -> io::Result<()> {
    use std::path::Component;
    let named = path.components().any(|part| match part {
        Component::Normal(name) => name.as_encoded_bytes().contains(&b':'),
        _ => false,
    });
    if named {
        return Err(refused("the path names a stream of a file"));
    }
    Ok(())
}
