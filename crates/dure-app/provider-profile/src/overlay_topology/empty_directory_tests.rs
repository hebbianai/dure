use super::super::{CODEX_OVERLAY_POLICY, prepare_codex_overlay_for_test};
use super::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn account(home: &Path) -> PathBuf {
    let account = home.join(".dure/accounts/codex-work");
    fs::create_dir_all(account.join("memories")).unwrap();
    account
}

fn pending(home: &Path, account: &Path, name: &str) -> PendingLink {
    let canonical = home.join(".codex");
    fs::create_dir_all(&canonical).unwrap();
    SharedEntries::default()
        .reserve_reviewed_sources(&canonical, &CODEX_OVERLAY_POLICY)
        .unwrap();
    SharedEntries::inspect(home, account, &CODEX_OVERLAY_POLICY)
        .unwrap()
        .pending
        .into_iter()
        .find(|entry| entry.name == name)
        .unwrap()
}

#[test]
fn login_directories_become_links_only_on_launch_and_only_where_shared() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let private = account.join("private");
    let tooling = account.join("packages/standalone");
    fs::create_dir(&private).unwrap();
    fs::create_dir_all(&tooling).unwrap();
    let empty = account.join("memories");
    let original = Entry::at(&empty).unwrap().id();
    check_links("codex", home, &account).unwrap();
    assert_eq!(Entry::at(&empty).unwrap().id(), original);
    assert!(!home.join(".codex").exists());

    prepare_codex_overlay_for_test(home, &account, None).unwrap();
    let canonical = home.join(".codex").canonicalize().unwrap();
    assert!(folder_link_leads_to(&empty, &canonical.join("memories")).unwrap());
    assert!(fs::symlink_metadata(private).unwrap().is_dir());
    assert!(fs::symlink_metadata(&tooling).unwrap().is_dir());

    fs::create_dir_all(canonical.join("packages/standalone")).unwrap();
    prepare_codex_overlay_for_test(home, &account, None).unwrap();
    assert!(folder_link_leads_to(&tooling, &canonical.join("packages/standalone")).unwrap());
}

#[test]
fn a_hidden_file_or_another_conflict_leaves_every_entry_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let empty = account.join("memories");
    let original = Entry::at(&empty).unwrap().id();
    fs::create_dir(account.join("plugins")).unwrap();
    let hidden = account.join("plugins/.keep");
    fs::write(&hidden, b"").unwrap();
    let elsewhere = home.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    link_folder(&elsewhere, &account.join("sessions")).unwrap();
    fs::create_dir(account.join("history.jsonl")).unwrap();
    let refusal = check_links("codex", home, &account).unwrap_err();
    assert!(
        refusal.contains("plugins, sessions and history.jsonl"),
        "{refusal}"
    );
    assert_eq!(
        prepare_codex_overlay_for_test(home, &account, None).unwrap_err(),
        refusal
    );
    assert_eq!(Entry::at(&empty).unwrap().id(), original);
    assert!(folder_link_leads_to(&account.join("sessions"), &elsewhere).unwrap());
    assert!(
        fs::symlink_metadata(account.join("history.jsonl"))
            .unwrap()
            .is_dir()
    );
    assert!(hidden.is_file());
    assert!(!account.join("attachments").exists());
    assert!(!home.join(".codex").exists());
}

#[cfg(unix)]
#[test]
fn an_unreadable_or_foreign_directory_stays_blocked() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let empty = account.join("memories");
    if unsafe { libc::geteuid() } == 0 {
        std::os::unix::fs::chown(&empty, Some(1), None).unwrap();
    } else {
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let refusal = prepare_codex_overlay_for_test(home, &account, None).unwrap_err();
    assert!(
        refusal.starts_with("credential_overlay_wrong_type:"),
        "{refusal}"
    );
    assert!(fs::symlink_metadata(&empty).unwrap().is_dir());
    fs::set_permissions(&empty, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_file_arriving_after_inspection_prevents_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let entry = pending(home, &account, "memories");
    let empty = account.join(entry.name);
    fs::write(empty.join(".new"), b"keep").unwrap();
    let refusal = entry
        .publish(
            &home.join(".codex/memories"),
            &empty,
            &mut OverlayTransaction::default(),
            |_, _| unreachable!(),
        )
        .unwrap_err();
    assert!(
        refusal.starts_with("credential_overlay_wrong_type:"),
        "{refusal}"
    );
    assert!(refusal.contains(entry.name));
    assert_eq!(fs::read(empty.join(".new")).unwrap(), b"keep");
}

#[test]
fn a_failed_link_restores_the_original_mode_unless_the_space_was_claimed() {
    for occupied in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = account(home);
        let empty = account.join("memories");
        #[cfg(unix)]
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o751)).unwrap();
        let entry = pending(home, &account, "memories");
        let mut transaction = OverlayTransaction::default();
        let refusal = entry
            .publish(
                &home.join(".codex/memories"),
                &empty,
                &mut transaction,
                |source, destination| {
                    assert!(!destination.exists());
                    if occupied {
                        fs::write(destination, b"new")?;
                        return link_folder(source, destination);
                    }
                    Err(std::io::ErrorKind::StorageFull.into())
                },
            )
            .unwrap_err();
        assert!(refusal.starts_with("credential_overlay_io:"), "{refusal}");
        drop(transaction);
        if occupied {
            assert_eq!(fs::read(&empty).unwrap(), b"new");
        } else {
            let restored = fs::symlink_metadata(&empty).unwrap();
            assert!(restored.is_dir());
            #[cfg(unix)]
            assert_eq!(restored.mode() & 0o7777, 0o751);
        }
    }
}

#[test]
fn failure_after_publication_also_restores_the_empty_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let empty = account.join("memories");
    let entry = pending(home, &account, "memories");
    let mut transaction = OverlayTransaction::default();
    entry
        .publish(
            &home.join(".codex/memories"),
            &empty,
            &mut transaction,
            |source, destination| entry.link.create(source, destination),
        )
        .unwrap();
    assert!(empty.is_symlink());
    drop(transaction);
    assert!(fs::symlink_metadata(&empty).unwrap().is_dir());
}

#[test]
fn another_writers_file_survives_rollback_after_link_creation() {
    for name in ["history.jsonl", "memories"] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let account = account(home);
        let canonical = home.join(".codex");
        let entry = pending(home, &account, name);
        let destination = account.join(name);
        let writer = home.join("new-file");
        fs::write(&writer, b"keep").unwrap();
        let mut transaction = OverlayTransaction::default();
        let result = entry.publish(
            &canonical.join(name),
            &destination,
            &mut transaction,
            |source, destination| {
                entry.link.create(source, destination)?;
                fs::rename(&writer, destination)
            },
        );
        assert!(result.is_err());
        drop(transaction);
        assert_eq!(fs::read(&destination).unwrap(), b"keep");
    }
}

#[test]
fn preflight_accepts_a_link_published_during_inspection() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let empty = account.join("memories");
    let source = home.canonicalize().unwrap().join(".codex/memories");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("shared"), b"content").unwrap();
    let seen_before = Entry::at(&empty).unwrap();
    let inspect = || {
        Link::Directory
            .inspect_entry(&source, None, &empty, Some(seen_before.clone()))
            .unwrap()
    };
    fs::remove_dir(&empty).unwrap();
    assert!(matches!(inspect(), SharedEntry::Missing));
    link_folder(&source, &empty).unwrap();
    assert!(matches!(inspect(), SharedEntry::Shared(_)));
}

#[test]
fn a_lost_source_rolls_back_the_verified_link() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let entry = pending(home, &account, "memories");
    let empty = account.join(entry.name);
    let mut transaction = OverlayTransaction::default();
    let result = entry.publish(
        &home.join(".codex/memories"),
        &empty,
        &mut transaction,
        |source, destination| {
            entry.link.create(source, destination)?;
            fs::remove_dir(source)
        },
    );
    assert!(result.is_err());
    drop(transaction);
    assert!(fs::symlink_metadata(empty).unwrap().is_dir());
}

#[test]
fn appends_during_publication_keep_the_same_shared_history() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let account = account(home);
    let entry = pending(home, &account, "history.jsonl");
    let history = account.join(entry.name);
    let mut transaction = OverlayTransaction::default();
    entry
        .publish(
            &home.join(".codex/history.jsonl"),
            &history,
            &mut transaction,
            |source, destination| {
                entry.link.create(source, destination)?;
                fs::write(source, b"new history")
            },
        )
        .unwrap();
    transaction.commit().unwrap();
    assert_eq!(fs::read(history).unwrap(), b"new history");
}
