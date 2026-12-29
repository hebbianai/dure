use crate::overlay_topology::{blocked_links, check_links, link_shared_state};
use crate::prepare_codex_overlay_for_test;
use crate::regenerated_copy::{SetAside, take_reported};
use dure_private_files::{Entry, FileId};
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const STAGE: &str = ".session_index.jsonl.dure-stage";
const INDEX: &str = "session_index.jsonl";
const LOCK: &str = "session_index.jsonl.lock";
const COMMON: &[u8] = b"{\"id\":1,\"thread_name\":\"keep\"}\n";
const DELETED: &[u8] = b"{\"id\":2,\"thread_name\":\"deleted\"}\n";

fn identity(path: &Path) -> FileId {
    Entry::at(path).unwrap().id()
}

fn append(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn rewrite(path: &Path, bytes: &[u8]) {
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes).unwrap();
    fs::rename(temp, path).unwrap();
}

fn names(folder: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    entries
}

fn kept(account: &Path) -> Vec<PathBuf> {
    names(account)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("session_index.jsonl.codex-split-")
        })
        .collect()
}

struct Split {
    home: tempfile::TempDir,
    account: PathBuf,
    canonical: PathBuf,
    own: PathBuf,
    shared: PathBuf,
    merged: Vec<u8>,
}

impl Split {
    fn new(delete_in_account: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join(".dure/accounts/codex-work");
        let canonical = home.path().join(".codex");
        let own = account.join(INDEX);
        let shared = canonical.join(INDEX);
        fs::create_dir_all(&account).unwrap();
        prepare_codex_overlay_for_test(home.path(), &account, None).unwrap();
        assert_eq!(identity(&own), identity(&shared));
        fs::write(&shared, [COMMON, DELETED].concat()).unwrap();
        // Codex deletes a name by renaming a new index over one of the links.
        rewrite(if delete_in_account { &own } else { &shared }, COMMON);
        assert_ne!(identity(&own), identity(&shared));
        append(&shared, b"home");
        append(&own, b"work\n\nwork\nraw-\xff");
        let mut merged = fs::read(&shared).unwrap();
        merged.push(b'\n');
        if !delete_in_account {
            merged.extend_from_slice(DELETED);
        }
        merged.extend_from_slice(b"work\nraw-\xff\n");
        Self {
            home,
            account,
            canonical,
            own,
            shared,
            merged,
        }
    }

    fn launch(&self) -> Result<(), String> {
        prepare_codex_overlay_for_test(self.home.path(), &self.account, None).map(|_| ())
    }

    fn assert_merged(&self) {
        assert_eq!(identity(&self.own), identity(&self.shared));
        assert_eq!(fs::read(&self.shared).unwrap(), self.merged);
    }
}

fn check_delete(delete_in_account: bool) {
    for usage_check in [false, true] {
        let split = Split::new(delete_in_account);
        let home = split.home.path();
        let other = home.join(".dure/accounts/codex-other");
        fs::create_dir(&other).unwrap();
        prepare_codex_overlay_for_test(home, &other, None).unwrap();
        let original = identity(&split.shared);
        let account_inode = identity(&split.own);
        assert_eq!(identity(&other.join(INDEX)), original);
        let before = || {
            (
                names(&split.account),
                names(&split.canonical),
                fs::read(&split.own).unwrap(),
                fs::read(&split.shared).unwrap(),
            )
        };
        let saved = before();
        take_reported();
        check_links("codex", home, &split.account).unwrap();
        assert_eq!(blocked_links("codex", home, &split.account), None);
        assert_eq!(before(), saved);
        assert_eq!(identity(&split.own), account_inode);
        assert_eq!(identity(&split.shared), original);
        assert!(!split.account.join(LOCK).exists() && !split.canonical.join(LOCK).exists());
        assert!(kept(&split.account).is_empty());

        if usage_check {
            link_shared_state("codex", home, &split.account).unwrap();
        } else {
            split.launch().unwrap();
        }
        split.assert_merged();
        assert_eq!(identity(&split.shared), original);
        assert_eq!(identity(&other.join(INDEX)), original);
        assert_eq!(fs::read(other.join(INDEX)).unwrap(), split.merged);
        let backups = kept(&split.account);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), saved.2);
        assert_eq!(take_reported(), [SetAside::CodexSessionIndex]);

        split.launch().unwrap();
        split.assert_merged();
        assert_eq!(kept(&split.account), backups);
        assert!(take_reported().is_empty());
    }
}

#[test]
fn codex_delete_in_the_account_rejoins_the_shared_index() {
    check_delete(true);
}

#[test]
fn codex_delete_in_the_canonical_home_rejoins_the_shared_index() {
    check_delete(false);
}

#[test]
fn every_interrupted_repair_rolls_back_and_can_be_retried() {
    for step in 1.. {
        let split = Split::new(true);
        let original = identity(&split.own);
        let contents = fs::read(&split.own).unwrap();
        let source = identity(&split.shared);
        // Also stop after a later overlay mutation, beyond the relink.
        fs::write(split.canonical.join("version.json"), b"{}").unwrap();
        take_reported();
        let result = prepare_codex_overlay_for_test(split.home.path(), &split.account, Some(step));
        if let Err(error) = &result {
            assert!(
                error.starts_with("credential_overlay_fault_injected:"),
                "{step}: {error}"
            );
            assert_eq!(identity(&split.own), original);
            assert_eq!(fs::read(&split.own).unwrap(), contents);
            assert_eq!(fs::read(&split.shared).unwrap(), split.merged);
            assert!(kept(&split.account).is_empty());
            assert!(!split.account.join(STAGE).exists());
            assert!(take_reported().is_empty());
            split.launch().unwrap();
        } else {
            assert!(step > 5);
        }
        split.assert_merged();
        assert_eq!(identity(&split.shared), source);
        assert!(!split.account.join(STAGE).exists());
        assert_eq!(take_reported(), [SetAside::CodexSessionIndex]);
        if result.is_ok() {
            break;
        }
    }
}

#[test]
fn a_restart_finishes_each_on_disk_step_even_without_rollback() {
    for step in 1..=4 {
        let split = Split::new(false);
        let contents = fs::read(&split.own).unwrap();
        let source = identity(&split.shared);
        let backup = split.account.join("session_index.jsonl.codex-split-1");
        let stage = split.account.join(STAGE);
        // Simulate process death right after append, backup, staging or publication.
        let prefix = fs::read(&split.shared).unwrap();
        append(
            &split.shared,
            split.merged.strip_prefix(prefix.as_slice()).unwrap(),
        );
        if step >= 2 {
            fs::hard_link(&split.own, &backup).unwrap();
        }
        if step >= 3 {
            fs::hard_link(&split.shared, &stage).unwrap();
        }
        if step == 4 {
            fs::rename(&stage, &split.own).unwrap();
        }
        split.launch().unwrap();
        split.assert_merged();
        assert_eq!(identity(&split.shared), source);
        assert!(!stage.exists());
        if step >= 2 {
            assert_eq!(fs::read(backup).unwrap(), contents);
        }
        assert!(
            kept(&split.account)
                .iter()
                .any(|path| fs::read(path).unwrap() == contents)
        );
    }
}

#[test]
fn an_append_after_publication_does_not_prevent_rollback() {
    let split = Split::new(true);
    let original = identity(&split.own);
    let contents = fs::read(&split.own).unwrap();
    let linked = crate::linked_profile::prepare_links(
        split.home.path(),
        &split.account,
        &crate::CODEX_OVERLAY_POLICY,
        &mut crate::FaultInjection::default(),
    )
    .unwrap();
    split.assert_merged();
    append(&split.shared, b"later\n");
    drop(linked);
    assert_eq!(identity(&split.own), original);
    assert_eq!(fs::read(&split.own).unwrap(), contents);
    assert_eq!(
        fs::read(&split.shared).unwrap(),
        [split.merged.as_slice(), b"later\n"].concat()
    );
    assert!(kept(&split.account).is_empty());
}

#[test]
fn a_codex_writer_in_either_home_can_finish_before_the_merge() {
    for in_account in [true, false] {
        let mut split = Split::new(true);
        let (lock, index) = if in_account {
            (split.account.join(LOCK), &split.own)
        } else {
            (split.canonical.join(LOCK), &split.shared)
        };
        let held = crate::platform::open_providers_lock(&lock).unwrap();
        let original = identity(&lock);
        fs2::FileExt::lock_exclusive(&held).unwrap();
        let profile =
            crate::open_profile_lock(split.account.parent().unwrap(), "codex-work").unwrap();
        std::thread::scope(|scope| {
            let repair = scope.spawn(|| split.launch());
            // Wait for Dure to enter the profile lock while Codex owns the index.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                assert!(!repair.is_finished() && Instant::now() < deadline);
                match fs2::FileExt::try_lock_exclusive(&profile) {
                    Ok(()) => fs2::FileExt::unlock(&profile).unwrap(),
                    Err(error)
                        if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                    {
                        break;
                    }
                    Err(error) => panic!("{error}"),
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            append(index, b"\nconcurrent\n");
            drop(held);
            repair.join().unwrap().unwrap();
        });
        assert_eq!(identity(&lock), original);
        if in_account {
            split.merged.extend_from_slice(b"concurrent\n");
        } else {
            let offset = COMMON.len() + DELETED.len() + b"home\n".len();
            split
                .merged
                .splice(offset..offset, b"concurrent\n".iter().copied());
        }
        split.assert_merged();
        for folder in [&split.account, &split.canonical] {
            let path = folder.join(LOCK);
            #[cfg(unix)]
            assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o600);
            let lock = crate::platform::open_providers_lock(&path).unwrap();
            fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        }
    }
}

#[test]
fn a_busy_lock_in_either_home_times_out_without_changing_the_indexes() {
    for in_account in [true, false] {
        let split = Split::new(false);
        let path = if in_account {
            &split.account
        } else {
            &split.canonical
        }
        .join(LOCK);
        let held = crate::platform::open_providers_lock(&path).unwrap();
        fs2::FileExt::lock_exclusive(&held).unwrap();
        let original = identity(&path);
        let before = split.snapshot();
        let error =
            std::thread::scope(|scope| scope.spawn(|| split.launch()).join().unwrap().unwrap_err());
        assert!(
            error.starts_with("credential_overlay_lock_failed:"),
            "{error}"
        );
        assert_eq!(split.snapshot(), before);
        assert_eq!(identity(&path), original);
        assert!(kept(&split.account).is_empty());
        drop(held);
        split.launch().unwrap();
        split.assert_merged();
    }
}

#[test]
fn an_untrusted_lock_is_never_followed_or_replaced() {
    for directory in [true, false] {
        let split = Split::new(false);
        let lock = split.account.join(LOCK);
        if directory {
            fs::create_dir(&lock).unwrap();
        } else {
            symlink(&split.shared, &lock).unwrap();
        }
        let original = identity(&lock);
        let before = split.snapshot();
        let error = split.launch().unwrap_err();
        assert!(
            error.starts_with("credential_overlay_lock_untrusted:"),
            "{error}"
        );
        assert_eq!(identity(&lock), original);
        assert_eq!(split.snapshot(), before);
        assert!(kept(&split.account).is_empty());
    }
}

impl Split {
    fn snapshot(&self) -> [(FileId, Vec<u8>); 2] {
        [&self.own, &self.shared].map(|path| (identity(path), fs::read(path).unwrap()))
    }

    fn refused(&self, code: &str) {
        let error = check_links("codex", self.home.path(), &self.account).unwrap_err();
        assert!(error.starts_with(code), "{error}");
        assert_eq!(self.launch().unwrap_err(), error);
        assert!(kept(&self.account).is_empty());
        assert!(!self.account.join(LOCK).exists() && !self.canonical.join(LOCK).exists());
    }
}

#[cfg(unix)]
fn a_pipe_and_a_socket_are_refused(split: &Split) {
    let pipe = std::ffi::CString::new(split.own.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    split.refused("credential_overlay_wrong_type:");
    assert!(
        fs::symlink_metadata(&split.own)
            .unwrap()
            .file_type()
            .is_fifo()
    );
    fs::remove_file(&split.own).unwrap();

    // Keep the bind path short enough for macOS's sockaddr_un.
    let short = split.home.path().join("s");
    let socket = std::os::unix::net::UnixListener::bind(&short).unwrap();
    fs::rename(short, &split.own).unwrap();
    split.refused("credential_overlay_wrong_type:");
    assert!(
        fs::symlink_metadata(&split.own)
            .unwrap()
            .file_type()
            .is_socket()
    );
    drop(socket);
}

#[test]
fn only_a_plain_index_with_a_real_canonical_source_can_be_repaired() {
    let split = Split::new(true);
    let source = fs::read(&split.shared).unwrap();
    fs::remove_file(&split.own).unwrap();
    symlink(&split.shared, &split.own).unwrap();
    split.refused("credential_overlay_wrong_type:");
    assert_eq!(fs::read_link(&split.own).unwrap(), split.shared);
    fs::remove_file(&split.own).unwrap();
    fs::create_dir(&split.own).unwrap();
    split.refused("credential_overlay_wrong_type:");
    assert!(split.own.is_dir());
    fs::remove_dir(&split.own).unwrap();
    #[cfg(unix)]
    a_pipe_and_a_socket_are_refused(&split);
    assert_eq!(fs::read(&split.shared).unwrap(), source);

    let split = Split::new(true);
    let original = fs::read(&split.own).unwrap();
    fs::remove_file(&split.shared).unwrap();
    split.refused("credential_overlay_wrong_target:");
    assert!(!split.shared.exists());
    symlink(&split.own, &split.shared).unwrap();
    split.refused("credential_overlay_source_untrusted:");
    assert_eq!(fs::read_link(&split.shared).unwrap(), split.own);
    assert_eq!(fs::read(&split.own).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn unreadable_indexes_are_refused_before_publication() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let split = Split::new(true);
    let before = split.snapshot();
    for index in [&split.own, &split.shared] {
        fs::set_permissions(index, fs::Permissions::from_mode(0o000)).unwrap();
        split.refused("credential_overlay_io:");
        assert_eq!(fs::symlink_metadata(index).unwrap().mode() & 0o777, 0);
        fs::set_permissions(index, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(split.snapshot(), before);
    }
}

#[test]
fn a_separate_history_still_blocks_both_providers() {
    for provider in ["codex", "claude"] {
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join(format!(".dure/accounts/{provider}-work"));
        fs::create_dir_all(&account).unwrap();
        let link = || link_shared_state(provider, home.path(), &account);
        link().unwrap();
        let own = account.join("history.jsonl");
        let shared = home.path().join(format!(".{provider}/history.jsonl"));
        rewrite(&own, b"own history");
        let error = check_links(provider, home.path(), &account).unwrap_err();
        assert!(
            error.starts_with("credential_overlay_wrong_target:"),
            "{error}"
        );
        assert_eq!(link().unwrap_err(), error);
        assert_eq!(fs::read(&own).unwrap(), b"own history");
        assert!(fs::read(&shared).unwrap().is_empty());
        assert_ne!(identity(&own), identity(&shared));
    }
}

#[test]
fn a_foreign_owned_index_is_ineligible() {
    let split = Split::new(true);
    let own = Entry::at(&split.own).unwrap();
    let check = crate::codex_session_index::check_account;
    assert_eq!(check(&own, own.is_this_accounts()), Ok(()));
    assert_eq!(check(&own, false), Err("credential_overlay_wrong_target"));
}

#[test]
fn revalidation_accepts_a_completed_relink_but_refuses_an_unexpected_replacement() {
    for already_shared in [true, false] {
        let split = Split::new(false);
        let _profile = crate::lock_profile(split.account.parent().unwrap(), "codex-work").unwrap();
        let entries = crate::overlay_topology::SharedEntries::inspect(
            split.home.path(),
            &split.account,
            &crate::CODEX_OVERLAY_POLICY,
        )
        .unwrap();
        if already_shared {
            fs::remove_file(&split.own).unwrap();
            fs::hard_link(&split.shared, &split.own).unwrap();
        } else {
            rewrite(&split.own, b"another file");
        }
        let before = split.snapshot();
        let mut transaction = crate::OverlayTransaction::default();
        let result = entries.publish(
            &split.canonical,
            &split.account,
            &mut transaction,
            &mut crate::FaultInjection::default(),
        );
        if already_shared {
            result.unwrap();
            transaction.commit().unwrap();
        } else {
            assert!(
                result
                    .unwrap_err()
                    .starts_with("credential_overlay_wrong_target:")
            );
        }
        assert_eq!(split.snapshot(), before);
        assert!(kept(&split.account).is_empty());
    }
}

#[test]
fn empty_indexes_and_already_shared_lines_need_no_extra_separator() {
    for (shared, own, merged) in [
        ("", "\nnew\nnew\n", "new\n"),
        ("first\n", "", "first\n"),
        ("last", "last\n", "last"),
        ("same\r\n", "same\nsame\r\n", "same\r\nsame\n"),
    ] {
        let split = Split::new(false);
        fs::write(&split.shared, shared).unwrap();
        fs::write(&split.own, own).unwrap();
        split.launch().unwrap();
        assert_eq!(identity(&split.shared), identity(&split.own));
        assert_eq!(fs::read(&split.shared).unwrap(), merged.as_bytes());
        let backups = kept(&split.account);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), own.as_bytes());
    }
}

#[test]
fn a_stage_with_an_unrelated_occupant_is_never_published_or_removed() {
    let split = Split::new(true);
    let original = identity(&split.own);
    let stage = split.account.join(STAGE);
    fs::write(&stage, b"other file").unwrap();
    let error = split.launch().unwrap_err();
    assert!(
        error.starts_with("credential_overlay_wrong_target:"),
        "{error}"
    );
    assert_eq!(identity(&split.own), original);
    assert_eq!(fs::read(stage).unwrap(), b"other file");
    assert!(kept(&split.account).is_empty());
}

#[test]
fn a_lost_source_between_inspection_and_publication_is_not_recreated_for_repair() {
    let split = Split::new(true);
    let _profile = crate::lock_profile(split.account.parent().unwrap(), "codex-work").unwrap();
    let entries = crate::overlay_topology::SharedEntries::inspect(
        split.home.path(),
        &split.account,
        &crate::CODEX_OVERLAY_POLICY,
    )
    .unwrap();
    let original = identity(&split.own);
    fs::remove_file(&split.shared).unwrap();
    let result = crate::overlay_topology::publish_shared_links(
        split.home.path(),
        &split.account,
        &crate::CODEX_OVERLAY_POLICY,
        entries,
        &mut crate::OverlayTransaction::default(),
        &mut crate::FaultInjection::default(),
    );
    assert!(
        result
            .unwrap_err()
            .starts_with("credential_overlay_source_untrusted:")
    );
    assert!(!split.shared.exists());
    assert_eq!(identity(&split.own), original);
}

/// Codex makes its lock with the access of the folder it is in, and its
/// sandbox can read the person's own one.
#[cfg(windows)]
#[test]
fn a_lock_of_codex_that_others_may_read_is_taken() {
    let split = Split::new(true);
    crate::windows_tests::others(&split.canonical, Some("RX"));
    let lock = split.canonical.join(LOCK);
    fs::write(&lock, b"").unwrap();
    assert!(Entry::at(&lock).unwrap().others_may_open());
    let original = identity(&lock);
    split.launch().unwrap();
    split.assert_merged();
    assert_eq!(identity(&lock), original);
    assert!(Entry::at(&split.shared).unwrap().others_may_open());
}
