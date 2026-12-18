//! Conversations a provider keeps inside each account's folder, shared with
//! the person's own ones so that a switch can keep a conversation (#2046).
//!
//! Antigravity's `agy` finds a conversation by the folder it runs on, not by
//! the login. An account shares its conversations once each folder that holds
//! them is a link to the one in the person's own home. A new account starts
//! that way. One that has conversations of its own is changed only when a
//! person agreed to it for a switch that keeps a conversation:
//!
//! 1. Its files are copied beside the shared ones and compared, while nothing
//!    has a conversation of the account open. A database is copied with its
//!    `-wal` and `-shm`, or not at all.
//! 2. The copies get their names in the shared folders. A name that is there
//!    already is never replaced.
//! 3. Each folder changes places with its link in one step, so every path
//!    resolves at any moment. The account's own folder stays as it was, in
//!    [`KEPT_FOLDER`], and moving it back undoes the change.
//!
//! A marker in the account says that 2 began; the next launch on the account
//! finishes what an interruption left. Sign-ins are never read, moved or
//! linked: the folder that holds them stays the account's own.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use fs2::FileExt;

use super::{
    create_or_require_owned_directory, lock_profile, overlay_topology::reserve_directory,
    require_owned_real_directory, sync_parent_directory, typed_error,
};

/// Where an account's own folders stay once it shares the person's.
const KEPT_FOLDER: &str = "before-sharing";
/// Says that copies may already have their names in the shared folders.
const MARKER: &str = ".dure-sharing-v1";
const SHARED_LOCK: &str = "shared-conversations-v1";

/// What a provider keeps per conversation, as a row of data. Each path is
/// inside the provider's state folder, and each entry in a folder is named by
/// its conversation.
struct ConversationFolders {
    provider: &'static str,
    /// The provider's state folder, in an account's folder or the home.
    state: &'static str,
    /// One lock file per conversation, held while a provider has it open.
    locks: &'static str,
    /// The folders whose entries are copied when an account's own are shared.
    records: &'static [&'static str],
}

/// agy (1.5.30 to 1.6.0) continues a conversation by its ID from its database
/// and its artifacts; `annotations` holds its title and read state. Its index
/// of summaries stays with each account: agy rebuilds it.
const CONVERSATION_FOLDERS: &[ConversationFolders] = &[ConversationFolders {
    provider: "antigravity",
    state: ".gemini/antigravity-cli",
    locks: "presence",
    records: &["brain", "annotations", "conversations"],
}];

fn folders_of(provider: &str) -> Option<&'static ConversationFolders> {
    CONVERSATION_FOLDERS
        .iter()
        .find(|folders| folders.provider == provider)
}

/// Whether `provider` finds a conversation by the account folder it runs on.
pub fn keeps_conversations_in_accounts(provider: &str) -> bool {
    folders_of(provider).is_some()
}

/// What stands at one of an account's conversation folders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    Linked,
    Absent,
    Own,
}

/// One account's conversation folders and the person's they are shared with.
struct Account {
    folders: &'static ConversationFolders,
    directory: PathBuf,
    state: PathBuf,
    shared: PathBuf,
}

fn failure(code: &str, detail: impl AsRef<str>) -> String {
    typed_error(code, detail)
}

fn io_failure(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| {
        failure(
            "account_conversations_io",
            format!("{what}: {}", error.kind()),
        )
    }
}

/// The refusal while a conversation of the account is open.
pub fn in_use() -> String {
    failure(
        "account_conversations_in_use",
        "a conversation of this account is open, so its conversations can't be shared now; \
         close it and try again",
    )
}

impl Account {
    fn of(provider: &str, home: &Path, directory: &Path) -> Result<Option<Self>, String> {
        let Some(folders) = folders_of(provider) else {
            return Ok(None);
        };
        let home = home
            .canonicalize()
            .map_err(io_failure("inspect the home folder"))?;
        Ok(Some(Self {
            folders,
            directory: directory.to_path_buf(),
            state: directory.join(folders.state),
            shared: home.join(folders.state),
        }))
    }

    fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.folders.locks).chain(self.folders.records.iter().copied())
    }

    fn place(&self, name: &str) -> Result<Place, String> {
        let path = self.state.join(name);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Place::Absent),
            Err(error) => return Err(io_failure("inspect a conversation folder")(error)),
        };
        if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&path).map_err(io_failure("read a folder link"))?;
            if target == self.shared.join(name) {
                return Ok(Place::Linked);
            }
        } else if metadata.is_dir() && metadata.uid() == unsafe { libc::geteuid() } {
            return Ok(Place::Own);
        }
        Err(failure(
            "account_conversations_untrusted",
            format!("the account's {name} folder is not its own folder or Dure's link"),
        ))
    }

    fn is_shared(&self) -> Result<bool, String> {
        for name in self.names() {
            if self.place(name)? != Place::Linked {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn marker(&self) -> PathBuf {
        self.state.join(MARKER)
    }

    fn staging(&self) -> Result<PathBuf, String> {
        Ok(self.shared.join(format!(".dure-sharing-{}", self.name()?)))
    }

    fn name(&self) -> Result<&str, String> {
        self.directory
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| {
                failure(
                    "credential_directory_untrusted",
                    "profile name is not UTF-8",
                )
            })
    }

    /// Refuses two folders on different disks: one could not change places
    /// with the other's copies without a moment in which neither is whole.
    fn require_one_disk(&self) -> Result<(), String> {
        let device = |path: &Path| {
            path.ancestors()
                .find_map(|ancestor| std::fs::metadata(ancestor).ok())
                .map(|metadata| metadata.dev())
        };
        if device(&self.state) == device(&self.shared) {
            return Ok(());
        }
        Err(failure(
            "account_conversations_other_disk",
            "this account's folder is on another disk than the home folder, so its \
             conversations can't be shared",
        ))
    }

    /// Refuses while a provider has a conversation of the account's own open,
    /// except `moving`: the source of the switch, which stops first. Asks for
    /// each conversation any own folder names, since an interruption may have
    /// left some folders linked and others not.
    fn require_closed(&self, moving: Option<&str>) -> Result<(), String> {
        let mut conversations = BTreeSet::new();
        for name in self.names() {
            if self.place(name)? == Place::Own {
                conversations.extend(entries(&self.state.join(name))?.iter().map(|e| group_of(e)));
            }
        }
        let locks = self.state.join(self.folders.locks);
        let open = conversations
            .iter()
            .filter(|conversation| conversation.to_str() != moving || moving.is_none())
            .any(|conversation| is_held(&locks.join(lock_name(conversation))));
        if open { Err(in_use()) } else { Ok(()) }
    }

    /// The entries of one own folder to copy, by name. An entry the shared
    /// folder has with the same content needs none. One of a conversation
    /// with other content refuses the change; any other stays in the kept
    /// folder.
    fn missing(&self, name: &str, moving: Option<&str>) -> Result<Vec<OsString>, String> {
        let own = self.state.join(name);
        let shared = self.shared.join(name);
        let mut groups: BTreeMap<OsString, Vec<OsString>> = BTreeMap::new();
        for entry in entries(&own)? {
            groups.entry(group_of(&entry)).or_default().push(entry);
        }
        let mut missing = Vec::new();
        for (group, members) in groups {
            let (present, absent): (Vec<_>, Vec<_>) = members
                .into_iter()
                .partition(|member| std::fs::symlink_metadata(shared.join(member)).is_ok());
            if present.is_empty() {
                missing.extend(absent);
                continue;
            }
            // The source of the switch still writes: what it has now proves
            // nothing about what it will have.
            let open = group.to_str().is_some() && group.to_str() == moving;
            let same = !open
                && present
                    .iter()
                    .try_fold(true, |same, member| -> std::io::Result<bool> {
                        Ok(same && same_content(&own.join(member), &shared.join(member))?)
                    })
                    .map_err(io_failure("compare a conversation"))?;
            if same {
                missing.extend(absent);
            } else if is_conversation(&group) {
                return Err(failure(
                    "account_conversations_conflict",
                    format!(
                        "conversation {} is already in the shared folder with other content, \
                         so nothing was changed",
                        group.to_string_lossy()
                    ),
                ));
            }
        }
        // A database last: without it, nothing reads the files beside it.
        missing.sort_by_key(|name| (name.as_bytes().ends_with(b".db"), name.clone()));
        Ok(missing)
    }

    fn check(&self, moving: Option<&str>) -> Result<(), String> {
        if self.is_shared()? {
            return Ok(());
        }
        self.require_one_disk()?;
        self.require_closed(moving)?;
        for name in self.folders.records {
            if self.place(name)? == Place::Own {
                self.missing(name, moving)?;
            }
        }
        Ok(())
    }

    /// Makes the account share the person's conversations. `reached` hears
    /// each step as it ends, so a test can stop there as a crash would.
    fn share(&self, reached: &dyn Fn(&'static str)) -> Result<(), String> {
        let root = self.directory.parent().ok_or_else(|| {
            failure(
                "credential_directory_untrusted",
                "profile has no account root",
            )
        })?;
        // Two accounts never publish into the shared folders at once.
        let _shared = lock_profile(root, SHARED_LOCK)?;
        let _account = lock_profile(root, self.name()?)?;
        if self.is_shared()? {
            return self.finish();
        }
        self.require_one_disk()?;
        self.require_closed(None)?;
        for (base, state) in [
            (&self.directory, &self.state),
            (&self.shared_home()?, &self.shared),
        ] {
            create_state_folder(base, state, self.folders.state)?;
        }
        for name in self.names() {
            reserve_directory(&self.shared.join(name))?;
        }

        let staging = self.staging()?;
        remove_staging(&staging)?;
        let mut copies = Vec::new();
        let mut before = Vec::new();
        for name in self.folders.records {
            if self.place(name)? != Place::Own {
                continue;
            }
            let own = self.state.join(name);
            before.push((own.clone(), stamps(&own)?));
            for entry in self.missing(name, None)? {
                let copy = staging.join(name).join(&entry);
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(staging.join(name))
                    .map_err(io_failure("prepare the copies"))?;
                copy_entry(&own.join(&entry), &copy).map_err(io_failure("copy a conversation"))?;
                if !same_content(&own.join(&entry), &copy)
                    .map_err(io_failure("check a copied conversation"))?
                {
                    remove_staging(&staging)?;
                    return Err(in_use());
                }
                copies.push((copy, self.shared.join(name).join(&entry)));
            }
        }
        reached("copied");

        self.mark()?;
        reached("marked");
        let mut published: Vec<&(PathBuf, PathBuf)> = Vec::new();
        let result = copies
            .iter()
            .try_for_each(|pair| {
                rename_noreplace(&pair.0, &pair.1).map_err(|error| match error.kind() {
                    ErrorKind::AlreadyExists => failure(
                        "account_conversations_conflict",
                        "a conversation with the same ID reached the shared folder meanwhile, \
                         so nothing was changed",
                    ),
                    _ => io_failure("add a conversation to the shared folder")(error),
                })?;
                published.push(pair);
                reached("published");
                Ok(())
            })
            // Nothing wrote to the account's own files since they were read.
            .and_then(|()| self.require_closed(None))
            .and_then(|()| {
                before.iter().try_for_each(|(own, then)| {
                    (stamps(own)? == *then).then_some(()).ok_or_else(in_use)
                })
            });
        if let Err(error) = result {
            // Only this call's copies leave, under the names it gave them.
            for (copy, name) in published.into_iter().rev() {
                rename_noreplace(name, copy).map_err(io_failure("take a copy back"))?;
            }
            self.finish()?;
            return Err(error);
        }

        for name in self.names() {
            self.link(name)?;
            reached("linked");
        }
        self.finish()
    }

    fn shared_home(&self) -> Result<PathBuf, String> {
        let depth = Path::new(self.folders.state).components().count();
        self.shared
            .ancestors()
            .nth(depth)
            .map(Path::to_path_buf)
            .ok_or_else(|| failure("account_conversations_io", "the home folder has no path"))
    }

    /// Puts the link to the shared folder `name` in the account, its own
    /// folder going to the kept place in the same step.
    fn link(&self, name: &str) -> Result<(), String> {
        let place = self.state.join(name);
        let target = self.shared.join(name);
        let linked = |path: &Path| std::os::unix::fs::symlink(&target, path);
        match self.place(name)? {
            Place::Linked => return Ok(()),
            Place::Absent => linked(&place).map_err(io_failure("link a conversation folder"))?,
            Place::Own => {
                let kept = self.state.join(KEPT_FOLDER);
                create_or_require_owned_directory(&kept, "kept conversations", 0o700)?;
                let kept = kept.join(name);
                match std::fs::read_link(&kept) {
                    // An interruption left the link ready here.
                    Ok(left) if left == target => {}
                    _ => linked(&kept).map_err(|error| match error.kind() {
                        ErrorKind::AlreadyExists => failure(
                            "account_conversations_kept_exists",
                            format!(
                                "the account already keeps an earlier {name} folder in {KEPT_FOLDER}; \
                                 move it out and try again"
                            ),
                        ),
                        _ => io_failure("link a conversation folder")(error),
                    })?,
                }
                exchange(&place, &kept).map_err(io_failure("exchange a conversation folder"))?;
                sync_parent_directory(&kept)?;
            }
        }
        sync_parent_directory(&place)
    }

    fn mark(&self) -> Result<(), String> {
        let marker = self.marker();
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&marker)
            .and_then(|file| file.sync_all())
            .map_err(io_failure("mark the account"))?;
        sync_parent_directory(&marker)
    }

    /// Nothing of a change is left to finish.
    fn finish(&self) -> Result<(), String> {
        remove_staging(&self.staging()?)?;
        match std::fs::remove_file(self.marker()) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(io_failure("unmark the account")(error))
            }
            _ => Ok(()),
        }
    }
}

/// The folder that will keep `account`'s own conversations once it shares the
/// person's, while it doesn't yet. None for an account that shares them, and
/// for a provider whose conversations are not in its account folders.
pub fn own_conversations_kept_in(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Result<Option<PathBuf>, String> {
    let Some(account) = Account::of(provider, home, account)? else {
        return Ok(None);
    };
    Ok((!account.is_shared()?).then(|| account.state.join(KEPT_FOLDER)))
}

/// Whether `account` could share its conversations once the provider that has
/// `moving` open stops. Nothing is changed.
pub fn check_shareable(
    provider: &str,
    home: &Path,
    account: &Path,
    moving: Option<&str>,
) -> Result<(), String> {
    Account::of(provider, home, account)?.map_or(Ok(()), |account| account.check(moving))
}

/// Makes `account` share the person's conversations, keeping its own folders
/// aside. Nothing changes for one that shares them already.
pub fn share_conversations(provider: &str, home: &Path, account: &Path) -> Result<(), String> {
    Account::of(provider, home, account)?.map_or(Ok(()), |account| account.share(&|_| {}))
}

/// Starts a new account on the person's conversations: one whose provider has
/// no folder in it yet, so there is nothing of its own to keep. On another
/// disk it keeps its own.
pub(super) fn share_new_account(provider: &str, home: &Path, account: &Path) -> Result<(), String> {
    match Account::of(provider, home, account)? {
        Some(account)
            if std::fs::symlink_metadata(&account.state).is_err()
                && account.require_one_disk().is_ok() =>
        {
            account.share(&|_| {})
        }
        _ => Ok(()),
    }
}

/// Finishes a change an interruption left in `account`. One that can't be
/// finished now leaves the account on its own folders, which are whole, so a
/// launch goes on.
pub(super) fn finish_interrupted(provider: &str, home: &Path, account: &Path) {
    let finished = Account::of(provider, home, account).and_then(|account| match account {
        Some(account) if account.marker().exists() => account.share(&|_| {}),
        _ => Ok(()),
    });
    if let Err(error) = finished {
        let code = error
            .split_once(':')
            .map_or(error.as_str(), |(code, _)| code);
        eprintln!("shared conversations not finished: {code}");
    }
}

/// The lock file of one conversation.
fn lock_name(conversation: &OsStr) -> OsString {
    let mut name = conversation.to_os_string();
    name.push(".lock");
    name
}

/// Whether a provider has `conversation` open in `root`, an account's folder
/// or the home, by the lock the provider holds on it. The file alone says
/// nothing: it stays when its process is killed. One that can't be tried
/// counts as held.
pub fn conversation_is_open(provider: &str, root: &Path, conversation: &str) -> bool {
    folders_of(provider).is_some_and(|folders| {
        is_held(
            &root
                .join(folders.state)
                .join(folders.locks)
                .join(lock_name(OsStr::new(conversation))),
        )
    })
}

/// Tries the lock without waiting for it.
fn is_held(path: &Path) -> bool {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => return error.kind() != ErrorKind::NotFound,
    };
    if file.try_lock_exclusive().is_err() {
        return true;
    }
    let _ = FileExt::unlock(&file);
    // Linux keeps record locks apart from the one tried above.
    let mut record: libc::flock = unsafe { std::mem::zeroed() };
    record.l_type = libc::F_WRLCK as _;
    record.l_whence = libc::SEEK_SET as _;
    let asked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut record) };
    asked == -1 || record.l_type != libc::F_UNLCK as libc::c_short
}

/// The files of one conversation share the part of their name before the
/// first dot: `<id>.db`, `<id>.db-wal` and `<id>.db-shm` go together.
fn group_of(name: &OsStr) -> OsString {
    let bytes = name.as_bytes();
    match bytes.iter().position(|byte| *byte == b'.') {
        Some(dot) if dot > 0 => OsStr::from_bytes(&bytes[..dot]).to_os_string(),
        _ => name.to_os_string(),
    }
}

/// Whether a group is named by a conversation ID rather than, say, the
/// `.DS_Store` of the folder.
fn is_conversation(group: &OsStr) -> bool {
    let bytes = group.as_bytes();
    bytes.len() == 36
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() || *byte == b'-')
}

fn entries(directory: &Path) -> Result<Vec<OsString>, String> {
    let read = || -> std::io::Result<Vec<OsString>> {
        let mut names = std::fs::read_dir(directory)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    };
    read().map_err(io_failure("list a conversation folder"))
}

/// Creates the provider's state folder in `base` where it is missing. One
/// that is there keeps its mode; a link in its place is refused.
fn create_state_folder(base: &Path, state: &Path, relative: &str) -> Result<(), String> {
    let mut folder = base.to_path_buf();
    for component in Path::new(relative).components() {
        folder.push(component);
        match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                return Err(io_failure("create the provider's folder")(error));
            }
            _ => {
                require_owned_real_directory(&folder, "provider folder")?;
            }
        }
    }
    debug_assert_eq!(folder, state);
    Ok(())
}

/// Removes copies that never got their name: only Dure's own staging folder,
/// and never through a link.
fn remove_staging(staging: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(staging) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_failure("inspect unfinished copies")(error)),
        Ok(metadata) if metadata.is_dir() => {
            std::fs::remove_dir_all(staging).map_err(io_failure("remove unfinished copies"))
        }
        Ok(_) => Err(failure(
            "account_conversations_untrusted",
            "Dure's folder for unfinished copies is something else",
        )),
    }
}

/// A socket or pipe holds nothing to keep.
fn is_content(metadata: &Metadata) -> bool {
    let kind = metadata.file_type();
    kind.is_file() || kind.is_dir() || kind.is_symlink()
}

/// Copies one entry with its modes and times. The standard copy clones the
/// file where the disk can, so it takes no space there.
fn copy_entry(source: &Path, copy: &Path) -> std::io::Result<()> {
    copy_tree(source, copy)?;
    // The contents of a folder aren't synced one by one: the original stays.
    if std::fs::symlink_metadata(copy)?.is_file() {
        File::open(copy)?.sync_all()?;
    }
    Ok(())
}

fn copy_tree(source: &Path, copy: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(source)?, copy);
    }
    if kind.is_dir() {
        std::fs::DirBuilder::new().mode(0o700).create(copy)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            if is_content(&entry.metadata()?) {
                copy_tree(&entry.path(), &copy.join(entry.file_name()))?;
            }
        }
    } else if kind.is_file() {
        std::fs::copy(source, copy)?;
    } else {
        return Ok(());
    }
    let times = std::fs::FileTimes::new()
        .set_accessed(metadata.accessed()?)
        .set_modified(metadata.modified()?);
    // A read-only file takes its times through a read handle too.
    File::open(copy)?.set_times(times)?;
    std::fs::set_permissions(copy, metadata.permissions())
}

/// Whether two entries hold the same: names, kinds, link targets and bytes.
fn same_content(left: &Path, right: &Path) -> std::io::Result<bool> {
    let (one, two) = (
        std::fs::symlink_metadata(left)?,
        std::fs::symlink_metadata(right)?,
    );
    let (kind, other) = (one.file_type(), two.file_type());
    if kind.is_symlink() || other.is_symlink() {
        return Ok(kind.is_symlink()
            && other.is_symlink()
            && std::fs::read_link(left)? == std::fs::read_link(right)?);
    }
    if kind.is_dir() && other.is_dir() {
        let names = |directory: &Path| -> std::io::Result<Vec<OsString>> {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(directory)? {
                let entry = entry?;
                if is_content(&entry.metadata()?) {
                    names.push(entry.file_name());
                }
            }
            names.sort();
            Ok(names)
        };
        let names_left = names(left)?;
        if names_left != names(right)? {
            return Ok(false);
        }
        for name in names_left {
            if !same_content(&left.join(&name), &right.join(&name))? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if !kind.is_file() || !other.is_file() {
        // Two entries that were not copied, a socket for one, hold nothing.
        return Ok(kind.is_socket() == other.is_socket() && kind.is_fifo() == other.is_fifo());
    }
    if one.len() != two.len() {
        return Ok(false);
    }
    let (mut one, mut two) = (File::open(left)?, File::open(right)?);
    let (mut a, mut b) = (vec![0; 256 * 1024], vec![0; 256 * 1024]);
    loop {
        let read = one.read(&mut a)?;
        if read == 0 {
            return Ok(two.read(&mut b)? == 0);
        }
        if two.read_exact(&mut b[..read]).is_err() || a[..read] != b[..read] {
            return Ok(false);
        }
    }
}

/// What a write to any file below `directory` changes.
fn stamps(directory: &Path) -> Result<Vec<(PathBuf, u64, u64, i64, i64)>, String> {
    fn walk(
        directory: &Path,
        found: &mut Vec<(PathBuf, u64, u64, i64, i64)>,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir() {
                walk(&path, found)?;
            }
            found.push((
                path,
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ));
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(directory, &mut found).map_err(io_failure("inspect the account's conversations"))?;
    found.sort();
    Ok(found)
}

fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    return rename_with(from, to, libc::RENAME_EXCL);
    #[cfg(not(target_os = "macos"))]
    return rename_with(from, to, libc::RENAME_NOREPLACE);
}

/// Two entries change places in one step.
fn exchange(one: &Path, other: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    return rename_with(one, other, libc::RENAME_SWAP);
    #[cfg(not(target_os = "macos"))]
    return rename_with(one, other, libc::RENAME_EXCHANGE);
}

fn rename_with(from: &Path, to: &Path, flags: libc::c_uint) -> std::io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) };
    #[cfg(not(target_os = "macos"))]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if result == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
#[path = "conversation_sharing_tests.rs"]
mod tests;
