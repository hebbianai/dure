//! Saving the files a person hands to an agent, privately.
//!
//! A message's files go to a folder only its owner can read (`0700`), each
//! file created new (`create_new`, never over another) and `0600`. Either
//! the folder is created for the message and never reused, its files named
//! by their place and a sanitized form of their name ([`FileNames::Numbered`],
//! [`PrivateFiles::create`]); or it is a folder kept for a conversation,
//! created private if missing, its files keeping the person's own names
//! ([`FileNames::Kept`], [`PrivateFiles::in_folder`]). A message is written
//! whole or not at all: a file that fails takes the message's files with it,
//! and a folder the message created.
//!
//! [`tighten`] makes a tree of such files private again where something left
//! them open.
//!
//! # Who uses it
//!
//! - The desktop app (`src-tauri/src/dropped_files.rs`): a paste or drop
//!   into a terminal, and the files a person attaches in a composer or Quick
//!   dispatch (`chat-attachments/`, `quick-dispatch/`).
//! - The phone hubs, for the pictures a person attaches on the phone
//!   (`dure-phone-hub`'s `prompt_images`, #1749).
//!
//! All keep the same limits per message ([`MAX_FILES`], [`MAX_BYTES`]), and
//! [`PrivateFiles::add`] enforces them, so no caller writes a message past
//! them. Where a message's folder lives, and who may send one, is the
//! caller's to decide.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The most files one message carries.
pub const MAX_FILES: usize = 5;
/// The most bytes one message's files carry together.
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// The longest name a person's file may have, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// The longest sanitized name a stored file keeps, in bytes.
pub const MAX_STORED_NAME_BYTES: usize = 160;

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// `file_name` with nothing but letters, digits, `.`, `-` and `_`, cut to
/// [`MAX_STORED_NAME_BYTES`]: no path, quote or shell syntax survives.
#[must_use]
pub fn safe_file_name(file_name: &str) -> String {
    let mut safe = String::new();
    for character in file_name.chars() {
        let replacement = if character.is_alphanumeric()
            || character == '.'
            || character == '-'
            || character == '_'
        {
            character
        } else {
            '_'
        };
        if safe.len() + replacement.len_utf8() > MAX_STORED_NAME_BYTES {
            break;
        }
        safe.push(replacement);
    }
    if safe.is_empty() {
        "file".to_string()
    } else {
        safe
    }
}

/// The name the `index`th file of a message is stored under, so two files of
/// one name stay apart.
#[must_use]
pub fn stored_file_name(index: usize, file_name: &str) -> String {
    format!("{index}-{}", safe_file_name(file_name))
}

/// Check that `file_name` names one file in a folder, as a person gave it:
/// not empty or longer than [`MAX_FILE_NAME_BYTES`], not `.` or `..`, no
/// `/` and no control character.
///
/// # Errors
/// When it is not such a name.
pub fn check_file_name(file_name: &str) -> Result<(), String> {
    if file_name.is_empty()
        || file_name.len() > MAX_FILE_NAME_BYTES
        || file_name == "."
        || file_name == ".."
        || file_name.contains('/')
        || file_name.chars().any(char::is_control)
    {
        return Err(format!("dropped_file_name_invalid: {file_name:?}"));
    }
    Ok(())
}

/// Create `path` as a new directory only its owner can read (`0700` on Unix).
///
/// # Errors
/// When it exists already or cannot be created.
pub fn create_private_directory(path: &Path) -> std::io::Result<()> {
    private_directory_builder().create(path)
}

/// A `0700` directory builder (on Unix).
fn private_directory_builder() -> fs::DirBuilder {
    #[cfg(unix)]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    builder
}

/// Create `path` and any missing folder above it, each new one private; one
/// that exists keeps its mode. Whether `path` itself was created.
fn create_private_folders(path: &Path) -> Result<bool, String> {
    let existed = path.is_dir();
    let mut builder = private_directory_builder();
    builder
        .recursive(true)
        .create(path)
        .map_err(|error| format!("dropped_files_directory_create_failed: {error}"))?;
    Ok(!existed)
}

/// Create a new private directory under `root` whose name starts with
/// `prefix`, never one that exists: an existing name is passed over, not
/// opened.
///
/// # Errors
/// When no new directory could be created.
pub fn create_unique_directory(root: &Path, prefix: &str) -> Result<PathBuf, String> {
    for _ in 0..32 {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = root.join(format!(
            "{prefix}{}-{nanos:x}-{sequence:x}",
            std::process::id()
        ));
        match create_private_directory(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("dropped_files_directory_create_failed: {error}"));
            }
        }
    }
    Err("dropped_files_directory_collision: could not allocate a unique directory".to_string())
}

/// Create `path` as a new file only its owner can read (`0600` on Unix).
///
/// # Errors
/// When it exists already or cannot be created.
pub fn create_private_file(path: &Path) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// How a message's files are named in their folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileNames {
    /// `<n>-<sanitized name>` ([`stored_file_name`]), in a folder of the
    /// message's own: two files of one name stay apart.
    Numbered,
    /// The person's own names ([`check_file_name`]), in a folder that may
    /// hold earlier messages' files. A name that repeats in the message or is
    /// taken already is refused before anything is written.
    Kept,
}

/// One message's files, written one at a time into their folder. Kept with
/// [`Self::keep`], or removed with [`Self::discard`].
#[derive(Debug)]
pub struct PrivateFiles {
    directory: PathBuf,
    names: FileNames,
    /// This message created its folder, so a discard takes the folder too.
    created: bool,
    paths: Vec<PathBuf>,
    bytes: usize,
}

impl PrivateFiles {
    /// A new private folder for one message, under `root` with a name that
    /// starts with `prefix`, its files [`FileNames::Numbered`]. A missing
    /// `root`, and any folder above it, is created private too.
    ///
    /// # Errors
    /// When the folder cannot be created.
    pub fn create(root: &Path, prefix: &str) -> Result<Self, String> {
        create_private_folders(root)?;
        Ok(Self {
            directory: create_unique_directory(root, prefix)?,
            names: FileNames::Numbered,
            created: true,
            paths: Vec::new(),
            bytes: 0,
        })
    }

    /// Write into `directory`, a folder kept for a conversation or a task:
    /// created private if missing (with any folder above it), reused as it
    /// is otherwise. Paths are given through the folder's canonical path.
    ///
    /// # Errors
    /// When the folder cannot be created or is not a folder.
    pub fn in_folder(directory: &Path, names: FileNames) -> Result<Self, String> {
        let created = create_private_folders(directory)?;
        let directory = fs::canonicalize(directory)
            .map_err(|error| format!("dropped_files_destination_invalid: {error}"))?;
        if !directory.is_dir() {
            return Err(
                "dropped_files_destination_invalid: destination is not a directory".to_string(),
            );
        }
        Ok(Self {
            directory,
            names,
            created,
            paths: Vec::new(),
            bytes: 0,
        })
    }

    /// Where the `index`th file named `file_name` goes.
    fn path_for(&self, file_name: &str) -> Result<PathBuf, String> {
        match self.names {
            FileNames::Numbered => Ok(self
                .directory
                .join(stored_file_name(self.paths.len(), file_name))),
            FileNames::Kept => {
                check_file_name(file_name)?;
                Ok(self.directory.join(file_name))
            }
        }
    }

    /// Write the message's next file, after those already written, within
    /// the message's limits. On an error nothing of this file is left, and
    /// the caller decides whether the message goes on.
    ///
    /// # Errors
    /// When the message would pass [`MAX_FILES`] or [`MAX_BYTES`], the name
    /// is refused, or the file cannot be written.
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
        let path = self.path_for(file_name)?;
        let mut file = create_private_file(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("dropped_file_destination_exists: {file_name}")
            } else {
                format!("dropped_file_create_failed: {error}")
            }
        })?;
        let written = file
            .write_all(data)
            .map_err(|error| format!("dropped_file_write_failed: {error}"))
            .and_then(|()| {
                file.sync_all()
                    .map_err(|error| format!("dropped_file_sync_failed: {error}"))
            });
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        self.bytes = bytes;
        self.paths.push(path);
        Ok(self.paths.last().expect("just pushed"))
    }

    /// Write a whole message: every file, or none of them. With
    /// [`FileNames::Kept`] the names are checked first, so a message whose
    /// name repeats or is taken writes nothing.
    ///
    /// # Errors
    /// As [`Self::add`], for the first file that fails.
    pub fn write_all<'a>(
        mut self,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<Vec<PathBuf>, String> {
        let files: Vec<_> = files.into_iter().collect();
        if let Err(error) = self.check_kept_names(&files) {
            self.discard();
            return Err(error);
        }
        for (file_name, data) in files {
            if let Err(error) = self.add(file_name, data) {
                self.discard();
                return Err(error);
            }
        }
        Ok(self.keep())
    }

    /// The person's names in a kept folder: each a name, none repeated, none
    /// taken already.
    fn check_kept_names(&self, files: &[(&str, &[u8])]) -> Result<(), String> {
        if self.names != FileNames::Kept {
            return Ok(());
        }
        let mut names = std::collections::HashSet::with_capacity(files.len());
        for (name, _) in files {
            check_file_name(name)?;
            if !names.insert(*name) {
                return Err(format!("dropped_file_name_duplicate: {name}"));
            }
            if fs::symlink_metadata(self.directory.join(name)).is_ok() {
                return Err(format!("dropped_file_destination_exists: {name}"));
            }
        }
        Ok(())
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
    pub fn keep(self) -> Vec<PathBuf> {
        self.paths
    }

    /// Remove the files this message wrote, and its folder if it created it.
    /// A kept folder's earlier files stay.
    pub fn discard(self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
        if self.created {
            let _ = fs::remove_dir(&self.directory);
        }
    }
}

/// What [`tighten`] changed and could not change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tightened {
    pub folders: usize,
    pub files: usize,
    /// Entries whose mode could not be read or set.
    pub failed: usize,
}

/// Make the tree under `root` private again: each folder `0700`, each file
/// `0600`, those already so left alone. Links are not followed, and
/// anything but a folder or a plain file is left as it is. Nothing is done
/// off Unix, or when `root` is missing.
#[must_use]
pub fn tighten(root: &Path) -> Tightened {
    let mut tightened = Tightened::default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                tightened.failed += usize::from(path != root);
                continue;
            };
            let (mode, count) = if metadata.is_dir() {
                (0o700, &mut tightened.folders)
            } else if metadata.is_file() {
                (0o600, &mut tightened.files)
            } else {
                continue;
            };
            if metadata.permissions().mode() & 0o777 != mode {
                match fs::set_permissions(&path, fs::Permissions::from_mode(mode)) {
                    Ok(()) => *count += 1,
                    Err(_) => {
                        tightened.failed += 1;
                        continue;
                    }
                }
            }
            if metadata.is_dir() {
                match fs::read_dir(&path) {
                    Ok(entries) => pending.extend(entries.flatten().map(|entry| entry.path())),
                    Err(_) => tightened.failed += 1,
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = root;
    tightened
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names_preserve_unicode_and_remove_path_or_shell_syntax() {
        assert_eq!(
            stored_file_name(2, "../hello world-한글'$(x).txt"),
            "2-.._hello_world-한글___x_.txt"
        );
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(
            safe_file_name(&"가".repeat(100)).len(),
            MAX_STORED_NAME_BYTES / 3 * 3
        );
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
        let first = PrivateFiles::in_folder(&folder, FileNames::Kept)
            .unwrap()
            .write_all([("shot 1.png", b"one".as_slice())])
            .unwrap();
        let second = PrivateFiles::in_folder(&folder, FileNames::Kept)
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

    /// Nothing of a message whose name is taken or repeats is written, and
    /// the folder's earlier files stay.
    #[test]
    fn a_kept_folder_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        PrivateFiles::in_folder(&folder, FileNames::Kept)
            .unwrap()
            .write_all([("shot.png", b"first".as_slice())])
            .unwrap();
        for (files, error) in [
            (
                vec![("new.png", b"x".as_slice()), ("shot.png", b"y".as_slice())],
                "dropped_file_destination_exists:",
            ),
            (
                vec![("a.png", b"x".as_slice()), ("a.png", b"y".as_slice())],
                "dropped_file_name_duplicate:",
            ),
            (
                vec![("../escape.png", b"x".as_slice())],
                "dropped_file_name_invalid:",
            ),
            (vec![("..", b"x".as_slice())], "dropped_file_name_invalid:"),
            (
                vec![("a\nb", b"x".as_slice())],
                "dropped_file_name_invalid:",
            ),
        ] {
            let written = PrivateFiles::in_folder(&folder, FileNames::Kept)
                .unwrap()
                .write_all(files);
            assert!(written.unwrap_err().starts_with(error), "{error}");
        }
        let left: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["shot.png"]);
        assert_eq!(fs::read(folder.join("shot.png")).unwrap(), b"first");
        assert!(!root.path().join("escape.png").exists());
    }

    /// A message whose kept folder it created leaves no folder behind.
    #[test]
    fn a_refused_message_takes_a_folder_it_created_with_it() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("conversation-1");
        let written = PrivateFiles::in_folder(&folder, FileNames::Kept)
            .unwrap()
            .write_all([("a.png", b"x".as_slice()), ("a.png", b"y".as_slice())]);
        assert!(written.is_err());
        assert!(!folder.exists());
    }

    #[cfg(unix)]
    #[test]
    fn tightens_a_tree_once_and_never_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777;
        let set = |path: &Path, mode: u32| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let root = tempfile::tempdir().unwrap();
        let tree = root.path().join("chat-attachments");
        let folder = tree.join("conversation-1");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("shot.png"), b"x").unwrap();
        fs::write(folder.join("done.png"), b"y").unwrap();
        set(&tree, 0o755);
        set(&folder, 0o755);
        set(&folder.join("shot.png"), 0o644);
        set(&folder.join("done.png"), 0o600);
        // A link out of the tree, to a file that must keep its mode.
        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"z").unwrap();
        set(&outside, 0o644);
        std::os::unix::fs::symlink(&outside, folder.join("link.txt")).unwrap();

        assert_eq!(
            tighten(&tree),
            Tightened {
                folders: 2,
                files: 1,
                failed: 0
            }
        );
        assert_eq!(mode(&tree), 0o700);
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&folder.join("shot.png")), 0o600);
        assert_eq!(mode(&outside), 0o644);
        // Once is enough.
        assert_eq!(tighten(&tree), Tightened::default());
        assert_eq!(tighten(&root.path().join("missing")), Tightened::default());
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
