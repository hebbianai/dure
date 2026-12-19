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
//! Whatever refuses the change after that puts the account back on its own
//! folders. A marker in the account names the copies of 2; the next launch on
//! the account finishes what an interruption left. Sign-ins are never read, moved or
//! linked: the folder that holds them stays the account's own. So are the
//! records of its projects, which hold what is allowed there: the others learn
//! only that a project exists (`conversation_projects`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use fs2::FileExt;

use super::conversation_files::{
    Disk, Stamp, copy_entry, digest, entries, exchange, remove_copies, rename_noreplace,
    same_content, size, stamps,
};
use super::conversation_projects;
use super::{
    create_or_require_owned_directory, lock_profile, overlay_topology::reserve_directory,
    require_owned_real_directory, sync_parent_directory, typed_error, unique_sidecar_path,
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
    /// The one among them without which there is no conversation.
    databases: &'static str,
    /// The records of the projects that conversations name, in an account's
    /// folder or the home. Never shared: each also says what is allowed there.
    projects: &'static str,
}

/// agy (1.5.30 to 1.6.0) continues a conversation by its ID from its database
/// and its artifacts; `annotations` holds its title and read state. Its index
/// of summaries stays with each account: agy rebuilds it.
const CONVERSATION_FOLDERS: &[ConversationFolders] = &[ConversationFolders {
    provider: "antigravity",
    state: ".gemini/antigravity-cli",
    locks: "presence",
    records: &["brain", "annotations", "conversations"],
    databases: "conversations",
    projects: ".gemini/config/projects",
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

/// One entry of an account's own folder on its way to the shared one.
struct Copy {
    own: PathBuf,
    staged: PathBuf,
    shared: PathBuf,
    folder: &'static str,
    name: OsString,
    /// The copy as Dure made it (`files::digest`); any later write to it
    /// changes that.
    made: String,
}

impl Copy {
    fn is_published(&self) -> bool {
        std::fs::symlink_metadata(&self.shared).is_ok()
    }

    /// Whether nothing wrote to the copy, now at `place`, since it was made.
    fn is_as_made(&self, place: &Path) -> bool {
        digest(place).is_ok_and(|now| now == self.made)
    }

    fn take_back(&self) -> std::io::Result<()> {
        create_parent(&self.staged)?;
        rename_noreplace(&self.shared, &self.staged)
    }
}

/// The copies an interrupted change left: those to make again from the
/// account's own files, by conversation, and the others.
#[derive(Default)]
struct Marked {
    outdated: BTreeMap<OsString, Vec<Copy>>,
    current: Vec<Copy>,
}

/// What one change did so far: the state its own folders had, and every copy
/// that has or will get its name in the shared folders, an interrupted
/// change's included.
#[derive(Default)]
struct Change {
    before: Vec<(&'static str, Vec<Stamp>)>,
    published: Vec<Copy>,
    copies: Vec<Copy>,
    /// The shared folders it made, outermost first.
    made: Vec<PathBuf>,
}

/// Makes one copy; a test's can fail as a full disk does.
type Copier<'a> = dyn Fn(&Path, &Path) -> std::io::Result<()> + 'a;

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

const NO_SPACE: &str = "account_conversations_no_space";

fn io_failure(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| match error.kind() {
        // There was room when it was asked for, and others write too.
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => failure(
            NO_SPACE,
            "the disk ran out of room, so no conversation was shared; make room and try again",
        ),
        kind => failure("account_conversations_io", format!("{what}: {kind}")),
    }
}

/// What a refusal before the change is about, as data beside its sentence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefusalFact {
    /// Bytes the copies need free, and what is.
    Room { needed: u64, free: u64 },
    /// The conversation that two folders have different content of.
    Conversation(String),
}

/// Why accounts can't share, as `code: sentence`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub check: String,
    pub fact: Option<RefusalFact>,
}

impl From<String> for Refusal {
    fn from(check: String) -> Self {
        Self { check, fact: None }
    }
}

impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        refusal.check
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

    /// Refuses a person's folder that is a link, or not theirs: nothing is
    /// copied through it.
    fn require_real_shared(&self) -> Result<(), String> {
        let mut folder = self.shared_home()?;
        for component in Path::new(self.folders.state).components() {
            folder.push(component);
            if std::fs::symlink_metadata(&folder).is_ok() {
                require_owned_real_directory(&folder, "the shared conversations' folder")?;
            }
        }
        for name in self.names() {
            if std::fs::symlink_metadata(self.shared.join(name)).is_ok() {
                require_owned_real_directory(&self.shared.join(name), "a shared folder")?;
            }
        }
        Ok(())
    }

    fn kept(&self, name: &str) -> PathBuf {
        self.state.join(KEPT_FOLDER).join(name)
    }

    /// Whether the link to the shared folder `name` already waits at the kept
    /// place, as an interruption leaves it.
    fn link_waits(&self, name: &str) -> bool {
        std::fs::read_link(self.kept(name)).is_ok_and(|target| target == self.shared.join(name))
    }

    /// Refuses when an earlier kept folder holds the place of one that would
    /// go there.
    fn require_kept_places(&self) -> Result<(), String> {
        for name in self.names() {
            if self.place(name)? == Place::Own
                && std::fs::symlink_metadata(self.kept(name)).is_ok()
                && !self.link_waits(name)
            {
                return Err(failure(
                    "account_conversations_kept_exists",
                    format!(
                        "the account already keeps an earlier {name} folder in {KEPT_FOLDER}; \
                         move it out and try again"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Tries on two empty folders of its own whether this disk lets a folder
    /// and its link change places in one step.
    fn require_exchange(&self) -> Result<(), String> {
        if std::fs::symlink_metadata(&self.state).is_err() {
            return Ok(());
        }
        let probes = [
            unique_sidecar_path(&self.state.join("probe"), "sharing-a")?,
            unique_sidecar_path(&self.state.join("probe"), "sharing-b")?,
        ];
        let tried = std::fs::create_dir(&probes[0])
            .and_then(|()| std::fs::create_dir(&probes[1]))
            .and_then(|()| exchange(&probes[0], &probes[1]));
        for probe in &probes {
            let _ = std::fs::remove_dir(probe);
        }
        tried.map_err(|_| {
            failure(
                "account_conversations_unsupported",
                "the disk with this account's folder can't exchange two folders in one step, so \
                 its conversations can't be shared",
            )
        })
    }

    /// Refuses while a provider has a conversation of the account's own open,
    /// except `moving`: the source of the switch, which stops first. Asks for
    /// each conversation any own folder names, since an interruption may have
    /// left some folders linked and others not.
    fn require_closed(&self, moving: Option<&str>) -> Result<(), String> {
        let mut conversations = BTreeSet::new();
        for name in self.names() {
            if self.place(name)? == Place::Own {
                conversations.extend(list(&self.state.join(name))?.iter().map(|e| group_of(e)));
            }
        }
        let locks = self.state.join(self.folders.locks);
        let open = conversations
            .iter()
            .filter(|conversation| moving.is_none() || conversation.to_str() != moving)
            .any(|conversation| is_held(&locks.join(lock_name(conversation))));
        if open { Err(in_use()) } else { Ok(()) }
    }

    /// Everything that can refuse the change, asked before it begins. Answers
    /// how many bytes it would copy.
    fn check(&self, moving: Option<&str>) -> Result<u64, Refusal> {
        self.require_one_disk()?;
        self.require_real_shared()?;
        self.require_kept_places()?;
        self.require_exchange()?;
        self.require_closed(moving)?;
        let outdated = self.outdated(self.marked()?, moving)?.outdated;
        let mut bytes = 0;
        for name in self.own_records()? {
            let own = self.state.join(name);
            stamps(&own).map_err(io_failure("read a conversation folder"))?;
            let replaced: Vec<&OsStr> = outdated
                .values()
                .flatten()
                .filter(|copy| copy.folder == name)
                .map(|copy| copy.name.as_os_str())
                .collect();
            for entry in missing_in(&own, &self.shared.join(name), &replaced, moving)? {
                bytes += size(&own.join(entry)).map_err(io_failure("measure a conversation"))?;
            }
        }
        Ok(bytes)
    }

    /// Makes the account share the person's conversations. `reached` hears
    /// each step as it ends, so a test can stop there as a crash would.
    fn share(&self, reached: &dyn Fn(&'static str)) -> Result<(), String> {
        self.share_with(&copy_entry, reached)
    }

    fn share_with(
        &self,
        copier: &Copier<'_>,
        reached: &dyn Fn(&'static str),
    ) -> Result<(), String> {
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
        // While a conversation is open nothing is touched, not even to undo.
        self.require_closed(None)?;
        let mut change = Change {
            published: self.marked()?,
            ..Change::default()
        };
        if let Err(error) = self.change(&mut change, copier, reached) {
            let made = std::mem::take(&mut change.made);
            self.take_back(change)?;
            self.finish()?;
            // Only an empty one goes.
            for folder in made.iter().rev() {
                let _ = std::fs::remove_dir(folder);
            }
            return Err(error);
        }
        self.finish()
    }

    fn change(
        &self,
        change: &mut Change,
        copier: &Copier<'_>,
        reached: &dyn Fn(&'static str),
    ) -> Result<(), String> {
        self.require_one_disk()?;
        self.require_real_shared()?;
        self.require_kept_places()?;
        create_state_folder(&self.directory, &self.state, self.folders.state)?;
        change.made = self.missing_shared()?;
        self.reserve_shared()?;
        self.clear_staging()?;
        self.drop_outdated(change)?;
        // What that took back is copied anew.
        self.clear_staging()?;
        self.copy(change, copier)?;
        reached("copied");
        self.mark(change)?;
        reached("marked");
        self.apply(change, reached)
    }

    /// How many of its loose files the shared folders have others for.
    fn stays_behind(&self) -> Result<usize, String> {
        let mut count = 0;
        for name in self.folders.records {
            if self.place(name)? != Place::Own {
                continue;
            }
            let (own, shared) = (self.state.join(name), self.shared.join(name));
            for entry in list(&own)? {
                let other = shared.join(&entry);
                if is_loose_file(&own, &entry)
                    && !is_system_clutter(&entry)
                    && std::fs::symlink_metadata(&other).is_ok()
                    && !same_content(&own.join(&entry), &other)
                        .map_err(io_failure("compare a file"))?
                {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    /// The shared folders that are not there yet, outermost first.
    fn missing_shared(&self) -> Result<Vec<PathBuf>, String> {
        let mut folder = self.shared_home()?;
        let mut folders = Vec::new();
        for component in Path::new(self.folders.state).components() {
            folder.push(component);
            folders.push(folder.clone());
        }
        folders.extend(self.names().map(|name| self.shared.join(name)));
        folders.retain(|folder| std::fs::symlink_metadata(folder).is_err());
        Ok(folders)
    }

    fn reserve_shared(&self) -> Result<(), String> {
        create_state_folder(&self.shared_home()?, &self.shared, self.folders.state)?;
        for name in self.names() {
            reserve_directory(&self.shared.join(name))?;
        }
        Ok(())
    }

    /// The copies the account's mark names: those of a change that began to
    /// give them their names, whether or not each one got there.
    fn marked(&self) -> Result<Vec<Copy>, String> {
        let listed = match std::fs::read(self.marker()) {
            Ok(listed) => listed,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_failure("read the account's mark")(error)),
        };
        let mut copies = Vec::new();
        for line in listed.split(|byte| *byte == b'\n') {
            let Some(space) = line.iter().position(|byte| *byte == b' ') else {
                continue;
            };
            let (made, path) = (&line[..space], &line[space + 1..]);
            let named = self.folders.records.iter().find_map(|folder| {
                let name = path.strip_prefix(folder.as_bytes())?.strip_prefix(b"/")?;
                (!name.is_empty() && !name.contains(&b'/')).then_some((*folder, name))
            });
            if let Some((folder, name)) = named {
                let name = OsStr::from_bytes(name).to_os_string();
                let made = String::from_utf8_lossy(made).into_owned();
                copies.push(self.copy_of(folder, name, made)?);
            }
        }
        Ok(copies)
    }

    /// The folders that are still the account's own.
    fn own_records(&self) -> Result<Vec<&'static str>, String> {
        let mut own = Vec::new();
        for name in self.folders.records {
            if self.place(name)? == Place::Own {
                own.push(*name);
            }
        }
        Ok(own)
    }

    /// Sorts an interrupted change's copies. Those of a conversation are made
    /// again when only some of them got their names, or when the agent went on
    /// in its own folders since: its files are then the later ones, as long as
    /// nobody touched the copies. What is linked already needs nothing: the
    /// agent wrote there through the link.
    /// `moving` is the conversation the switch's source still has open.
    fn outdated(&self, marked: Vec<Copy>, moving: Option<&str>) -> Result<Marked, String> {
        let own = self.own_records()?;
        let mut found = Marked::default();
        for (conversation, copies) in by_conversation(marked) {
            let (open, linked): (Vec<_>, Vec<_>) = copies
                .into_iter()
                .partition(|copy| own.contains(&copy.folder));
            found.current.extend(linked);
            let differs = |copy: &Copy| !same_content(&copy.own, &copy.shared).unwrap_or(false);
            if open.iter().any(differs) && self.is_untouched(&conversation, &open, &own, moving)? {
                found.outdated.insert(conversation, open);
            } else {
                found.current.extend(open);
            }
        }
        Ok(found)
    }

    fn drop_outdated(&self, change: &mut Change) -> Result<(), String> {
        let marked = self.outdated(std::mem::take(&mut change.published), None)?;
        change.published = marked.current;
        let own = self.own_records()?;
        for (conversation, copies) in marked.outdated {
            self.take_conversation_back(&conversation, &copies, &own)?;
        }
        Ok(())
    }

    fn copy_of(&self, folder: &'static str, name: OsString, made: String) -> Result<Copy, String> {
        Ok(Copy {
            own: self.state.join(folder).join(&name),
            staged: self.staging()?.join(folder).join(&name),
            shared: self.shared.join(folder).join(&name),
            folder,
            name,
            made,
        })
    }

    /// Copies what the shared folders lack, each copy compared with its
    /// original. Everything that could refuse is asked before the first copy.
    fn copy(&self, change: &mut Change, copier: &Copier<'_>) -> Result<(), String> {
        let mut missing = Vec::new();
        for name in self.folders.records {
            if self.place(name)? == Place::Own {
                let own = self.state.join(name);
                let now = stamps(&own).map_err(io_failure("read a conversation folder"))?;
                change.before.push((name, now));
                for entry in missing_in(&own, &self.shared.join(name), &[], None)? {
                    missing.push((*name, entry));
                }
            }
        }
        for (folder, name) in missing {
            let mut copy = self.copy_of(folder, name, String::new())?;
            create_parent(&copy.staged).map_err(io_failure("prepare the copies"))?;
            copier(&copy.own, &copy.staged).map_err(io_failure("copy a conversation"))?;
            if !same_content(&copy.own, &copy.staged)
                .map_err(io_failure("check a copied conversation"))?
            {
                return Err(in_use());
            }
            copy.made = digest(&copy.staged).map_err(io_failure("inspect a copy"))?;
            change.copies.push(copy);
        }
        Ok(())
    }

    /// Gives the copies their names and puts the links in place. Something
    /// that wrote to the account's own files meanwhile refuses it, also once
    /// the links are there: those writes went to the folder kept aside.
    fn apply(&self, change: &Change, reached: &dyn Fn(&'static str)) -> Result<(), String> {
        for copy in &change.copies {
            rename_noreplace(&copy.staged, &copy.shared).map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => failure(
                    "account_conversations_conflict",
                    "a conversation with the same ID reached the shared folder meanwhile, so \
                     nothing was changed",
                ),
                _ => io_failure("add a conversation to the shared folder")(error),
            })?;
            reached("published");
        }
        self.require_closed(None)?;
        for (name, before) in &change.before {
            require_unchanged(&self.state.join(name), before)?;
        }
        for name in self.names() {
            self.link(name)?;
            reached("linked");
        }
        for (name, before) in &change.before {
            require_unchanged(&self.kept(name), before)?;
        }
        Ok(())
    }

    /// Puts the account back on its own folders, and takes the copies of this
    /// change out of the shared ones.
    fn take_back(&self, change: Change) -> Result<(), String> {
        for name in self.names() {
            let kept = std::fs::symlink_metadata(self.kept(name)).is_ok_and(|kept| kept.is_dir());
            let linked = self.place(name)? == Place::Linked;
            if linked && kept {
                exchange(&self.state.join(name), &self.kept(name))
                    .map_err(io_failure("put a conversation folder back"))?;
            }
            let link = if self.link_waits(name) {
                self.kept(name)
            } else if linked && !kept {
                // The account had no such folder.
                self.state.join(name)
            } else {
                continue;
            };
            std::fs::remove_file(link).map_err(io_failure("remove a link"))?;
        }
        let _ = std::fs::remove_dir(self.state.join(KEPT_FOLDER));
        // Nothing is taken out through a link that came in the way since.
        if self.require_real_shared().is_ok() {
            let copies = change.copies.into_iter().chain(change.published);
            for (conversation, copies) in by_conversation(copies) {
                self.take_conversation_back(&conversation, &copies, self.folders.records)?;
            }
        }
        Ok(())
    }

    /// Takes the copies of one conversation back, all or none. Somebody who
    /// went on in it may have changed one file, or only added one: the whole
    /// conversation stays, since its other files are needed to read that.
    /// `folders` are the ones that count: all that this change may undo.
    fn take_conversation_back(
        &self,
        conversation: &OsStr,
        copies: &[Copy],
        folders: &[&'static str],
    ) -> Result<(), String> {
        if !self.is_untouched(conversation, copies, folders, None)? {
            return Ok(());
        }
        let published: Vec<&Copy> = copies.iter().filter(|copy| copy.is_published()).collect();
        // The database leaves first and comes back last: without it, nothing
        // reads the files beside it. Then asked again, for a write between.
        for copy in published.iter().rev() {
            copy.take_back().map_err(io_failure("take a copy back"))?;
        }
        if self.has_others(conversation, copies, folders)?
            || !published.iter().all(|copy| copy.is_as_made(&copy.staged))
        {
            for copy in &published {
                rename_noreplace(&copy.staged, &copy.shared)
                    .map_err(io_failure("leave a continued conversation shared"))?;
            }
        }
        Ok(())
    }

    /// Whether the shared `folders` have of `conversation` only `copies`, as
    /// Dure made them, and no provider has it open.
    fn is_untouched(
        &self,
        conversation: &OsStr,
        copies: &[Copy],
        folders: &[&'static str],
        moving: Option<&str>,
    ) -> Result<bool, String> {
        let lock = self.shared.join(self.folders.locks);
        let closed = (moving.is_some() && conversation.to_str() == moving)
            || !is_held(&lock.join(lock_name(conversation)));
        Ok(closed
            && copies
                .iter()
                .all(|copy| !copy.is_published() || copy.is_as_made(&copy.shared))
            && !self.has_others(conversation, copies, folders)?)
    }

    /// Whether the shared folders have a file of `conversation` that is none
    /// of `copies`.
    fn has_others(
        &self,
        conversation: &OsStr,
        copies: &[Copy],
        folders: &[&'static str],
    ) -> Result<bool, String> {
        for folder in folders {
            let other = list(&self.shared.join(folder))?.into_iter().any(|entry| {
                group_of(&entry) == conversation
                    && !copies
                        .iter()
                        .any(|copy| copy.folder == *folder && copy.name == entry)
            });
            if other {
                return Ok(true);
            }
        }
        Ok(false)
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
        let link = |path: &Path| {
            std::os::unix::fs::symlink(self.shared.join(name), path)
                .map_err(io_failure("link a conversation folder"))
        };
        match self.place(name)? {
            Place::Linked => return Ok(()),
            Place::Absent => link(&place)?,
            Place::Own => {
                create_or_require_owned_directory(
                    &self.state.join(KEPT_FOLDER),
                    "kept conversations",
                    0o700,
                )?;
                if !self.link_waits(name) {
                    link(&self.kept(name))?;
                }
                exchange(&place, &self.kept(name))
                    .map_err(io_failure("exchange a conversation folder"))?;
                sync_parent_directory(&self.kept(name))?;
            }
        }
        sync_parent_directory(&place)?;
        Ok(())
    }

    /// Says in the account that its copies get their names now: which, and how
    /// each one looks, so that a later write to it shows after a crash too.
    fn mark(&self, change: &Change) -> Result<(), String> {
        let mut names = Vec::new();
        for copy in change.published.iter().chain(&change.copies) {
            let parts = [copy.made.as_bytes(), b" ", copy.folder.as_bytes(), b"/"];
            names.extend([&parts.concat(), copy.name.as_bytes(), b"\n"].concat());
        }
        let marker = self.marker();
        OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&marker)
            .and_then(|mut file| {
                file.write_all(&names)?;
                file.sync_all()
            })
            .map_err(io_failure("mark the account"))?;
        sync_parent_directory(&marker)?;
        Ok(())
    }

    /// Removes copies that never got their name: only Dure's own staging
    /// folder, and never through a link.
    fn clear_staging(&self) -> Result<(), String> {
        let staging = self.staging()?;
        match std::fs::symlink_metadata(&staging) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_failure("inspect unfinished copies")(error)),
            Ok(metadata) if metadata.is_dir() => {
                remove_copies(&staging).map_err(io_failure("remove unfinished copies"))
            }
            Ok(_) => Err(failure(
                "account_conversations_untrusted",
                "Dure's folder for unfinished copies is something else",
            )),
        }
    }

    /// Lets the account and the person's own provider know each other's
    /// projects, so that either goes on in a conversation the other began.
    fn introduce_projects(&self) -> Result<(), String> {
        let persons = self.shared_home()?.join(self.folders.projects);
        let own = self.directory.join(self.folders.projects);
        for (from, to) in [(&own, &persons), (&persons, &own)] {
            conversation_projects::introduce(from, to)
                .map_err(io_failure("add a project's record"))?;
        }
        Ok(())
    }

    /// Nothing of a change is left to finish.
    fn finish(&self) -> Result<(), String> {
        self.clear_staging()?;
        match std::fs::remove_file(self.marker()) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(io_failure("unmark the account")(error))
            }
            _ => Ok(()),
        }
    }
}

/// Copies by the conversation they belong to, each with its database last.
fn by_conversation(copies: impl IntoIterator<Item = Copy>) -> BTreeMap<OsString, Vec<Copy>> {
    let mut conversations: BTreeMap<OsString, Vec<Copy>> = BTreeMap::new();
    for copy in copies {
        conversations
            .entry(group_of(&copy.name))
            .or_default()
            .push(copy);
    }
    for copies in conversations.values_mut() {
        copies.sort_by_key(|copy| is_database(&copy.name));
    }
    conversations
}

fn is_database(name: &OsStr) -> bool {
    name.as_bytes().ends_with(b".db")
}

/// The entries of `own` that `other` lacks, by name. One `other` has with the
/// same content needs no copy. A conversation `other` has any other file of
/// refuses; a loose file stays where it is. `replaced` are entries of `other`
/// that Dure made and takes away first.
fn missing_in(
    own: &Path,
    other: &Path,
    replaced: &[&OsStr],
    moving: Option<&str>,
) -> Result<Vec<OsString>, Refusal> {
    let grouped = |entries: Vec<OsString>| {
        let mut groups: BTreeMap<OsString, Vec<OsString>> = BTreeMap::new();
        for entry in entries {
            groups.entry(group_of(&entry)).or_default().push(entry);
        }
        groups
    };
    let mut theirs = list(other)?;
    theirs.retain(|entry| !replaced.contains(&entry.as_os_str()));
    let theirs = grouped(theirs);
    let mut missing = Vec::new();
    for (group, members) in grouped(list(own)?) {
        let Some(present) = theirs.get(&group) else {
            missing.extend(members);
            continue;
        };
        // The source of the switch still writes: what it has now proves
        // nothing about what it will have.
        let open = moving.is_some() && group.to_str() == moving;
        let same = !open
            && present
                .iter()
                .try_fold(true, |same, member| -> std::io::Result<bool> {
                    Ok(same
                        && members.contains(member)
                        && same_content(&own.join(member), &other.join(member))?)
                })
                .map_err(io_failure("compare a conversation"))?;
        if same {
            missing.extend(
                members
                    .into_iter()
                    .filter(|member| !present.contains(member)),
            );
        } else if !members.iter().all(|member| is_loose_file(own, member)) {
            let conversation = group.to_string_lossy().into_owned();
            return Err(Refusal {
                check: failure(
                    "account_conversations_conflict",
                    format!(
                        "conversation {conversation} is already in the shared folder or the \
                         other account with other content, so nothing was changed"
                    ),
                ),
                fact: Some(RefusalFact::Conversation(conversation)),
            });
        }
    }
    // A database last: without it, nothing reads the files beside it.
    missing.sort_by_key(|name| (is_database(name), name.clone()));
    Ok(missing)
}

fn require_unchanged(folder: &Path, before: &[Stamp]) -> Result<(), String> {
    let now = stamps(folder).map_err(io_failure("read a conversation folder"))?;
    if now == before { Ok(()) } else { Err(in_use()) }
}

fn list(folder: &Path) -> Result<Vec<OsString>, String> {
    entries(folder).map_err(io_failure("list a conversation folder"))
}

fn create_parent(path: &Path) -> std::io::Result<()> {
    path.parent().map_or(Ok(()), |parent| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
    })
}

/// What an account that doesn't share the person's conversations yet keeps
/// to itself once it does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnConversations {
    /// The folder that will hold its own folders as they were.
    pub kept: PathBuf,
    /// How many files will be in that folder only, since the shared folder
    /// has others by their names. No conversation is ever among them.
    pub stays_behind: usize,
}

/// None for an account that shares the person's conversations, and for a
/// provider whose conversations are not in its account folders.
pub fn own_conversations(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Result<Option<OwnConversations>, String> {
    let Some(account) = Account::of(provider, home, account)? else {
        return Ok(None);
    };
    if account.is_shared()? {
        return Ok(None);
    }
    Ok(Some(OwnConversations {
        stays_behind: account.stays_behind()?,
        kept: account.state.join(KEPT_FOLDER),
    }))
}

/// Whether each of `accounts` could share its conversations once the provider
/// that has `moving` open in the first one stops. Nothing is changed.
pub fn check_shareable(
    provider: &str,
    home: &Path,
    accounts: &[&Path],
    moving: Option<&str>,
) -> Result<(), Refusal> {
    check_shareable_on(provider, home, accounts, moving, &Disk::of)
}

fn check_shareable_on(
    provider: &str,
    home: &Path,
    accounts: &[&Path],
    moving: Option<&str>,
    disk: &dyn Fn(&Path) -> std::io::Result<Disk>,
) -> Result<(), Refusal> {
    let mut own: Vec<Account> = Vec::new();
    let mut bytes = 0;
    for directory in accounts {
        let Some(account) = Account::of(provider, home, directory)? else {
            continue;
        };
        if account.is_shared()? {
            continue;
        }
        bytes += account.check(moving)?;
        // The first account's copies would be in the way of the second's.
        for other in &own {
            for name in account.folders.records {
                if account.place(name)? == Place::Own && other.place(name)? == Place::Own {
                    missing_in(
                        &account.state.join(name),
                        &other.state.join(name),
                        &[],
                        moving,
                    )?;
                }
            }
        }
        own.push(account);
    }
    // All of them are on the disk of the shared folders.
    match own.iter().find(|account| account.state.is_dir()) {
        Some(account) => {
            let disk = disk(&account.state).map_err(io_failure("measure the disk"))?;
            require_space(bytes, &disk)
        }
        None => Ok(()),
    }
}

/// Room to leave beside the copies, for whatever else writes meanwhile.
const SPARE_BYTES: u64 = 100_000_000;

/// Refuses copies that would fill the disk. One that clones files takes no
/// space for them.
fn require_space(bytes: u64, disk: &Disk) -> Result<(), Refusal> {
    let needed = bytes.saturating_add(bytes / 10).saturating_add(SPARE_BYTES);
    if bytes == 0 || disk.clones || disk.free >= needed {
        return Ok(());
    }
    Err(Refusal {
        check: failure(
            NO_SPACE,
            format!(
                "sharing copies {} of conversations, and this disk has {} free; make room for {} \
                 and try again. Nothing was changed",
                shown_size(bytes),
                shown_size(disk.free),
                shown_size(needed),
            ),
        ),
        fact: Some(RefusalFact::Room {
            needed,
            free: disk.free,
        }),
    })
}

fn shown_size(bytes: u64) -> String {
    let megabytes = bytes.div_ceil(1_000_000);
    if megabytes < 1000 {
        format!("{megabytes} MB")
    } else {
        format!("{}.{} GB", megabytes / 1000, megabytes % 1000 / 100)
    }
}

/// Whether `root`, an account's folder or the home, reaches `conversation`.
pub fn has_conversation(provider: &str, root: &Path, conversation: &str) -> bool {
    folders_of(provider).is_some_and(|folders| {
        entries(&root.join(folders.state).join(folders.databases)).is_ok_and(|entries| {
            entries
                .iter()
                .any(|entry| group_of(entry) == OsStr::new(conversation))
        })
    })
}

/// Makes `account` share the person's conversations, keeping its own folders
/// aside. Nothing changes for one that shares them already.
pub fn share_conversations(provider: &str, home: &Path, account: &Path) -> Result<(), String> {
    Account::of(provider, home, account)?.map_or(Ok(()), |account| account.share(&|_| {}))
}

/// Starts a new account on the person's conversations: one whose provider has
/// no folder in it yet, so there is nothing of its own to keep. Where that
/// can't be, as on another disk, the account keeps its own.
pub(super) fn share_new_account(provider: &str, home: &Path, account: &Path) {
    let shared = Account::of(provider, home, account).and_then(|account| match account {
        Some(account) if std::fs::symlink_metadata(&account.state).is_err() => {
            account.share(&|_| {})
        }
        _ => Ok(()),
    });
    report(shared, "a new account keeps its own conversations");
}

/// Makes the projects of `account` known to the person's own provider, and
/// through it to every account that shares the person's conversations, and the
/// other way round. Nothing for an account that keeps its own conversations.
pub fn introduce_projects(provider: &str, home: &Path, account: &Path) {
    if let Ok(Some(account)) = Account::of(provider, home, account)
        && account.is_shared() == Ok(true)
    {
        report(
            account.introduce_projects(),
            "a conversation's project is unknown to another account",
        );
    }
}

/// Readies `account` for a launch: finishes a change an interruption left,
/// makes the shared folders its links name where they are gone, and the
/// records of the projects their conversations name. What can't be done now
/// leaves the account on folders that are whole, so the launch goes on.
pub(super) fn prepare_launch(provider: &str, home: &Path, directory: &Path) {
    let Ok(Some(account)) = Account::of(provider, home, directory) else {
        return;
    };
    if account.marker().exists() {
        report(
            account.share(&|_| {}),
            "shared conversations are not finished",
        );
    }
    let dangles = |name| {
        account.place(name) == Ok(Place::Linked)
            && std::fs::metadata(account.shared.join(name)).is_err()
    };
    if account.names().any(dangles) {
        report(account.reserve_shared(), "a shared folder is missing");
    }
    introduce_projects(provider, home, directory);
}

fn report(result: Result<(), String>, what: &str) {
    if let Err(error) = result {
        let code = error
            .split_once(':')
            .map_or(error.as_str(), |(code, _)| code);
        eprintln!("{what}: {code}");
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

/// Whether `entry` of `folder` is a file that belongs to no conversation, such
/// as the system's `.DS_Store`. Anything that may be one is not: a folder, a
/// database with the files beside it, or a name that is an ID.
fn is_loose_file(folder: &Path, entry: &OsStr) -> bool {
    let group = group_of(entry);
    let group = group.as_bytes();
    let is_id = group.len() == 36
        && group
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() || *byte == b'-');
    let after_group = &entry.as_bytes()[group.len()..];
    !is_id
        && !after_group.starts_with(b".db")
        && std::fs::symlink_metadata(folder.join(entry)).is_ok_and(|metadata| !metadata.is_dir())
}

/// What the system drops into any folder.
fn is_system_clutter(name: &OsStr) -> bool {
    name == ".DS_Store" || name.as_bytes().starts_with(b"._")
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

#[cfg(test)]
#[path = "conversation_sharing_tests.rs"]
mod tests;
