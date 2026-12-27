use super::*;
use crate::state_wait::STATE_WAIT;
use std::sync::{Barrier, mpsc};

#[test]
fn concurrent_managed_resolution_does_not_wait_for_another_reader() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join(".recovery");
    ensure_private_directory(&directory).unwrap();
    let reader = open_private_lock(&directory.join(ADMISSION_LOCK_NAME)).unwrap();
    FileExt::lock_shared(&reader).unwrap();
    let callers = 12;
    let barrier = Arc::new(Barrier::new(callers + 1));
    let (send, receive) = mpsc::channel();
    let workers: Vec<_> = (0..callers)
        .map(|index| {
            let root = temp.path().to_owned();
            let barrier = barrier.clone();
            let send = send.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let result = resolve_managed_rehost_current(
                    &root,
                    "workspace-readers",
                    &format!("source-{index}"),
                );
                send.send(result).unwrap();
            })
        })
        .collect();
    drop(send);
    barrier.wait();
    let deadline = std::time::Instant::now() + STATE_WAIT;
    let mut completed_while_read_locked = 0;
    while completed_while_read_locked < callers {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let Ok(result) = receive.recv_timeout(remaining) else {
            break;
        };
        assert!(matches!(
            result.unwrap(),
            ManagedRehostResolutionLookup::NotFound
        ));
        completed_while_read_locked += 1;
    }
    // Release the fixture before asserting so RED also joins every worker.
    FileExt::unlock(&reader).unwrap();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(
        completed_while_read_locked, callers,
        "read-only managed resolution must coexist with another journal reader"
    );
}

fn directory(root: &Path) -> PathBuf {
    let directory = root.join(".recovery");
    ensure_private_directory(&directory).unwrap();
    directory
}

fn pending(root: &Path, operation: &str, source: &str) {
    let result = reserve(
        root,
        RecoveryIdentity {
            recovery_id: format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}"),
            source_session_id: source.into(),
            source_workspace_id: "workspace".into(),
            request_fingerprint: request_fingerprint(&[operation]),
            action: MANAGED_REHOST_RECOVERY_ACTION,
        },
    )
    .unwrap();
    assert!(matches!(result, RecoveryReservationState::Pending(_)));
}

#[test]
fn concurrent_readers_share_one_fenced_scan_of_a_large_journal() {
    let temp = tempfile::tempdir().unwrap();
    let directory = directory(temp.path());
    pending(temp.path(), "pending", "source");
    for index in 0..1_680 {
        let path = directory.join(format!("operation_{}.lock", digest(&index.to_string())));
        open_private_lock(&path).unwrap();
    }

    // Admit an overlapping cohort before any member finishes preparation.
    let readers: Vec<_> = (0..12)
        .map(|_| ReadFlight::join(&directory).unwrap())
        .collect();
    let barrier = Arc::new(Barrier::new(readers.len()));
    std::thread::scope(|scope| {
        let workers: Vec<_> = readers.iter().map(|reader| {
            let barrier = barrier.clone();
            let directory = &directory;
            scope.spawn(move || {
                barrier.wait();
                let snapshot = reader.snapshot().unwrap();
                assert!(matches!(
                    resolve_snapshot(directory, &snapshot.records, "workspace", "source").unwrap(),
                    ManagedRehostResolutionLookup::RetryRequired { operation_id } if operation_id == "pending"
                ));
                snapshot as *const Snapshot as usize
            })
        }).collect();
        let snapshots: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert!(
            snapshots.iter().all(|snapshot| *snapshot == snapshots[0]),
            "overlapping callers must consume one scan, not twelve equivalent scans"
        );
    });

    let writer = open_private_lock(&directory.join(ADMISSION_LOCK_NAME)).unwrap();
    assert_eq!(
        FileExt::try_lock_exclusive(&writer)
            .unwrap_err()
            .raw_os_error(),
        fs2::lock_contended_error().raw_os_error()
    );
    drop(readers);
    FileExt::try_lock_exclusive(&writer).unwrap();
    FileExt::unlock(&writer).unwrap();
}

#[test]
fn completed_preparation_closes_the_cohort_and_drops_its_snapshot_after_readers_exit() {
    let temp = tempfile::tempdir().unwrap();
    let directory = directory(temp.path());
    let first = ReadFlight::join(&directory).unwrap();
    let overlapping = ReadFlight::join(&directory).unwrap();
    assert!(Arc::ptr_eq(&first, &overlapping));
    assert!(first.snapshot().unwrap().records.is_empty());
    let later = ReadFlight::join(&directory).unwrap();
    assert!(
        !Arc::ptr_eq(&first, &later),
        "new readers must not extend an old transaction"
    );
    let weak = Arc::downgrade(&first);
    drop(first);
    drop(overlapping);
    assert!(
        weak.upgrade().is_none(),
        "no persistent snapshot may retain the writer fence"
    );

    pending(temp.path(), "new-operation", "new-source");
    let snapshot = later.snapshot().unwrap();
    assert!(matches!(
        resolve_snapshot(&directory, &snapshot.records, "workspace", "new-source").unwrap(),
        ManagedRehostResolutionLookup::RetryRequired { operation_id } if operation_id == "new-operation"
    ));
}

#[test]
fn failed_scan_releases_admission_and_does_not_poison_the_next_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let directory = directory(temp.path());
    let invalid = directory.join(format!("operation_{}.json", digest("invalid")));
    open_private_new(&invalid)
        .unwrap()
        .write_all(b"invalid json")
        .unwrap();
    let first = ReadFlight::join(&directory).unwrap();
    assert!(first.snapshot().is_err());
    let writer = open_private_lock(&directory.join(ADMISSION_LOCK_NAME)).unwrap();
    FileExt::try_lock_exclusive(&writer).unwrap();
    fs::remove_file(&invalid).unwrap();
    FileExt::unlock(&writer).unwrap();
    pending(temp.path(), "after-repair", "source");
    assert!(matches!(
        resolve_managed_rehost_current(temp.path(), "workspace", "source").unwrap(),
        ManagedRehostResolutionLookup::RetryRequired { operation_id } if operation_id == "after-repair"
    ));
}

#[test]
fn a_busy_root_does_not_hold_the_process_wide_reader_registry() {
    let first_root = tempfile::tempdir().unwrap();
    let second_root = tempfile::tempdir().unwrap();
    let first_directory = directory(first_root.path());
    directory(second_root.path());
    let writer = acquire_admission_lock(&first_directory).unwrap();
    let first = ReadFlight::join(&first_directory).unwrap();
    let worker =
        std::thread::spawn(move || first.snapshot().map(|snapshot| snapshot.records.len()));
    let (send, receive) = mpsc::channel();
    let root = second_root.path().to_owned();
    let other = std::thread::spawn(move || {
        send.send(resolve_managed_rehost_current(&root, "workspace", "source"))
            .unwrap();
    });
    let result = receive.recv_timeout(STATE_WAIT);
    drop(writer);
    worker.join().unwrap().unwrap();
    other.join().unwrap();
    assert!(matches!(
        result.unwrap().unwrap(),
        ManagedRehostResolutionLookup::NotFound
    ));
}

fn retry_required(root: &Path, source: &str, operation: &str) -> bool {
    matches!(
        resolve_managed_rehost_current(root, "workspace", source).unwrap(),
        ManagedRehostResolutionLookup::RetryRequired { operation_id } if operation_id == operation
    )
}

fn record_path(directory: &Path, operation: &str) -> PathBuf {
    directory.join(format!(
        "operation_{}.json",
        digest(&format!("{MANAGED_REHOST_RECOVERY_ID_PREFIX}{operation}"))
    ))
}

/// Journal scans and record decodes made by one resolution.
fn reads_by(resolve: impl FnOnce()) -> (usize, usize) {
    let scans = JOURNAL_SCAN_COUNT.get();
    let reads = RECORD_READ_COUNT.get();
    resolve();
    (
        JOURNAL_SCAN_COUNT.get() - scans,
        RECORD_READ_COUNT.get() - reads,
    )
}

/// Records decoded by one resolution.
fn decoded_by(resolve: impl FnOnce()) -> usize {
    reads_by(resolve).1
}

/// Change the records the last transaction left for `directory`.
fn edit_decoded(directory: &Path, edit: impl FnOnce(&mut DecodedRecords)) {
    let mut readers = readers().unwrap();
    let entry = readers.get_mut(directory).unwrap();
    let mut decoded = Arc::into_inner(entry.decoded.take().unwrap()).unwrap();
    edit(&mut decoded);
    entry.decoded = Some(Arc::new(decoded));
}

/// As if the records were decoded `age` ago.
fn decoded_ago(age: Duration) -> impl FnOnce(&mut DecodedRecords) {
    move |decoded| decoded.observed_at = std::time::Instant::now().checked_sub(age).unwrap()
}

/// Set the journal directory's modification time `age` before now.
#[cfg(unix)]
fn set_directory_age(directory: &Path, age: Duration) {
    File::open(directory)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
}

/// As if the journal directory last changed a minute ago.
#[cfg(unix)]
fn settle(directory: &Path) {
    set_directory_age(directory, Duration::from_secs(60));
}

#[test]
fn an_unchanged_journal_is_decoded_once_and_every_record_file_change_is_seen() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let directory = directory(root);
    pending(root, "first", "source");
    for index in 0..4 {
        pending(root, &format!("other-{index}"), &format!("other-{index}"));
    }
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "source", "first"))),
        5
    );
    for _ in 0..3 {
        assert_eq!(
            decoded_by(|| assert!(retry_required(root, "source", "first"))),
            0,
            "an unchanged journal must not be read and decoded again"
        );
    }

    pending(root, "second", "second-source");
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "second-source", "second"))),
        6,
        "a new record file is decoded with the rest of the journal"
    );
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "second-source", "second"))),
        0
    );

    let first = record_path(&directory, "first");
    let record = read_record(&first).unwrap();
    write_record(&directory, &first, &record).unwrap();
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "source", "first"))),
        6,
        "a republished record is decoded again even with identical bytes"
    );

    let writer = acquire_admission_lock(&directory).unwrap();
    fs::remove_file(&first).unwrap();
    drop(writer);
    assert_eq!(
        decoded_by(|| assert!(matches!(
            resolve_managed_rehost_current(root, "workspace", "source").unwrap(),
            ManagedRehostResolutionLookup::NotFound
        ))),
        5,
        "a removed record disappears for the next reader"
    );
}

#[test]
fn decoded_records_are_not_reused_past_their_age_bound() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let directory = directory(root);
    pending(root, "first", "source");
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "source", "first"))),
        1
    );
    // Only a record-file comparison is bounded by age; drop any stamp so this
    // transaction has to compare files.
    edit_decoded(&directory, |decoded| {
        decoded_ago(DECODED_RECORDS_MAX_AGE)(decoded);
        decoded.directory = None;
    });
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "source", "first"))),
        1,
        "records older than the age bound are decoded again"
    );
    assert_eq!(
        decoded_by(|| assert!(retry_required(root, "source", "first"))),
        0
    );
}

#[cfg(unix)]
#[test]
fn a_settled_unchanged_directory_is_reused_without_a_scan() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let directory = directory(root);
    pending(root, "first", "source");
    for index in 0..4 {
        pending(root, &format!("other-{index}"), &format!("other-{index}"));
    }
    settle(&directory);
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 5)
    );
    for _ in 0..3 {
        assert_eq!(
            reads_by(|| assert!(retry_required(root, "source", "first"))),
            (0, 0),
            "an unchanged journal directory must not be scanned again"
        );
    }
    edit_decoded(&directory, decoded_ago(DECODED_RECORDS_MAX_AGE));
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (0, 0),
        "an unchanged directory keeps its records past the record-file age bound"
    );
    edit_decoded(&directory, decoded_ago(STAMPED_RECORDS_MAX_AGE));
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 5),
        "even an unchanged directory is read again past its own age bound"
    );
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (0, 0)
    );
}

#[cfg(unix)]
#[test]
fn every_entry_change_after_a_settled_directory_is_scanned() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let directory = directory(root);
    pending(root, "first", "source");
    settle(&directory);
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 1)
    );

    pending(root, "second", "second-source");
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "second-source", "second"))),
        (1, 2),
        "a new record file is scanned and decoded"
    );
    settle(&directory);
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "second-source", "second"))),
        (1, 0),
        "a settled directory is stamped once the record files are confirmed"
    );
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "second-source", "second"))),
        (0, 0)
    );

    let first = record_path(&directory, "first");
    let record = read_record(&first).unwrap();
    write_record(&directory, &first, &record).unwrap();
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 2),
        "a republished record is decoded again even with identical bytes"
    );
    settle(&directory);
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 0)
    );

    open_private_lock(&directory.join(format!("operation_{}.lock", digest("unrelated")))).unwrap();
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 0),
        "a new non-record entry is scanned and validated without a decode"
    );
    settle(&directory);
    assert_eq!(
        reads_by(|| assert!(retry_required(root, "source", "first"))),
        (1, 0)
    );

    let writer = acquire_admission_lock(&directory).unwrap();
    fs::remove_file(&first).unwrap();
    drop(writer);
    assert_eq!(
        reads_by(|| assert!(matches!(
            resolve_managed_rehost_current(root, "workspace", "source").unwrap(),
            ManagedRehostResolutionLookup::NotFound
        ))),
        (1, 1),
        "a removed record disappears for the next reader"
    );
}

#[cfg(unix)]
#[test]
fn a_directory_changed_within_the_timestamp_granularity_is_not_stamped() {
    let temp = tempfile::tempdir().unwrap();
    let directory = directory(temp.path());
    set_directory_age(&directory, Duration::ZERO);
    assert_eq!(DirectoryStamp::observe(&directory).unwrap(), None);
    set_directory_age(&directory, DIRECTORY_TIMESTAMP_GRANULARITY);
    assert!(DirectoryStamp::observe(&directory).unwrap().is_some());
    File::open(&directory)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        DirectoryStamp::observe(&directory).unwrap(),
        None,
        "a modification time ahead of the clock proves nothing"
    );
}
