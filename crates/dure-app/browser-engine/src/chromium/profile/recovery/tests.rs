use super::*;

#[cfg(windows)]
#[test]
fn missing_boot_evidence_never_allows_profile_reuse() {
    let directory = tempfile::tempdir().unwrap();
    let id = BrowserProfileIdV1::new("unknown-boot").unwrap();
    let root = storage_root(directory.path(), &id).unwrap();
    let path = root.join("native-claim.json");
    let claim = json!({"schemaVersion":1,"profileId":id,"instanceId":"old-instance"}).to_string();
    crate::write_private(&path, claim.as_bytes()).unwrap();
    assert_eq!(
        recovery_status(directory.path(), &id),
        RecoveryState::Unconfirmed
    );
    let error = recover_storage(directory.path(), &id).unwrap_err();
    assert_eq!(error.code, crate::require_platform().unwrap_err().code);
    assert_eq!(fs::read_to_string(path).unwrap(), claim);
}

#[cfg(unix)]
#[test]
fn evidence_refuses_group_or_other_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("claim");
    let file = dure_private_files::create_private_file(&path).unwrap();
    for mode in [0o640, 0o602, 0o610, 0o601] {
        file.set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        assert_eq!(
            evidence::same_file(&file, &path).unwrap_err().code,
            "browser_profile_recovery_unconfirmed"
        );
    }
}

#[test]
fn evidence_requires_one_private_name_for_the_open_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("claim");
    let alias = root.path().join("alias");
    let file = dure_private_files::create_private_file(&path).unwrap();
    evidence::same_file(&file, &path).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    assert_eq!(
        evidence::open(&path).unwrap_err().code,
        "browser_profile_recovery_unconfirmed"
    );
    fs::remove_file(&alias).unwrap();
    evidence::same_file(&file, &path).unwrap();
    fs::rename(&path, &alias).unwrap();
    drop(dure_private_files::create_private_file(&path).unwrap());
    assert_eq!(
        evidence::same_file(&file, &path).unwrap_err().code,
        "browser_profile_recovery_unconfirmed"
    );
}

#[test]
#[cfg_attr(windows, ignore = "requires native boot identity")]
fn recovery_fences_other_recovery_and_acquire_and_never_removes_a_replacement() {
    let root = tempfile::tempdir().unwrap();
    let id = BrowserProfileIdV1::new("concurrent-recovery").unwrap();
    let instance = BrowserInstanceId::new("previous-instance").unwrap();
    let mut claim = ProfileClaim::acquire(root.path(), &id, &instance).unwrap();
    claim.prepare_launch().unwrap();
    let path = claim.path.clone();
    drop(claim);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["boot"] = "00000000-0000-0000-0000-000000000000".into();
    fs::write(&path, record.to_string()).unwrap();
    let recovery = Recovery::inspect(root.path(), &id).unwrap().unwrap();
    assert_eq!(recovery.state, RecoveryState::Recoverable);
    assert_eq!(
        recover_storage(root.path(), &id).unwrap_err().code,
        "browser_profile_recovery_in_progress"
    );
    assert_eq!(
        ProfileClaim::acquire(root.path(), &id, &instance)
            .err()
            .unwrap()
            .code,
        "browser_profile_exit_unconfirmed"
    );
    fs::rename(&path, path.with_extension("old")).unwrap();
    fs::write(&path, b"replacement claim").unwrap();
    assert_eq!(
        recovery.recover().unwrap_err().code,
        "browser_profile_recovery_unconfirmed"
    );
    assert_eq!(fs::read(&path).unwrap(), b"replacement claim");
    assert!(path.with_file_name(evidence::LAUNCH).exists());
}

#[test]
#[cfg_attr(windows, ignore = "requires native boot identity")]
fn a_released_lock_is_not_held_by_a_child_that_has_not_exec_ed() {
    let root = tempfile::tempdir().unwrap();
    let id = BrowserProfileIdV1::new("shared-description").unwrap();
    let instance = BrowserInstanceId::new("instance").unwrap();
    let mut claim = ProfileClaim::acquire(root.path(), &id, &instance).unwrap();
    claim.prepare_launch().unwrap();
    // A child spawned by any backend thread shares the lock's open file
    // description until it execs, exactly as this duplicate does.
    let child = claim.file.try_clone().unwrap();
    drop(claim);
    assert_eq!(
        recovery_status(root.path(), &id),
        RecoveryState::RestartRequired
    );
    drop(child);

    let recovery = Recovery::inspect(root.path(), &id).unwrap().unwrap();
    let child = recovery.file.try_clone().unwrap();
    drop(recovery);
    assert_eq!(
        recovery_status(root.path(), &id),
        RecoveryState::RestartRequired
    );
    drop(child);
}

#[cfg(unix)]
#[test]
fn symlink_and_invalid_boot_evidence_fail_closed() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let id = BrowserProfileIdV1::new("invalid-recovery").unwrap();
    let instance = BrowserInstanceId::new("instance").unwrap();
    let mut claim = ProfileClaim::acquire(root.path(), &id, &instance).unwrap();
    claim.prepare_launch().unwrap();
    let path = claim.path.clone();
    drop(claim);
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["boot"] = "invalid".into();
    fs::write(&path, record.to_string()).unwrap();
    assert_eq!(
        recovery_status(root.path(), &id),
        RecoveryState::Unconfirmed
    );
    let foreign = root.path().join("foreign");
    fs::rename(&path, &foreign).unwrap();
    symlink(&foreign, &path).unwrap();
    assert!(recover_storage(root.path(), &id).is_err());
    assert!(foreign.is_file());
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
}
