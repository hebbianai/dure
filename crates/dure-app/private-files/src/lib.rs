//! Saving the files a person hands to an agent, privately.
//!
//! A message's files go to a folder only its owner can read (`0700`), each
//! file `0600` and never written over another. On Windows both have an access
//! list that names only this account and the system ([`Entry`]). Either the folder is created
//! for the message and never reused, its files numbered
//! ([`PrivateFiles::create`]); or it is a folder kept for a conversation or a
//! task, its files keeping the person's own names, a taken name getting the
//! next free one ([`PrivateFiles::in_folder`], [`names`]). A message is
//! written whole or not at all: a file that fails takes the message's files
//! with it, and a folder created for the message alone. So does a message
//! dropped before it is kept, on any path out of its caller.
//!
//! Each file is written under a hidden name of its own ([`PARTIAL_PREFIX`])
//! and only then given its name, so a name never holds part of a file. The
//! start-time pass (`tighten`, on macOS and Linux) removes partial files a
//! writer that stopped left behind.
//!
//! [`LeftFolders`] removes the temporary folders another writer left the same
//! way: the backend client's, which hold what one `ssh` is started with.
//!
//! # Who uses it
//!
//! - The desktop app (`src-tauri/src/dropped_files.rs`): a paste or drop
//!   into a terminal, and the files a person attaches in a composer or Quick
//!   dispatch (`chat-attachments/`, `quick-dispatch/`).
//! - The phone hubs, for the pictures a person attaches on the phone
//!   (`dure-phone-hub`'s `prompt_images`, #1749) or pastes into a session's
//!   terminal there (`dure-hub-conversation`'s `paste`, #1779), and to read
//!   the file that names another push service ([`read_owned_file`], #660).
//! - The backend and its browser engine, for the folders and files they keep
//!   to this account ([`ensure_owner_subdirectory`]).
//! - `hmux mobile-gateway`, for a picture pasted into a terminal on a server
//!   the phone reaches over SSH (#1779).
//!
//! All keep the same limits per message ([`MAX_FILES`], [`MAX_BYTES`]), and
//! [`PrivateFiles::add`] enforces them, so no caller writes a message past
//! them. Those that save what a phone sent also keep the disk's floor
//! ([`FREE_SPACE_FLOOR`]). Where a message's folder lives, and who may send one, is the
//! caller's to decide.

mod account_folder;
#[cfg(windows)]
mod close;
mod entry;
mod folder_link;
mod left_folders;
pub mod names;
mod open_under;
mod owned_read;
mod owner_only;
mod space;
#[cfg(unix)]
mod tighten;
#[cfg(all(test, windows))]
mod windows_tests;

use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use account_folder::is_this_accounts_folder;
#[cfg(windows)]
pub use close::{Closed, close_entries};
pub use entry::{Entry, FileId, open_without_following, replace_file, sync_folder};
pub use folder_link::{folder_link_leads_to, link_folder, unlink_folder};
pub use left_folders::LeftFolders;
pub use names::{
    MAX_FILE_NAME_BYTES, MAX_STORED_NAME_BYTES, check_file_name, check_file_names, safe_file_name,
    stored_file_name,
};
pub use open_under::{open_owned_file_judged, open_owned_file_under};
pub use owned_read::read_owned_file;
#[cfg(unix)]
pub use owner_only::owner_only;
pub use owner_only::{
    NotOwnerOnly, assert_only_owner_writes, assert_owner_directory, assert_owner_regular_file,
    ensure_owner_subdirectory,
};
pub use space::{FREE_SPACE_FLOOR, free_space, has_room_for, leaves_the_floor};
#[cfg(unix)]
pub use tighten::{Tightened, tighten};

/// The most files one message carries.
pub const MAX_FILES: usize = 5;
/// The most bytes one message's files carry together.
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// What a file is called while it is written, before it takes its name. A
/// writer that stopped partway leaves only such a hidden name behind.
pub const PARTIAL_PREFIX: &str = ".dure-partial-";
/// How a paste's folder is named in the system's temporary folder
/// ([`PrivateFiles::for_a_paste`]).
pub const PASTE_FOLDER_PREFIX: &str = "agent-ide-drop-";

/// Where the folders of pastes and drops into a terminal on this computer
/// are made: the system's temporary folder.
#[must_use]
pub fn paste_root() -> PathBuf {
    std::env::temp_dir()
}
/// How many free names a kept folder tries for a taken one.
const MAX_FREE_NAME_TRIES: usize = 1000;

static NEXT_NAME: AtomicU64 = AtomicU64::new(0);

/// A name no other writer in this process or another holds now.
fn unique_suffix() -> String {
    let sequence = NEXT_NAME.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos:x}-{sequence:x}", std::process::id())
}

/// Create `path` as a new directory only its owner can read: `0700`, and on
/// Windows an access list set as it is made, which what is made in it later
/// inherits.
///
/// # Errors
/// When it exists already or cannot be created, and on Windows when its drive
/// can't keep other accounts out. Nothing is left then.
pub fn create_private_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    {
        entry::refuse_a_stream(path)?;
        hmux_local_platform::private_storage::create_new_directory(path)?;
        entry::kept_private(Entry::at(path)).inspect_err(|_| {
            let _ = fs::remove_dir(path);
        })
    }
}

/// Create `path` and any missing folder above it, each new one private; one
/// that exists keeps its mode.
///
/// # Errors
/// When one of them can't be created.
pub fn create_private_folders(path: &Path) -> std::io::Result<()> {
    let missing: Vec<&Path> = path
        .ancestors()
        .take_while(|folder| !folder.as_os_str().is_empty() && !folder.is_dir())
        .collect();
    for folder in missing.into_iter().rev() {
        match create_private_directory(folder) {
            Err(error) if !folder.is_dir() => return Err(error),
            // Made here, or by another writer meanwhile.
            _ => {}
        }
    }
    Ok(())
}

fn folder_not_made(error: std::io::Error) -> String {
    format!("dropped_files_directory_create_failed: {error}")
}

/// Create a new private directory under `root` whose name starts with
/// `prefix`, never one that exists: an existing name is passed over, not
/// opened.
///
/// # Errors
/// When no new directory could be created.
pub fn create_unique_directory(root: &Path, prefix: &str) -> Result<PathBuf, String> {
    unique_directory(root, prefix, create_private_directory)
}

/// As [`create_unique_directory`], to prepare files that then take their place
/// in `root` itself. On Windows a file's access list comes from the folder it
/// is made in and stays with it, so this folder has what `root` hands on to
/// new folders, not a private one.
///
/// # Errors
/// When no new directory could be created.
pub fn create_unique_staging_directory(root: &Path, prefix: &str) -> Result<PathBuf, String> {
    #[cfg(unix)]
    return create_unique_directory(root, prefix);
    #[cfg(windows)]
    unique_directory(root, prefix, |path| fs::create_dir(path))
}

fn unique_directory(
    root: &Path,
    prefix: &str,
    create: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<PathBuf, String> {
    for _ in 0..32 {
        let path = root.join(format!("{prefix}{}", unique_suffix()));
        match create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("dropped_files_directory_create_failed: {error}"));
            }
        }
    }
    Err("dropped_files_directory_collision: could not allocate a unique directory".to_string())
}

/// Create `path` as a new file only its owner can read: `0600`, and on Windows
/// an access list set as it is made.
///
/// # Errors
/// As [`create_private_directory`].
pub fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(windows)]
    {
        entry::refuse_a_stream(path)?;
        let file = hmux_local_platform::private_storage::create_new_file(path)?;
        match entry::kept_private(Entry::of(&file)) {
            Ok(()) => Ok(file),
            Err(error) => {
                drop(file);
                let _ = fs::remove_file(path);
                Err(error)
            }
        }
    }
}

/// Write `data` whole under a hidden name in `folder`, to be linked to its
/// name. Removed on any failure.
fn write_partial(folder: &Path, data: &[u8]) -> Result<PathBuf, String> {
    let partial = folder.join(format!("{PARTIAL_PREFIX}{}", unique_suffix()));
    let written = create_private_file(&partial)
        .map_err(|error| format!("dropped_file_create_failed: {error}"))
        .and_then(|mut file| {
            file.write_all(data)
                .map_err(|error| format!("dropped_file_write_failed: {error}"))?;
            file.sync_all()
                .map_err(|error| format!("dropped_file_sync_failed: {error}"))
        });
    match written {
        Ok(()) => Ok(partial),
        Err(error) => {
            let _ = fs::remove_file(&partial);
            Err(error)
        }
    }
}

/// How a message's files are named in their folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// `<n>-<sanitized name>`, in a folder of the message's own.
    Numbered,
    /// The person's own names, in a folder that may hold earlier messages'.
    Kept,
}

/// One message's files, written one at a time into their folder. Kept with
/// [`Self::keep`]; removed with [`Self::discard`], or when dropped unkept.
#[derive(Debug)]
pub struct PrivateFiles {
    directory: PathBuf,
    names: Names,
    paths: Vec<PathBuf>,
    bytes: usize,
    kept: bool,
}

impl PrivateFiles {
    /// A new private folder for one message, under `root` with a name that
    /// starts with `prefix`, its files named `<n>-<sanitized name>`
    /// ([`stored_file_name`]), so two of one name stay apart. A missing
    /// `root`, and any folder above it, is created private too.
    ///
    /// # Errors
    /// When the folder cannot be created.
    pub fn create(root: &Path, prefix: &str) -> Result<Self, String> {
        create_private_folders(root).map_err(folder_not_made)?;
        Ok(Self {
            directory: create_unique_directory(root, prefix)?,
            names: Names::Numbered,
            paths: Vec::new(),
            bytes: 0,
            kept: false,
        })
    }

    /// A new private folder for one paste or drop into a terminal on this
    /// computer, in the system's temporary folder ([`PASTE_FOLDER_PREFIX`]),
    /// which the system clears in its own time. A paste is no message of a
    /// conversation, so nothing shows it again and nothing keeps it longer.
    ///
    /// # Errors
    /// As [`Self::create`].
    pub fn for_a_paste() -> Result<Self, String> {
        Self::create(&paste_root(), PASTE_FOLDER_PREFIX)
    }

    /// Write into `directory`, a folder kept for a conversation or a task,
    /// under the person's own names ([`check_file_name`]); a name already
    /// taken there gets the next free one (`shot-2.png`,
    /// [`names::numbered_name`]). The folder is created private if missing
    /// (with any folder above it). One that exists must be a real folder this
    /// account owns, and is made private, except on Windows, where the files
    /// alone are. It is never removed by a message.
    /// Paths are given through the folder's canonical path.
    ///
    /// # Errors
    /// When the folder cannot be created, is a link or not a folder, or
    /// belongs to another account.
    pub fn in_folder(directory: &Path) -> Result<Self, String> {
        create_private_folders(directory).map_err(folder_not_made)?;
        keep_folder_private(directory)?;
        let directory = fs::canonicalize(directory)
            .map_err(|error| format!("dropped_files_destination_invalid: {error}"))?;
        Ok(Self {
            directory,
            names: Names::Kept,
            paths: Vec::new(),
            bytes: 0,
            kept: false,
        })
    }

    /// Write the message's next file, after those already written, within
    /// the message's limits. On an error nothing of this file is left, and
    /// the caller decides whether the message goes on.
    ///
    /// # Errors
    /// When the message would pass [`MAX_FILES`] or [`MAX_BYTES`], the name
    /// is refused or (in a message's own folder) taken, or the file cannot be
    /// written.
    pub fn add(&mut self, file_name: &str, data: &[u8]) -> Result<&Path, String> {
        if self.paths.len() >= MAX_FILES {
            return Err(format!(
                "dropped_files_count_limit: at most {MAX_FILES} files are allowed"
            ));
        }
        let bytes = self
            .bytes
            .checked_add(data.len())
            .filter(|bytes| *bytes <= MAX_BYTES)
            .ok_or_else(|| "dropped_files_total_limit: files exceed 50 MiB combined".to_string())?;
        let first = match self.names {
            Names::Numbered => stored_file_name(self.paths.len(), file_name),
            Names::Kept => {
                check_file_name(file_name)?;
                file_name.to_string()
            }
        };
        let partial = write_partial(&self.directory, data)?;
        let named = self.link_to_a_free_name(&partial, file_name, first);
        let _ = fs::remove_file(&partial);
        let path = named?;
        self.bytes = bytes;
        self.paths.push(path);
        Ok(self.paths.last().expect("just pushed"))
    }

    /// Give the written file its name: `first`, or in a kept folder the next
    /// free one. A taken name is never written over.
    fn link_to_a_free_name(
        &self,
        partial: &Path,
        file_name: &str,
        first: String,
    ) -> Result<PathBuf, String> {
        let tries = match self.names {
            Names::Numbered => 1,
            Names::Kept => MAX_FREE_NAME_TRIES,
        };
        let mut name = first;
        for attempt in 1..=tries {
            if attempt > 1 {
                name = names::numbered_name(file_name, attempt);
                check_file_name(&name)?;
            }
            let path = self.directory.join(&name);
            match fs::hard_link(partial, &path) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("dropped_file_create_failed: {error}")),
            }
        }
        Err(format!("dropped_file_destination_exists: {file_name}"))
    }

    /// Write a whole message: every file, or none of them. In a kept folder
    /// every name is checked first, so a message with a refused name writes
    /// nothing.
    ///
    /// # Errors
    /// As [`Self::add`], for the first file that fails.
    pub fn write_all<'a>(
        mut self,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<Vec<PathBuf>, String> {
        let files: Vec<_> = files.into_iter().collect();
        let refused = match self.names {
            Names::Kept => files
                .iter()
                .find_map(|(name, _)| check_file_name(name).err()),
            Names::Numbered => None,
        };
        if let Some(error) = refused {
            self.discard();
            return Err(error);
        }
        for (file_name, data) in files {
            self.add(file_name, data)?;
        }
        Ok(self.keep())
    }

    /// The message's folder.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The files written so far, in order.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Keep the message's files where they are.
    #[must_use]
    pub fn keep(mut self) -> Vec<PathBuf> {
        self.kept = true;
        std::mem::take(&mut self.paths)
    }

    /// Remove the files this message wrote, and a folder created for it
    /// alone ([`Self::create`]): what dropping it unkept does. A kept folder
    /// stays with its other files.
    pub fn discard(self) {
        drop(self);
    }
}

impl Drop for PrivateFiles {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
        if self.names == Names::Numbered {
            let _ = fs::remove_dir(&self.directory);
        }
    }
}

/// A kept folder that exists: a real folder (not a link) this account owns,
/// with its group and other bits cleared through a handle opened without
/// following a link.
#[cfg(unix)]
fn keep_folder_private(directory: &Path) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let invalid =
        |detail: &dyn std::fmt::Display| format!("dropped_files_destination_invalid: {detail}");
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(directory)
        .map_err(|error| invalid(&error))?;
    let metadata = folder.metadata().map_err(|error| invalid(&error))?;
    // SAFETY: reads this process's effective user id.
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(invalid(&"the folder belongs to another account"));
    }
    let mode = metadata.mode() & 0o7777;
    if mode & 0o077 != 0 {
        folder
            .set_permissions(fs::Permissions::from_mode(mode & !0o077))
            .map_err(|error| invalid(&error))?;
    }
    Ok(())
}

/// A kept folder that exists: a real folder (not a link) this account owns.
/// Its access list stays as it is, since each file written there has its own.
#[cfg(windows)]
fn keep_folder_private(directory: &Path) -> Result<(), String> {
    let invalid =
        |detail: &dyn std::fmt::Display| format!("dropped_files_destination_invalid: {detail}");
    let folder = Entry::at(directory).map_err(|error| invalid(&error))?;
    if folder.is_link() || !folder.metadata().is_dir() {
        return Err(invalid(&"destination is not a directory"));
    }
    if !folder.is_this_accounts() {
        return Err(invalid(&"the folder belongs to another account"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whichever way its caller leaves, a message it did not keep is gone.
    #[test]
    fn a_message_dropped_unkept_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
        files.add("shot.png", b"png").unwrap();
        let directory = files.directory().to_owned();
        drop(files);
        assert!(!directory.exists());

        let left = std::panic::catch_unwind(|| {
            let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
            files.add("shot.png", b"png").unwrap();
            let directory = files.directory().to_owned();
            std::panic::panic_any(directory);
        })
        .unwrap_err();
        assert!(!left.downcast_ref::<PathBuf>().unwrap().exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

        let mut files = PrivateFiles::create(root.path(), "phone-").unwrap();
        files.add("shot.png", b"png").unwrap();
        let kept = files.keep();
        assert!(kept[0].is_file());

        // In a kept folder only this message's files go.
        let folder = root.path().join("conversation");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("earlier.png"), b"earlier").unwrap();
        let mut files = PrivateFiles::in_folder(&folder).unwrap();
        files.add("shot.png", b"png").unwrap();
        drop(files);
        assert_eq!(
            fs::read_dir(&folder).unwrap().count(),
            1,
            "only the earlier file stays"
        );
        assert!(folder.join("earlier.png").is_file());
    }

    #[test]
    fn a_message_is_private_and_keeps_order_and_distinct_duplicate_names() {
        let root = tempfile::tempdir().unwrap();
        let paths = PrivateFiles::create(&root.path().join("attachments"), "phone-")
            .unwrap()
            .write_all([
                ("same name.txt", b"first".as_slice()),
                ("same name.txt", b"second".as_slice()),
            ])
            .unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"first");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"second");
        assert_ne!(paths[0], paths[1]);
        let directory = paths[0].parent().unwrap();
        assert!(
            directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("phone-")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(directory), 0o700);
            assert_eq!(mode(&paths[0]), 0o600);
            // The root it made for them is private too.
            assert_eq!(mode(&root.path().join("attachments")), 0o700);
        }
    }

    #[test]
    fn each_message_gets_a_new_directory() {
        let root = tempfile::tempdir().unwrap();
        let first = PrivateFiles::create(root.path(), "phone-").unwrap();
        let second = PrivateFiles::create(root.path(), "phone-").unwrap();
        assert_ne!(first.directory(), second.directory());
    }

    #[test]
    fn a_message_that_fails_late_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let files = PrivateFiles::create(root.path(), "phone-").unwrap();
        let directory = files.directory().to_path_buf();
        // Something already holds the second file's name.
        fs::create_dir(directory.join(stored_file_name(1, "second.txt"))).unwrap();
        let written = files.write_all([
            ("first.txt", b"first".as_slice()),
            ("second.txt", b"second".as_slice()),
        ]);
        assert!(
            written
                .unwrap_err()
                .starts_with("dropped_file_destination_exists:")
        );
        assert!(!directory.join(stored_file_name(0, "first.txt")).exists());
    }

    /// A conversation's folder is reused: its files keep the person's names,
    /// beside earlier ones, and are private.
    #[test]
    fn a_kept_folder_takes_the_next_message_beside_the_last() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("chat-attachments").join("conversation-1");
        let first = PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([("shot 1.png", b"one".as_slice())])
            .unwrap();
        let second = PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([("notes.txt", b"two".as_slice())])
            .unwrap();
        assert_eq!(first[0].file_name().unwrap(), "shot 1.png");
        assert_eq!(fs::read(&first[0]).unwrap(), b"one");
        assert_eq!(fs::read(&second[0]).unwrap(), b"two");
        assert_eq!(first[0].parent(), second[0].parent());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&folder), 0o700);
            assert_eq!(mode(&root.path().join("chat-attachments")), 0o700);
            assert_eq!(mode(&second[0]), 0o600);
        }
    }

    /// A name taken in a kept folder gets the next free one, and nothing
    /// there is written over; a name that is not one writes nothing.
    #[test]
    fn a_kept_folder_gives_a_taken_name_the_next_free_one() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        let first = PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([("shot.png", b"first".as_slice())])
            .unwrap();
        let again = PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([
                ("shot.png", b"second".as_slice()),
                ("shot.png", b"third".as_slice()),
            ])
            .unwrap();
        assert_eq!(first, [folder.canonicalize().unwrap().join("shot.png")]);
        let names: Vec<_> = again
            .iter()
            .map(|path| path.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["shot-2.png", "shot-3.png"]);
        assert_eq!(fs::read(folder.join("shot.png")).unwrap(), b"first");
        assert_eq!(fs::read(folder.join("shot-3.png")).unwrap(), b"third");
        for name in [
            "../escape.png",
            "..",
            "a\nb",
            " spaced.png",
            ".dure-partial-x",
        ] {
            let written = PrivateFiles::in_folder(&folder)
                .unwrap()
                .write_all([("fine.png", b"x".as_slice()), (name, b"y".as_slice())]);
            assert!(
                written
                    .unwrap_err()
                    .starts_with("dropped_file_name_invalid:"),
                "{name:?}"
            );
        }
        assert!(!folder.join("fine.png").exists());
        assert!(!root.path().join("escape.png").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_folder_must_be_a_private_folder_of_this_account() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        PrivateFiles::in_folder(&folder).unwrap();
        assert_eq!(
            fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
        // A link in its place is refused, whatever it points to.
        let target = root.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        let linked = root.path().join("conversation-2");
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        assert!(
            PrivateFiles::in_folder(&linked)
                .unwrap_err()
                .starts_with("dropped_files_destination_invalid:")
        );
    }

    /// A refused message leaves a kept folder, even one it made, for the
    /// conversation's other messages.
    #[test]
    fn a_refused_message_leaves_a_kept_folder() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        let written = PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([("a.png", b"x".as_slice()), ("../b.png", b"y".as_slice())]);
        assert!(written.is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }

    /// Nothing but the files themselves is left in their folder: no hidden
    /// name a file was written under.
    #[test]
    fn leaves_no_partial_file_behind() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        PrivateFiles::in_folder(&folder)
            .unwrap()
            .write_all([("a.png", b"x".as_slice()), ("b.png", b"y".as_slice())])
            .unwrap();
        let mut names: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["a.png", "b.png"]);
    }

    #[test]
    fn keeps_a_message_within_its_limits() {
        let root = tempfile::tempdir().unwrap();
        let mut files = PrivateFiles::create(root.path(), "x-").unwrap();
        for index in 0..MAX_FILES {
            files.add(&format!("{index}.png"), b"x").unwrap();
        }
        assert!(
            files
                .add("one-more.png", b"x")
                .unwrap_err()
                .starts_with("dropped_files_count_limit:")
        );
        assert_eq!(files.paths().len(), MAX_FILES);
        files.discard();

        let mut files = PrivateFiles::create(root.path(), "x-").unwrap();
        files.add("most.bin", &vec![0; MAX_BYTES - 1]).unwrap();
        assert!(
            files
                .add("over.bin", b"ab")
                .unwrap_err()
                .starts_with("dropped_files_total_limit:")
        );
        let directory = files.directory().to_path_buf();
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        files.discard();
        assert!(!directory.exists());
    }

    /// A name someone placed where the next directory would go is passed
    /// over, never written into.
    #[test]
    fn an_existing_directory_is_never_reused() {
        let root = tempfile::tempdir().unwrap();
        let created = create_unique_directory(root.path(), "phone-").unwrap();
        fs::write(created.join("planted"), b"x").unwrap();
        let next = create_unique_directory(root.path(), "phone-").unwrap();
        assert_ne!(created, next);
        assert_eq!(fs::read_dir(&next).unwrap().count(), 0);
    }
}
