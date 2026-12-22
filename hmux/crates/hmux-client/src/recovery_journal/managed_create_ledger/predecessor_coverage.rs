use super::*;

pub(super) fn read_successor_topology_snapshot(
    directory: &Path,
    index: usize,
) -> Result<
    (
        ManagedCreateSuccessorShard,
        ManagedCreateSuccessorDigestShard,
    ),
    ManagedCreateAdmissionError,
> {
    #[cfg(test)]
    note_frozen_predecessor_forward_read();
    read_successor_topology_snapshot_with_interleave(directory, index, || {})
}

#[cfg(test)]
thread_local! {
    pub(super) static FROZEN_PREDECESSOR_FORWARD_READS: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn note_frozen_predecessor_forward_read() {
    FROZEN_PREDECESSOR_FORWARD_READS.with(|reads| {
        if let Some(current) = reads.get() {
            reads.set(Some(current + 1));
        }
    });
}

pub(super) fn read_successor_topology_snapshot_with_interleave<F>(
    directory: &Path,
    index: usize,
    after_digest_snapshot: F,
) -> Result<
    (
        ManagedCreateSuccessorShard,
        ManagedCreateSuccessorDigestShard,
    ),
    ManagedCreateAdmissionError,
>
where
    F: FnOnce(),
{
    // Writers publish the immutable v1 edge before its optional digest
    // projection. Reading in the opposite order means every unlocked pair is
    // either one complete generation or an older digest projection paired
    // with a newer edge set. A newer digest can therefore never be paired
    // with an older edge set and misclassified as corruption.
    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let successor_digests = read_successor_digest_shard_or_default(&successor_digest_path)?;
    after_digest_snapshot();
    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successors = read_successor_shard_or_default(&successor_path)?;
    validate_successor_shard(&successors, index)?;
    validate_successor_digest_shard(&successor_digests, &successors, index)?;
    Ok((successors, successor_digests))
}

pub(super) fn predecessor_shard_paths(
    directory: &Path,
    target_key: &str,
) -> Result<(PathBuf, PathBuf, usize), ManagedCreateAdmissionError> {
    let index = shard_index(target_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    Ok((
        directory.join(format!("successor_predecessor_{index:02x}.lock")),
        directory.join(format!("successor_predecessor_{index:02x}.json")),
        index,
    ))
}

pub(super) fn read_successor_predecessor_coverage(
    directory: &Path,
) -> Result<Option<CompleteSuccessorPredecessorCoverage>, ManagedCreateAdmissionError> {
    let path = directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE);
    if !private_path_exists(&path)? {
        return Ok(None);
    }
    let mut file = open_private_existing(&path, "managed create predecessor coverage receipt")?;
    let metadata = file.metadata().map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor coverage receipt is unreadable"
                .to_string(),
        )
    })?;
    if metadata.len() > MAX_RECORD_BYTES {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor coverage receipt is too large"
                .to_string(),
        ));
    }
    let mut payload = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: predecessor coverage receipt is unreadable"
                    .to_string(),
            )
        })?;
    if payload.len() as u64 > MAX_RECORD_BYTES {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor coverage receipt is too large"
                .to_string(),
        ));
    }
    ensure_same_open_file(&path, &file)?;
    let receipt: ManagedCreateSuccessorPredecessorCoverageReceipt =
        serde_json::from_slice(&payload).map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: predecessor coverage receipt is malformed"
                    .to_string(),
            )
        })?;
    match receipt.schema_version {
        LEGACY_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION
            if receipt.legacy_source_shards_by_target.is_empty()
                && receipt.locator_shards.is_empty() =>
        {
            Ok(Some(
                CompleteSuccessorPredecessorCoverage::LegacyReverseIndex,
            ))
        }
        LEGACY_BITMAP_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION
            if receipt.legacy_source_shards_by_target.len() == LEDGER_SHARDS
                && receipt.locator_shards.is_empty() =>
        {
            Ok(Some(
                CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade,
            ))
        }
        SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION => {
            if !receipt.legacy_source_shards_by_target.is_empty() {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: predecessor coverage locator changed"
                        .to_string(),
                ));
            }
            let coverage = predecessor_locator::Coverage::from_receipt(receipt.locator_shards)?;
            Ok(Some(
                CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { coverage },
            ))
        }
        _ => Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor coverage schema changed"
                .to_string(),
        )),
    }
}

pub(super) fn ensure_successor_predecessor_coverage(
    directory: &Path,
) -> Result<CompleteSuccessorPredecessorCoverage, ManagedCreateAdmissionError> {
    ensure_successor_predecessor_coverage_with_interleave(directory, |_| Ok(()))
}

pub(super) fn ensure_successor_predecessor_coverage_with_interleave<F>(
    directory: &Path,
    mut after_successor_shard: F,
) -> Result<CompleteSuccessorPredecessorCoverage, ManagedCreateAdmissionError>
where
    F: FnMut(usize) -> Result<(), ManagedCreateAdmissionError>,
{
    if let Some(coverage) = read_successor_predecessor_coverage(directory)? {
        if !matches!(
            &coverage,
            CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade
        ) {
            return Ok(coverage);
        }
    }
    let coverage_lock_path = directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_LOCK);
    let _coverage_lock = RecoveryLock::acquire_admission(open_private_lock(&coverage_lock_path)?)
        .map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: predecessor coverage lock acquisition failed"
                .to_string(),
        )
    })?;
    if let Some(coverage) = read_successor_predecessor_coverage(directory)? {
        if !matches!(
            &coverage,
            CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade
        ) {
            return Ok(coverage);
        }
    }

    // Every shard is materialized as v3 before any forward-edge scan. A
    // retained indexed-v2 writer either completes under its shard lock before
    // this fence or observes the newer schema and cannot publish afterward.
    // Where supported, empty shards are hard links to one already-synced
    // immutable template. Later writes use atomic replacement, so the links
    // stop sharing an inode before any shard content changes. Filesystems
    // without hard-link support use the ordinary private atomic shard writer.
    let empty_v3_fence = ensure_empty_v3_create_shard_fence(directory)?;
    for index in 0..LEDGER_SHARDS {
        let lock_path = directory.join(format!("shard_{index:02x}.lock"));
        let shard_path = directory.join(format!("shard_{index:02x}.json"));
        let _shard_lock = acquire_shard_lock(&lock_path)?;
        let existed = private_path_exists(&shard_path)?;
        let mut shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, index)?;
        if !existed || shard.schema_version != LEDGER_SHARD_SCHEMA_VERSION {
            shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION;
            if shard.records.is_empty() {
                if existed {
                    replace_with_empty_v3_create_shard_fence(
                        directory,
                        &empty_v3_fence,
                        &shard_path,
                    )?;
                } else {
                    link_empty_v3_create_shard_fence_at_absent_path(
                        directory,
                        &empty_v3_fence,
                        &shard_path,
                    )?;
                }
            } else {
                write_shard(directory, &shard_path, &shard)?;
            }
        }
    }
    sync_private_directory(directory)?;

    let mut locator_entries = Vec::new();
    for source_index in 0..LEDGER_SHARDS {
        index_legacy_successor_source_shard(directory, source_index, &mut locator_entries)?;
        after_successor_shard(source_index)?;
    }
    let coverage = predecessor_locator::publish(directory, &mut locator_entries)?;
    after_successor_shard(LEDGER_SHARDS)?;

    let receipt = ManagedCreateSuccessorPredecessorCoverageReceipt {
        schema_version: SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION,
        legacy_source_shards_by_target: Vec::new(),
        locator_shards: coverage.receipt_shards(),
    };
    write_successor_shard(
        directory,
        &directory.join(SUCCESSOR_PREDECESSOR_COVERAGE_FILE),
        &receipt,
    )?;
    Ok(CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { coverage })
}

pub(super) fn ensure_empty_v3_create_shard_fence(directory: &Path) -> Result<PathBuf, String> {
    let path = directory.join(EMPTY_V3_CREATE_SHARD_FENCE_FILE);
    if private_path_exists(&path)? {
        let shard = read_shard_or_default(&path)?;
        if shard != ManagedCreateLedgerShard::default() {
            return Err(
                "hmux_managed_create_ledger_invalid: empty v3 shard fence changed".to_string(),
            );
        }
        return Ok(path);
    }
    write_shard(directory, &path, &ManagedCreateLedgerShard::default())?;
    Ok(path)
}

pub(super) fn link_empty_v3_create_shard_fence_at_absent_path(
    directory: &Path,
    fence_path: &Path,
    shard_path: &Path,
) -> Result<(), String> {
    if hard_link_empty_v3_create_shard(fence_path, shard_path).is_err() {
        return write_shard(directory, shard_path, &ManagedCreateLedgerShard::default());
    }
    let linked = open_private_existing(shard_path, "managed create coverage shard")?;
    ensure_same_open_file(shard_path, &linked)
}

pub(super) fn replace_with_empty_v3_create_shard_fence(
    directory: &Path,
    fence_path: &Path,
    shard_path: &Path,
) -> Result<(), String> {
    let stem = shard_path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "hmux_managed_create_ledger_invalid: shard path is malformed".to_string())?;
    let temporary = directory.join(format!(".{stem}.coverage.tmp"));
    if private_path_exists(&temporary)? {
        let stale = open_private_existing(&temporary, "managed create coverage temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            "hmux_managed_create_ledger_failed: stale coverage temporary removal failed".to_string()
        })?;
    }
    if hard_link_empty_v3_create_shard(fence_path, &temporary).is_err() {
        return write_shard(directory, shard_path, &ManagedCreateLedgerShard::default());
    }
    let linked = open_private_existing(&temporary, "managed create coverage temporary shard")?;
    ensure_same_open_file(&temporary, &linked)?;
    if private_path_exists(shard_path)? {
        let existing = open_private_existing(shard_path, "managed create ledger shard")?;
        ensure_same_open_file(shard_path, &existing)?;
    }
    replace_private_file(&temporary, shard_path).map_err(|_| {
        "hmux_managed_create_ledger_failed: empty v3 shard fence publish failed".to_string()
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static INJECT_EMPTY_V3_CREATE_SHARD_HARD_LINK_FAILURE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

pub(super) fn hard_link_empty_v3_create_shard(source: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if INJECT_EMPTY_V3_CREATE_SHARD_HARD_LINK_FAILURE.with(std::cell::Cell::get) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "injected empty v3 create-shard hard-link failure",
        ));
    }
    fs::hard_link(source, target)
}
