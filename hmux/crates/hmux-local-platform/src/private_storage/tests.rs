use super::*;
use std::io::Write;

#[test]
fn metadata_and_identity_match_the_private_open_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private-file");
    let mut file = open_new_file(&path).unwrap();
    file.write_all(b"private metadata").unwrap();

    let snapshot = file_metadata(&path).unwrap();
    assert_eq!(snapshot.identity, open_file_identity(&path, &file).unwrap());
    assert_eq!(snapshot.identity, file_identity(&path).unwrap());
    assert_eq!(snapshot.metadata.len(), 16);
    assert_eq!(
        snapshot.metadata.modified().unwrap(),
        file.metadata().unwrap().modified().unwrap()
    );
}

#[test]
fn metadata_refuses_a_directory_or_missing_file() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("private-directory");
    create_directory(&directory).unwrap();
    assert!(file_metadata(&directory).is_err());
    assert!(file_metadata(&temp.path().join("missing")).is_err());
}

#[cfg(unix)]
#[test]
fn metadata_refuses_symlinks_and_nonprivate_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private-file");
    let alias = temp.path().join("alias");
    open_new_file(&path).unwrap();
    symlink(&path, &alias).unwrap();
    assert!(file_metadata(&alias).is_err());

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(file_metadata(&path).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(file_metadata(&path).is_ok());
}

#[test]
fn current_file_open_retries_one_atomic_replacement() {
    let path = Path::new("current.json");
    let mut attempts = 0;

    let opened = retry_atomic_replacement_open(|| {
        attempts += 1;
        if attempts == 1 {
            Err(StorageError::security(
                path,
                SecurityViolation::ReplacedDuringOpen,
            ))
        } else {
            Ok("coherent generation")
        }
    })
    .unwrap();

    assert_eq!(opened, "coherent generation");
    assert_eq!(attempts, 2);
}

#[cfg(windows)]
#[test]
fn current_file_open_retries_a_replacement_sharing_violation() {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    let path = Path::new("current.json");
    let mut attempts = 0;

    let opened = retry_atomic_replacement_open(|| {
        attempts += 1;
        if attempts == 1 {
            Err(StorageError::io(
                "open private file",
                path,
                std::io::Error::from_raw_os_error(i32::try_from(ERROR_SHARING_VIOLATION).unwrap()),
            ))
        } else {
            Ok("coherent generation")
        }
    })
    .unwrap();

    assert_eq!(opened, "coherent generation");
    assert_eq!(attempts, 2);
}

#[test]
fn current_file_open_replacement_retry_stays_bounded() {
    let path = Path::new("current.json");
    let mut attempts = 0;

    let error = retry_atomic_replacement_open::<()>(|| {
        attempts += 1;
        Err(StorageError::security(
            path,
            SecurityViolation::ReplacedDuringOpen,
        ))
    })
    .unwrap_err();

    assert_eq!(attempts, MAX_CURRENT_FILE_OPEN_ATTEMPTS);
    assert!(matches!(
        error,
        StorageError::Security {
            violation: SecurityViolation::ReplacedDuringOpen,
            ..
        }
    ));
}

#[test]
fn current_file_open_does_not_retry_other_failures() {
    let path = Path::new("current.json");
    for failure in [
        StorageError::security(path, SecurityViolation::Symlink),
        StorageError::io(
            "open private file",
            path,
            std::io::Error::from(std::io::ErrorKind::NotFound),
        ),
    ] {
        let mut failure = Some(failure);
        let mut attempts = 0;

        let error = retry_atomic_replacement_open::<()>(|| {
            attempts += 1;
            Err(failure.take().expect("a refused open is not retried"))
        })
        .unwrap_err();

        assert_eq!(attempts, 1);
        assert!(!error.is_atomic_replacement_open());
    }
}

#[cfg(unix)]
fn publish_private_file(path: &Path, contents: &[u8]) {
    let temporary = path.with_extension("tmp");
    let mut file = open_new_file(&temporary).unwrap();
    file.write_all(contents).unwrap();
    file.sync_all().unwrap();
    drop(file);
    replace_file(&temporary, path).unwrap();
}

#[cfg(unix)]
fn publish_during_next_open(contents: &'static [u8]) {
    unix::AFTER_EXISTING_FILE_CHECK.with_borrow_mut(|observer| {
        *observer = Some(Box::new(move |path| publish_private_file(path, contents)));
    });
}

#[cfg(unix)]
#[test]
fn existing_file_open_refuses_a_replacement_between_check_and_open() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("current.json");
    publish_private_file(&path, b"first");
    publish_during_next_open(b"second");

    assert!(matches!(
        open_existing_file(&path),
        Err(StorageError::Security {
            violation: SecurityViolation::ReplacedDuringOpen,
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn current_file_open_reads_the_generation_published_during_the_open() {
    use std::io::Read;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("current.json");
    publish_private_file(&path, b"first");
    publish_during_next_open(b"second");

    let mut file = open_current_file(&path).unwrap();
    assert_eq!(
        open_file_identity(&path, &file).unwrap(),
        file_identity(&path).unwrap()
    );
    let mut contents = String::new();
    file.read_to_string(&mut contents).unwrap();
    assert_eq!(contents, "second");
}
