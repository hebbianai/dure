//! Reviewed provider-profile overlay topology.

use super::codex_session_index::{self, SplitIndex};
use super::{
    FaultInjection, FileGeneration, OverlayPolicy, OverlayTransaction, PublishedPath,
    create_or_require_owned_directory, ensure_overlay_parent_directories, inspect_canonical_entry,
    lock_profile, require_canonical_entry, require_owned_real_directory, reviewed_overlay_policy,
    sync_parent_directory, typed_error,
};

/// Publish an account's links to the provider's shared state, for a launch
/// and for the usage check (#3866). Returns the provider's shared folder.
pub(super) fn publish_shared_links(
    home: &Path,
    account: &Path,
    policy: &OverlayPolicy,
    entries: SharedEntries,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
) -> Result<PathBuf, String> {
    let canonical = create_or_require_owned_directory(
        &home.join(policy.canonical_directory_name),
        "canonical provider state",
        0o700,
    )?;
    entries.reserve_reviewed_sources(&canonical, policy)?;
    entries.publish(&canonical, account, transaction, fault)?;
    Ok(canonical)
}
use super::regenerated_copy::RegeneratedCopy;
use std::fs::{DirBuilder, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Check the links a registered account needs before acquiring a checkout.
/// No home, file or lock is created here. Launch repeats the same inspection
/// under the profile lock before it publishes any links.
pub fn check_provider_profile_links(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Result<(), String> {
    let Ok(policy) = reviewed_overlay_policy(provider) else {
        return Ok(());
    };
    let account = require_owned_real_directory(account, "profile directory")?;
    SharedEntries::inspect(home, &account, policy).map(|_| ())
}

/// Read-only inspection of conflicting own entries in an account folder
/// (`credential_overlay_wrong_type` or `credential_overlay_wrong_target`).
/// Returns `None` when the folder has no conflicting own entries or cannot be
/// inspected, so unknown/unreadable status never blocks switching (#3530).
pub fn inspect_provider_profile_blocked_links(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Option<super::BlockedProfileLinks> {
    let policy = reviewed_overlay_policy(provider).ok()?;
    let account = require_owned_real_directory(account, "profile directory").ok()?;
    let entries = SharedEntries::inspect_raw(home, &account, policy).ok()?;
    let code = entries.blocked_code?;
    if !matches!(
        code,
        "credential_overlay_wrong_type" | "credential_overlay_wrong_target"
    ) {
        return None;
    }
    let (shown, hidden) = split_listed_names(&entries.blocked);
    Some(super::BlockedProfileLinks {
        check: code,
        entries: shown.iter().map(|name| (*name).to_string()).collect(),
        more: hidden.len(),
    })
}

/// Make a registered account's links to the provider's shared state, under
/// the profile lock, as a launch makes them, and touch nothing else. A
/// provider that runs in the folder outside a launch, as the usage check's
/// Codex App Server does, then writes its shared state through them. Without
/// them it writes copies the folder keeps as its own, and every launch
/// refuses those (#3866).
pub(crate) fn link_provider_profile_shared_state(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Result<(), String> {
    let Ok(policy) = reviewed_overlay_policy(provider) else {
        return Ok(());
    };
    // Only a provider's folder in an account root, never its own home.
    let account_root = require_owned_real_directory(
        account
            .parent()
            .filter(|root| root.file_name().is_some_and(|name| name == "accounts"))
            .ok_or_else(|| {
                typed_error(
                    "credential_directory_untrusted",
                    "profile is outside the provider account root",
                )
            })?,
        "account root",
    )?;
    let account = require_owned_real_directory(account, "profile directory")?;
    let profile_name = account
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.starts_with(&format!("{provider}-")))
        .ok_or_else(|| {
            typed_error(
                "credential_directory_untrusted",
                "profile is outside the provider account root",
            )
        })?;
    let _lock = lock_profile(&account_root, profile_name)?;
    let entries = SharedEntries::inspect(home, &account, policy)?;
    let mut transaction = OverlayTransaction::default();
    publish_shared_links(
        home,
        &account,
        policy,
        entries,
        &mut transaction,
        &mut FaultInjection::default(),
    )?;
    transaction.commit()
}

fn canonical_home(home: &Path, policy: &OverlayPolicy) -> Result<PathBuf, String> {
    let home = std::fs::canonicalize(home).map_err(|_| {
        typed_error(
            "credential_directory_untrusted",
            "provider home is unavailable",
        )
    })?;
    let canonical = home.join(policy.canonical_directory_name);
    inspect_canonical_entry(&canonical, true)?;
    Ok(canonical)
}

fn existing_canonical_directory(canonical: &Path, relative_path: &Path) -> Result<bool, String> {
    let mut source = canonical.to_path_buf();
    let mut has_component = false;
    for component in relative_path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(typed_error(
                "credential_overlay_policy_invalid",
                "shared tooling path must be relative",
            ));
        };
        has_component = true;
        source.push(name);
        if inspect_canonical_entry(&source, true)?.is_none() {
            return Ok(false);
        }
    }
    if !has_component {
        return Err(typed_error(
            "credential_overlay_policy_invalid",
            "shared tooling path must not be empty",
        ));
    }
    Ok(true)
}

#[derive(Clone, Copy)]
enum Link {
    Directory,
    AppendFile,
    CodexSessionIndex,
}

impl Link {
    fn create(self, source: &Path, destination: &Path) -> std::io::Result<()> {
        match self {
            Self::Directory => std::os::unix::fs::symlink(source, destination),
            Self::AppendFile | Self::CodexSessionIndex => std::fs::hard_link(source, destination),
        }
    }

    fn inspect(self, source: &Path, destination: &Path) -> Result<SharedEntry, String> {
        // The provider may have no shared state before the first launch.
        // An unreadable or untrusted source still blocks a missing link.
        let shared = inspect_canonical_entry(source, matches!(self, Self::Directory))?;
        self.inspect_entry(
            source,
            shared.as_ref(),
            destination,
            observed_entry(destination)?,
        )
    }

    fn inspect_entry(
        self,
        source: &Path,
        shared: Option<&std::fs::Metadata>,
        destination: &Path,
        observed: Option<std::fs::Metadata>,
    ) -> Result<SharedEntry, String> {
        let Some(mut entry) = observed else {
            return Ok(SharedEntry::Missing);
        };
        if matches!(self, Self::Directory)
            && entry.is_dir()
            && entry.uid() == unsafe { libc::geteuid() }
        {
            // This read is for the whole-profile refusal, including hidden
            // files. Only remove_dir can decide if the space is still empty.
            if std::fs::read_dir(destination).is_ok_and(|mut items| items.next().is_none()) {
                return Ok(SharedEntry::Replace(Existing::EmptyDirectory(
                    FileGeneration::from(&entry),
                )));
            }
            // An overlapping launch may already be publishing the link.
            // The provider's shared contents are not private account data.
            let Some(current) = observed_entry(destination)? else {
                return Ok(SharedEntry::Missing);
            };
            entry = current;
        }
        let matches = match self {
            Self::Directory if entry.is_symlink() => {
                std::fs::read_link(destination).map_err(|error| {
                    typed_error(
                        "credential_overlay_io",
                        format!("read shared directory target: {error}"),
                    )
                })? == source
            }
            Self::AppendFile | Self::CodexSessionIndex if entry.is_file() => {
                let Some(file) = shared else {
                    return Ok(SharedEntry::Blocked("credential_overlay_wrong_target"));
                };
                let same = (entry.dev(), entry.ino()) == (file.dev(), file.ino());
                if !same && matches!(self, Self::CodexSessionIndex) {
                    if let Err(code) =
                        codex_session_index::check_account(&entry, unsafe { libc::geteuid() })
                    {
                        return Ok(SharedEntry::Blocked(code));
                    }
                    let split = SplitIndex::inspect(source, file, destination, &entry)?;
                    return Ok(SharedEntry::Replace(Existing::SplitIndex(split)));
                }
                same
            }
            _ => return Ok(SharedEntry::Blocked("credential_overlay_wrong_type")),
        };
        Ok(if matches {
            SharedEntry::Shared(PublishedPath::from_metadata(
                destination.to_path_buf(),
                &entry,
            ))
        } else {
            SharedEntry::Blocked("credential_overlay_wrong_target")
        })
    }
}

fn observed_entry(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(typed_error(
            "credential_overlay_io",
            format!("inspect shared entry: {error}"),
        )),
    }
}

/// What the overlay found at one reviewed shared entry of a profile.
enum SharedEntry {
    Missing,
    Replace(Existing),
    /// The shared link is in place, published now or before.
    Shared(PublishedPath),
    /// An untrusted entry, separate history or other private content
    /// blocks the entire overlay. Carries the refusal code.
    Blocked(&'static str),
}

/// Only these reviewed entries can give way to a shared link.
enum Existing {
    EmptyDirectory(FileGeneration),
    Regenerated(FileGeneration, RegeneratedCopy),
    SplitIndex(SplitIndex),
}

struct PendingLink {
    name: &'static str,
    link: Link,
    existing: Option<Existing>,
}

/// Whether the owned directory inspected as `original` is still the one at
/// `destination`, unchanged.
fn same_directory(destination: &Path, original: FileGeneration) -> bool {
    std::fs::symlink_metadata(destination).is_ok_and(|current| {
        current.is_dir()
            && current.uid() == unsafe { libc::geteuid() }
            && current.mode() == original.mode
            && FileGeneration::from(&current).identity() == original.identity()
    })
}

impl PendingLink {
    fn publish(
        &self,
        source: &Path,
        destination: &Path,
        transaction: &mut OverlayTransaction,
        create: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<(), String> {
        let directory = matches!(self.link, Link::Directory);
        let shared = require_canonical_entry(source, directory)?;
        if let Some(Existing::Regenerated(original, copy)) = self.existing {
            if !same_directory(destination, original) || copy.found_at(destination).is_none() {
                return Err(blocked_error(
                    "credential_overlay_wrong_type",
                    &[folder(self.name)],
                ));
            }
            let set_aside = copy.set_aside(destination)?;
            if !set_aside.moved(original) {
                set_aside.put_back();
                return Err(blocked_error(
                    "credential_overlay_wrong_type",
                    &[folder(self.name)],
                ));
            }
            transaction.set_aside.push(set_aside);
        }
        if let Some(Existing::EmptyDirectory(original)) = self.existing {
            if !same_directory(destination, original) || std::fs::remove_dir(destination).is_err() {
                return Err(blocked_error(
                    "credential_overlay_wrong_type",
                    &[folder(self.name)],
                ));
            }
            transaction.removed_directories.push(RemovedDirectory {
                path: destination.to_path_buf(),
                mode: original.mode & 0o7777,
            });
        }
        create(source, destination).map_err(|error| {
            typed_error(
                "credential_overlay_io",
                format!("create shared link: {error}"),
            )
        })?;
        // Keep the identity that passed the link check. Rollback must never
        // take ownership of an unrelated entry at this path.
        let changed = || blocked_error("credential_overlay_wrong_target", &[folder(self.name)]);
        let SharedEntry::Shared(published) = self.link.inspect_entry(
            source,
            Some(&shared),
            destination,
            observed_entry(destination)?,
        )?
        else {
            return Err(changed());
        };
        transaction.record_created(published);
        // A provider can append to shared history throughout a launch.
        // Recheck the source identity once rollback owns the verified link.
        let current = require_canonical_entry(source, directory)?;
        if (current.dev(), current.ino()) != (shared.dev(), shared.ino()) {
            return Err(changed());
        }
        sync_parent_directory(destination)?;
        Ok(())
    }
}

pub(super) struct RemovedDirectory {
    path: PathBuf,
    mode: u32,
}

impl RemovedDirectory {
    pub(super) fn restore(&self) -> std::io::Result<()> {
        // Exclusive creation leaves any later occupant alone. Set the old
        // mode on the directory handle so the umask cannot narrow it.
        DirBuilder::new().mode(0o700).create(&self.path)?;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.path)?
            .set_permissions(std::fs::Permissions::from_mode(self.mode))?;
        let _ = sync_parent_directory(&self.path);
        Ok(())
    }
}

/// The longest run of names one refusal lists before counting the rest, so
/// it stays a short line within the backend's public check of 240 bytes.
const LISTED_NAME_BYTES: usize = 80;

/// Inspect the whole layout before publishing anything, so one refusal
/// names every conflict and a blocked account keeps all its own entries.
#[derive(Default)]
pub(super) struct SharedEntries {
    tooling: Vec<&'static str>,
    pending: Vec<PendingLink>,
    blocked: Vec<&'static str>,
    blocked_code: Option<&'static str>,
}

impl SharedEntries {
    pub(super) fn inspect(
        home: &Path,
        account: &Path,
        policy: &OverlayPolicy,
    ) -> Result<Self, String> {
        let entries = Self::inspect_raw(home, account, policy)?;
        if let Some(code) = entries.blocked_code {
            return Err(blocked_error(code, &entries.blocked));
        }
        Ok(entries)
    }

    fn inspect_raw(home: &Path, account: &Path, policy: &OverlayPolicy) -> Result<Self, String> {
        let canonical = &canonical_home(home, policy)?;
        let mut entries = Self::default();
        for &name in policy.shared_directories {
            let copy = policy
                .regenerated_copy
                .filter(|copy| copy.directory == name);
            entries.record(name, Link::Directory, canonical, account, copy)?;
        }
        for &name in policy.shared_tooling_directories {
            let path = Path::new(name);
            if !existing_canonical_directory(canonical, path)? {
                continue;
            }
            // Never inspect a nested entry through a blocked account parent.
            if path
                .parent()
                .is_some_and(|parent| existing_canonical_directory(account, parent).is_err())
            {
                entries.block(name, "credential_overlay_wrong_type");
                continue;
            }
            entries.tooling.push(name);
            entries.record(name, Link::Directory, canonical, account, None)?;
        }
        for &name in policy.append_files {
            let link = if policy.codex_session_index == Some(name) {
                Link::CodexSessionIndex
            } else {
                Link::AppendFile
            };
            entries.record(name, link, canonical, account, None)?;
        }
        Ok(entries)
    }

    fn record(
        &mut self,
        name: &'static str,
        link: Link,
        canonical: &Path,
        account: &Path,
        copy: Option<RegeneratedCopy>,
    ) -> Result<(), String> {
        if let Some(original) = copy.and_then(|copy| copy.found_at(&account.join(name))) {
            // An unreadable or untrusted source still blocks, as for a
            // missing link.
            inspect_canonical_entry(&canonical.join(name), true)?;
            self.pending.push(PendingLink {
                name,
                link,
                existing: copy.map(|copy| Existing::Regenerated(original, copy)),
            });
            return Ok(());
        }
        let existing = match link.inspect(&canonical.join(name), &account.join(name))? {
            SharedEntry::Missing => None,
            SharedEntry::Replace(existing) => Some(existing),
            SharedEntry::Shared(_) => return Ok(()),
            SharedEntry::Blocked(code) => {
                self.block(name, code);
                return Ok(());
            }
        };
        self.pending.push(PendingLink {
            name,
            link,
            existing,
        });
        Ok(())
    }

    fn block(&mut self, name: &'static str, code: &'static str) {
        self.blocked_code.get_or_insert(code);
        let folder = folder(name);
        if !self.blocked.contains(&folder) {
            self.blocked.push(folder);
        }
    }

    fn reserve_reviewed_sources(
        &self,
        canonical: &Path,
        policy: &OverlayPolicy,
    ) -> Result<(), String> {
        for name in policy.shared_directories {
            reserve_directory(&canonical.join(name))?;
        }
        for &name in policy.append_files {
            // A split requires its existing source. If it disappeared after
            // inspection, let repair refuse it under the two Codex locks.
            let split = self.pending.iter().any(|entry| {
                entry.name == name && matches!(entry.existing, Some(Existing::SplitIndex(_)))
            });
            if !split {
                reserve_append_file(&canonical.join(name))?;
            }
        }
        Ok(())
    }

    pub(super) fn publish(
        self,
        canonical: &Path,
        account: &Path,
        transaction: &mut OverlayTransaction,
        fault: &mut FaultInjection,
    ) -> Result<(), String> {
        // A repeat launch secures the parent even when the link is current.
        for name in self.tooling {
            ensure_overlay_parent_directories(account, Path::new(name), transaction, fault)?;
        }
        for entry in self.pending {
            let source = canonical.join(entry.name);
            let destination = account.join(entry.name);
            if let Some(Existing::SplitIndex(split)) = entry.existing {
                split.repair(&source, &destination, transaction, fault)?;
                continue;
            }
            entry.publish(&source, &destination, transaction, |source, destination| {
                entry.link.create(source, destination)
            })?;
            fault.after_mutation()?;
        }
        Ok(())
    }
}

/// Only name the top folder to keep paths out of the refusal.
fn folder(name: &str) -> &str {
    name.split('/').next().unwrap_or(name)
}

fn blocked_error(code: &str, names: &[&str]) -> String {
    typed_error(
        code,
        format!(
            "the account folder has its own {} where Dure links the shared ones from \
             the provider's home; leave them intact; use another account or add a new one",
            listed_names(names)
        ),
    )
}

fn split_listed_names<'a>(names: &'a [&'a str]) -> (&'a [&'a str], &'a [&'a str]) {
    let mut bytes = 0;
    let listed = names
        .iter()
        .take_while(|name| {
            bytes += name.len() + ", ".len();
            bytes <= LISTED_NAME_BYTES + ", ".len()
        })
        .count()
        .max(1);
    names.split_at(listed)
}

/// "a, b and c", or "a, b and 3 more" once the names pass the byte budget.
fn listed_names(names: &[&str]) -> String {
    match split_listed_names(names) {
        ([only], []) => (*only).to_string(),
        ([shown @ .., last], []) => format!("{} and {last}", shown.join(", ")),
        (shown, hidden) => format!("{} and {} more", shown.join(", "), hidden.len()),
    }
}

pub(super) fn reserve_directory(path: &Path) -> Result<(), String> {
    let created = match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {
                    if let Err(error) =
                        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                    {
                        let _ = std::fs::remove_dir(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("secure canonical shared directory: {error}"),
                        ));
                    }
                    true
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                Err(error) => {
                    return Err(typed_error(
                        "credential_overlay_io",
                        format!("reserve canonical shared directory: {error}"),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect canonical shared directory: {error}"),
            ));
        }
    };
    require_canonical_entry(path, true)?;
    if created {
        sync_parent_directory(path)?;
    }
    Ok(())
}

fn reserve_append_file(path: &Path) -> Result<(), String> {
    let created = match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)
            {
                Ok(file) => {
                    if let Err(error) =
                        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                    {
                        drop(file);
                        let _ = std::fs::remove_file(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("secure canonical append file: {error}"),
                        ));
                    }
                    if let Err(error) = file.sync_all() {
                        drop(file);
                        let _ = std::fs::remove_file(path);
                        return Err(typed_error(
                            "credential_overlay_io",
                            format!("sync canonical append file: {error}"),
                        ));
                    }
                    true
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
                Err(error) => {
                    return Err(typed_error(
                        "credential_overlay_io",
                        format!("reserve canonical append file: {error}"),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(typed_error(
                "credential_overlay_io",
                format!("inspect canonical append file: {error}"),
            ));
        }
    };
    require_canonical_entry(path, false)?;
    if created {
        sync_parent_directory(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod empty_directory_tests;

#[cfg(test)]
mod tests {
    use super::super::{
        CODEX_APPEND_FILES, CODEX_SHARED_DIRECTORIES, prepare_claude_overlay,
        prepare_codex_overlay_for_test,
    };
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    const MOVE_OUT: &str = "where Dure links the shared ones from the provider's home; \
                            leave them intact; use another account or add a new one";

    fn has_no_entry(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_err()
    }

    #[test]
    fn preflight_reads_all_conflicts_without_creating_the_overlay() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(account.join("sessions")).unwrap();
        std::fs::write(account.join("sessions/own"), b"private").unwrap();
        std::fs::write(account.join("history.jsonl"), b"own history").unwrap();
        let check = || super::check_provider_profile_links("codex", home, &account);
        let refusal = check().unwrap_err();
        assert!(refusal.contains("sessions and history.jsonl"), "{refusal}");
        assert!(!home.join(".codex").exists());
        assert!(!home.join(".dure/accounts/.overlay-locks").exists());
        assert!(has_no_entry(&account.join("plugins")));
        assert_eq!(
            prepare_codex_overlay_for_test(home, &account, None).unwrap_err(),
            refusal
        );
        assert_eq!(check().unwrap_err(), refusal);
        let blocked =
            super::inspect_provider_profile_blocked_links("codex", home, &account).unwrap();
        assert_eq!(blocked.check, "credential_overlay_wrong_type");
        assert_eq!(blocked.entries, vec!["sessions", "history.jsonl"]);
        assert_eq!(blocked.more, 0);
        assert_eq!(
            super::inspect_provider_profile_blocked_links("codex", home, &home.join("missing")),
            None
        );
    }

    #[test]
    fn preflight_refuses_an_untrusted_source_before_the_account_link_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir(home.join(".codex")).unwrap();
        std::os::unix::fs::symlink(home, home.join(".codex/skills")).unwrap();
        let error = super::check_provider_profile_links("codex", home, &account).unwrap_err();
        assert!(error.starts_with("credential_overlay_source_untrusted:"));
        assert!(has_no_entry(&account.join("skills")));
    }

    #[test]
    fn preflight_preserves_permissions_and_distinguishes_inaccessible_links_from_conflicts() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = home.join(".dure/accounts/codex-work");
        let canonical = home.join(".codex");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir_all(canonical.join("packages/standalone")).unwrap();
        prepare_codex_overlay_for_test(home, &account, None).unwrap();
        for folder in [canonical, account.join("packages")] {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o600)).unwrap();
            let error = super::check_provider_profile_links("codex", home, &account).unwrap_err();
            assert!(
                error.starts_with("credential_overlay_io: inspect "),
                "{error}"
            );
            assert_eq!(std::fs::metadata(&folder).unwrap().mode() & 0o777, 0o600);
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            super::check_provider_profile_links("codex", home, &account).unwrap();
        }
    }

    #[test]
    fn empty_canonical_profile_reserves_exact_topology_before_provider_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();

        super::check_provider_profile_links("codex", &home, &account).unwrap();
        let canonical = std::fs::canonicalize(canonical).unwrap();
        for name in CODEX_SHARED_DIRECTORIES {
            let source = canonical.join(name);
            let source_metadata = std::fs::symlink_metadata(&source).unwrap();
            assert!(source_metadata.is_dir());
            assert!(!source_metadata.file_type().is_symlink());
            assert_eq!(source_metadata.permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::read_link(account.join(name)).unwrap(), source);
        }
        for name in CODEX_APPEND_FILES {
            let source = std::fs::metadata(canonical.join(name)).unwrap();
            let overlay = std::fs::metadata(account.join(name)).unwrap();
            assert_eq!((source.dev(), source.ino()), (overlay.dev(), overlay.ino()));
            assert_eq!(source.permissions().mode() & 0o777, 0o600);
        }

        std::fs::write(account.join("sessions/provider-created"), b"shared").unwrap();
        assert_eq!(
            std::fs::read(canonical.join("sessions/provider-created")).unwrap(),
            b"shared"
        );
    }

    #[test]
    fn existing_codex_profile_converges_onto_canonical_standalone_tooling() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(canonical.join("auth.json"), b"canonical auth").unwrap();
        std::fs::write(account.join("auth.json"), b"work auth").unwrap();

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        assert!(!account.join("packages").exists());

        let standalone = canonical.join("packages/standalone");
        std::fs::create_dir_all(standalone.join("current")).unwrap();
        std::fs::write(standalone.join("current/codex"), b"provider binary").unwrap();

        let interrupted = prepare_codex_overlay_for_test(&home, &account, Some(2)).unwrap_err();
        assert!(interrupted.starts_with("credential_overlay_fault_injected:"));
        assert!(!account.join("packages").exists());

        prepare_codex_overlay_for_test(&home, &account, None).unwrap();

        assert_eq!(
            std::fs::read_link(account.join("packages/standalone")).unwrap(),
            std::fs::canonicalize(standalone).unwrap()
        );
        assert_eq!(
            std::fs::read(account.join("packages/standalone/current/codex")).unwrap(),
            b"provider binary"
        );
        assert_eq!(
            std::fs::read(account.join("auth.json")).unwrap(),
            b"work auth"
        );
        assert_eq!(
            std::fs::read(canonical.join("auth.json")).unwrap(),
            b"canonical auth"
        );

        let packages = account.join("packages");
        let mode = || std::fs::metadata(&packages).unwrap().mode() & 0o777;
        std::fs::set_permissions(&packages, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::check_provider_profile_links("codex", &home, &account).unwrap();
        assert_eq!(mode(), 0o755);
        prepare_codex_overlay_for_test(&home, &account, None).unwrap();
        assert_eq!(mode(), 0o700);

        let second_account = home.join(".dure/accounts/codex-personal");
        std::fs::create_dir(&second_account).unwrap();
        prepare_codex_overlay_for_test(&home, &second_account, None).unwrap();
        assert_eq!(
            std::fs::read_link(second_account.join("packages/standalone")).unwrap(),
            std::fs::canonicalize(canonical.join("packages/standalone")).unwrap()
        );
    }

    #[test]
    fn canonical_tooling_rejects_a_symlinked_parent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        let external_packages = tmp.path().join("external-packages");
        std::fs::create_dir(&external_packages).unwrap();
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        std::os::unix::fs::symlink(&external_packages, canonical.join("packages")).unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert!(error.starts_with("credential_overlay_source_untrusted:"));
        assert!(!account.join("packages").exists());
    }

    #[test]
    fn a_linked_tooling_parent_is_a_conflict_alongside_other_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(home.join(".codex/packages/standalone")).unwrap();
        std::fs::create_dir_all(account.join("sessions/own")).unwrap();
        let elsewhere = home.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, account.join("packages")).unwrap();
        let error = super::check_provider_profile_links("codex", home, &account).unwrap_err();
        assert!(error.contains("sessions and packages"), "{error}");
        assert_eq!(
            prepare_codex_overlay_for_test(home, &account, None).unwrap_err(),
            error
        );
        assert!(has_no_entry(&elsewhere.join("standalone")));
    }

    #[test]
    fn private_entry_cannot_claim_an_absent_canonical_shared_path() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(account.join("sessions")).unwrap();
        std::fs::write(account.join("sessions/private"), b"preserve").unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert!(error.starts_with("credential_overlay_wrong_type:"));
        assert_eq!(
            std::fs::read(account.join("sessions/private")).unwrap(),
            b"preserve"
        );
        assert!(has_no_entry(&canonical.join("sessions")));
    }

    /// The provider started with the profile as its own home leaves real
    /// folders and history where the overlay links the shared ones. A single
    /// refusal names every entry to move, publishes nothing and keeps them.
    #[test]
    fn a_profile_the_provider_ran_in_names_every_entry_to_move_out() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".claude");
        let account = home.join(".dure/accounts/claude-work");
        std::fs::create_dir_all(&canonical).unwrap();
        std::fs::create_dir_all(account.join("projects/-work")).unwrap();
        std::fs::write(account.join("projects/-work/turn.jsonl"), b"own turn").unwrap();
        std::fs::create_dir_all(account.join("plugins/store")).unwrap();
        std::fs::create_dir_all(account.join("sessions/own")).unwrap();
        std::fs::write(account.join("history.jsonl"), b"own history").unwrap();

        let error = prepare_claude_overlay(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_type: the account folder has its own plugins, \
                 projects, sessions and history.jsonl {MOVE_OUT}"
            )
        );
        assert!(has_no_entry(&account.join("agents")));
        assert!(has_no_entry(&account.join("skills")));
        assert_eq!(
            std::fs::read(account.join("projects/-work/turn.jsonl")).unwrap(),
            b"own turn"
        );
        assert_eq!(
            std::fs::read(account.join("history.jsonl")).unwrap(),
            b"own history"
        );

        let moved = tmp.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        for name in ["plugins", "projects", "sessions", "history.jsonl"] {
            std::fs::rename(account.join(name), moved.join(name)).unwrap();
        }
        prepare_claude_overlay(&home, &account, None).unwrap();
        assert_eq!(
            std::fs::read_link(account.join("projects")).unwrap(),
            std::fs::canonicalize(canonical.join("projects")).unwrap()
        );
    }

    /// Mixed refusals keep the first entry's code, which the app's recovery
    /// reads, and a nested shared path is named by the folder to move.
    #[test]
    fn a_refusal_keeps_the_first_code_and_names_nested_paths_by_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let canonical = home.join(".codex");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(canonical.join("packages/standalone")).unwrap();
        std::fs::create_dir_all(account.join("packages/standalone/own")).unwrap();
        std::fs::create_dir_all(account.join("sessions/own")).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, account.join("plugins")).unwrap();

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_target: the account folder has its own plugins, \
                 sessions and packages {MOVE_OUT}"
            )
        );
        assert!(has_no_entry(&account.join("memories")));
        assert!(account.join("packages/standalone").is_dir());
    }

    /// Every reviewed entry blocked still fits one short line the backend
    /// passes to the client, so the refusal never degrades to its bare code.
    #[test]
    fn a_long_list_of_entries_to_move_stays_one_bounded_line() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let account = home.join(".dure/accounts/codex-work");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        for name in CODEX_SHARED_DIRECTORIES {
            std::fs::create_dir_all(account.join(name).join("own")).unwrap();
        }
        for name in CODEX_APPEND_FILES {
            std::fs::write(account.join(name), b"own").unwrap();
        }

        let error = prepare_codex_overlay_for_test(&home, &account, None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "credential_overlay_wrong_type: the account folder has its own attachments, \
                 memories, plugins, rules, sessions, shell_snapshots, skills and 3 more \
                 {MOVE_OUT}"
            )
        );
    }
}
