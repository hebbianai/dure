use super::{
    MAX_RECORD_BYTES, RecoveryLock, digest, ensure_private_directory, ensure_same_open_file,
    open_private_current, open_private_existing, open_private_lock, open_private_new,
    private_path_exists, replace_private_file, request_fingerprint, sync_private_directory,
    unix_time_ms,
};
use crate::ProcessDescriptor;
use hmux_host::local_discovery::{
    DiscoveryManifest, DiscoveryRoot, LocalEndpoint, SessionClass, SessionLookupKey,
};
use hmux_runtime_contract::{
    MANAGED_CONVERSATION_WRITER_CONFLICT_CODE, MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES,
    ManagedCreateGenerationFence, ManagedCreateReceipt, ManagedCreateReconcileRequest,
    ManagedRehostSourceRecipe, ManagedStopReceipt, ManagedStopReconcileRequest,
    ProviderConversationIdentitySeed, TerminalDefaultColors,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[cfg(any(feature = "local-runtime", test))]
mod cleanup;
mod conversation_continuation;
mod conversation_handoff;
mod conversation_writer_exit;
#[cfg(test)]
mod launch_colour_resolution_tests;
mod predecessor_locator;
#[cfg(any(feature = "local-runtime", test))]
mod recorded_launch;
mod request_admission;
mod reservation;
mod retirement;
#[cfg(all(test, unix))]
mod tests;

#[cfg(any(feature = "local-runtime", test))]
use cleanup::close_successor_slot;
#[cfg(any(feature = "local-runtime", test))]
pub use cleanup::{
    abandoned_chain_is_closed, close_abandoned_create, close_exact_create, close_retired_create,
    closed_retired_chain, closed_retired_chain_receipt, resolve_create_origin,
};
pub use conversation_continuation::{
    ConversationContinuationClaim, claim_continued_conversation, claim_first_observed_conversation,
};
use conversation_handoff::ManagedConversationWriterHandoff;
pub use conversation_handoff::{
    ConversationWriterHandoffPreparation, ConversationWriterHandoffRelease,
    ConversationWriterSession, PendingConversationWriterHandoff,
    pending_conversation_writer_handoffs, prepare_conversation_writer_handoff,
    release_conversation_writer_handoff,
};
use conversation_writer_exit::completed_conversation_writer_has_exited;
#[cfg(any(feature = "local-runtime", test))]
pub use recorded_launch::{
    ManagedRecordedLaunch, conversation_recorded_launch, session_recorded_launch,
};
use request_admission::decode_canonical_rehost_recipe;
pub use request_admission::{
    ManagedCreateLineageAdmission, prepare_root_request, reserve, reserve_request,
    reserve_successor_with_rehost_recipe_and_conversation, reserve_with_rehost_recipe,
    reserve_with_rehost_recipe_and_conversation,
};
use reservation::reserve_with_lineage_admission;
use retirement::read_retirement_record;
pub use retirement::{
    ManagedSessionRetirementObservation, final_stop_receipt, observe_session_retirement,
    retiring_stop_receipt,
};
#[cfg(any(feature = "local-runtime", test))]
pub use retirement::{close_finalized_create, close_stopped_creation};

const LEGACY_LEDGER_DIRECTORY: &str = ".managed-create-v1";
const LEDGER_DIRECTORY: &str = ".managed-create-v2";
const LEDGER_SHARD_SCHEMA_VERSION_V2: u16 = 2;
const LEDGER_SHARD_SCHEMA_VERSION: u16 = 3;
const LEDGER_RECORD_SCHEMA_VERSION_V2: u16 = 2;
const LEDGER_RECORD_SCHEMA_VERSION: u16 = 3;
const LEDGER_SHARDS: usize = 256;
const MAX_SHARD_RECORDS: usize = 8_192;
const MAX_SHARD_BYTES: u64 = 8 * 1024 * 1024;
const SUCCESSOR_LEDGER_SCHEMA_VERSION: u16 = 1;
const SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION: u16 = 1;
const SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION: u16 = 1;
const LEGACY_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION: u16 = 1;
const LEGACY_BITMAP_SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION: u16 = 2;
const SUCCESSOR_PREDECESSOR_COVERAGE_SCHEMA_VERSION: u16 = 3;
const SUCCESSOR_PREDECESSOR_BITMAP_WORDS: usize = LEDGER_SHARDS / 64;
const SUCCESSOR_PREDECESSOR_COVERAGE_FILE: &str = "predecessor_coverage_complete.json";
const SUCCESSOR_PREDECESSOR_COVERAGE_LOCK: &str = "predecessor_coverage.lock";
const EMPTY_V3_CREATE_SHARD_FENCE_FILE: &str = "create_shard_v3_empty_fence.json";
const CONVERSATION_WRITER_SCHEMA_VERSION: u16 = 1;
/// A claim on a conversation its owner's provider continued into. Older
/// runtimes refuse the whole shard rather than rewrite it without the marker.
const CONTINUED_CONVERSATION_WRITER_SCHEMA_VERSION: u16 = 2;
/// A claim whose owner hands the conversation to one exact create. It exists
/// only while that handoff is pending; older runtimes refuse the whole shard
/// meanwhile rather than rewrite it without the handoff.
const HANDOFF_CONVERSATION_WRITER_SCHEMA_VERSION: u16 = 3;
/// Writer claims of conversations whose owner's create named none: its Host
/// observed the conversation first, and the owner's record keeps that
/// observation. They live beside the ordinary claims of the same shard, under
/// its lock, in a file older runtimes never open: to them such a record names
/// no conversation, and a claim on it would read as a changed owner.
const CONVERSATION_WRITER_FILE: &str = "conversation_writer";
const OBSERVED_CONVERSATION_WRITER_FILE: &str = "conversation_writer_observed";
/// What a runtime says of conversation writer records a newer one wrote.
const MANAGED_CONVERSATION_WRITER_NEWER: &str = "hmux_managed_conversation_writer_newer: a newer Hmux on this computer recorded who writes this conversation; update Dure here to continue it";
const PROVIDER_RELEASE_GUARD_SCHEMA_VERSION: u16 = 1;
const MANAGED_STOP_SCHEMA: &str = "hmux-managed-stop-v1";
const ARCHIVED_UNTOUCHED_STOP_RECEIPT_VERSION: u64 = 3;
const CURRENT_STOP_RECEIPT_VERSION: u64 = 2;
#[cfg(debug_assertions)]
const TEST_CHAIN_LIMIT_ENV: &str = "HMUX_TEST_MANAGED_CREATE_CHAIN_LIMIT";

/// The most identities one successor chain may hold: as many as one chain stop
/// can name on the wire. A debug build lets a test lower it, never raise it, so
/// that a short chain reaches it.
#[must_use]
pub fn max_successor_chain_identities() -> usize {
    #[cfg(debug_assertions)]
    if let Some(limit) = std::env::var(TEST_CHAIN_LIMIT_ENV)
        .ok()
        .and_then(|limit| limit.parse::<usize>().ok())
    {
        return limit.min(MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES);
    }
    MAX_MANAGED_CREATE_CHAIN_STOP_IDENTITIES
}

/// A fixed-inode, generation-preserving create ledger keyed by logical
/// session. Different canonical requests never reuse one logical session ID;
/// callers create a fresh session identity for a replacement generation.
pub enum ManagedCreateLedgerState {
    Prepared(ManagedCreateLedgerReservation),
    SpawnReserved {
        reservation: ManagedCreateLedgerReservation,
        host_process: ProcessDescriptor,
    },
    LaunchReleased {
        reservation: ManagedCreateLedgerReservation,
        host_process: ProcessDescriptor,
        starting_generation: Option<Box<ManagedStartingGeneration>>,
    },
    Completed(String),
    Retired,
}

/// Identity-only projection used when the caller no longer has the canonical
/// create request. The reservation variants retain the record CAS; they do not
/// expose or reconstruct the request digest.
pub enum ManagedCreateReconcileLedgerState {
    NotFound,
    PreSpawnAbsenceUnverified(ManagedCreateLedgerReservation),
    PreSpawnAbsenceCheckpointed(ManagedCreateLedgerReservation),
    SpawnReserved {
        reservation: ManagedCreateLedgerReservation,
        host_process: ProcessDescriptor,
    },
    LaunchReleased {
        reservation: ManagedCreateLedgerReservation,
        host_process: ProcessDescriptor,
        starting_generation: Option<Box<ManagedStartingGeneration>>,
        provider_release_guard: bool,
    },
    Completed(ManagedCreateReceipt),
    Pending,
    Retiring(ManagedStopReceipt),
    AbandonedBeforeCompletion,
    Retired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedCreateSuccessorLedgerState {
    NotFound,
    Pending,
    /// Destructive cleanup durably closed successor admission.
    Closed,
    /// The immutable edge was already durable before this reservation call.
    Existing(ManagedCreateSuccessorIdentity),
    /// The immutable edge was already durable, but its replaceable launch
    /// authority is currently unavailable.
    ExistingUnavailable {
        successor: ManagedCreateSuccessorIdentity,
        error: Box<ManagedCreateAdmissionError>,
    },
    /// This reservation call published the immutable edge.
    Created(ManagedCreateSuccessorIdentity),
}

/// Complete identity and retirement lineage recovered for one successor chain.
#[cfg(any(feature = "local-runtime", test))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedCreateSuccessorChain {
    identities: Vec<ManagedCreateReconcileRequest>,
    prior_stop_receipts: Vec<ManagedStopReceipt>,
}

#[cfg(any(feature = "local-runtime", test))]
impl ManagedCreateSuccessorChain {
    fn new(
        identities: Vec<ManagedCreateReconcileRequest>,
        prior_stop_receipts: Vec<ManagedStopReceipt>,
    ) -> Self {
        Self {
            identities,
            prior_stop_receipts,
        }
    }

    #[must_use]
    pub fn identities(&self) -> &[ManagedCreateReconcileRequest] {
        &self.identities
    }

    #[must_use]
    pub fn root(&self) -> &ManagedCreateReconcileRequest {
        self.identities
            .first()
            .expect("resolved managed create successor chain has a root identity")
    }

    #[must_use]
    pub fn effective(&self) -> &ManagedCreateReconcileRequest {
        self.identities
            .last()
            .expect("resolved managed create successor chain has an effective identity")
    }

    #[must_use]
    pub fn prior_stop_receipts(&self) -> &[ManagedStopReceipt] {
        &self.prior_stop_receipts
    }

    #[must_use]
    pub fn into_identities(self) -> Vec<ManagedCreateReconcileRequest> {
        self.identities
    }
}

/// Resolution of a managed-create identity through every durable successor
/// edge, including exact stop receipts owned by terminal ancestors.
#[cfg(any(feature = "local-runtime", test))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedCreateSuccessorChainResolution {
    NotFound,
    Completed {
        chain: ManagedCreateSuccessorChain,
        receipt: Box<ManagedCreateReceipt>,
    },
    Pending {
        chain: ManagedCreateSuccessorChain,
    },
    UnbornSuccessor {
        chain: ManagedCreateSuccessorChain,
        expected: ManagedCreateSuccessorIdentity,
    },
    Retiring {
        chain: ManagedCreateSuccessorChain,
        stop_receipt: Box<ManagedStopReceipt>,
    },
    TerminalWithoutSuccessor {
        chain: ManagedCreateSuccessorChain,
        stop_receipt: Option<Box<ManagedStopReceipt>>,
    },
}

/// Cycle fence shared by effectful advance and read-only recovery. The caller
/// supplies already-validated identities; this type owns only chain topology.
#[derive(Debug, Default)]
pub struct ManagedCreateSuccessorTraversal {
    visited: BTreeSet<(String, String, String)>,
}

impl ManagedCreateSuccessorTraversal {
    #[must_use]
    pub fn visit(&mut self, identity: &ManagedCreateReconcileRequest) -> bool {
        self.visited.insert((
            identity.workspace_id().to_string(),
            identity.session_id().to_string(),
            identity.idempotency_key().to_string(),
        ))
    }
}

/// Immutable target identity chosen under the source create-shard lock.
/// This frozen v1 wire shape remains readable in legacy sibling edges; v3
/// records carry complete policy evidence beside the identity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedCreateSuccessorIdentity {
    schema_version: u16,
    session_id: String,
    idempotency_key: String,
    request_digest: String,
    #[serde(skip)]
    policy_digests: Option<ManagedCreateSuccessorPolicyDigests>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorPolicyDigests {
    canonical_request_digest: String,
    rehost_recipe_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    canonical_rehost_recipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation_identity: Option<ProviderConversationIdentitySeed>,
}

impl ManagedCreateSuccessorIdentity {
    pub fn new(
        session_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        request_digest: impl Into<String>,
    ) -> Result<Self, ManagedCreateAdmissionError> {
        let identity = Self {
            schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
            session_id: session_id.into(),
            idempotency_key: idempotency_key.into(),
            request_digest: request_digest.into(),
            policy_digests: None,
        };
        validate_successor_identity(&identity)?;
        Ok(identity)
    }

    pub fn with_policy_digests(
        session_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        request_digest: impl Into<String>,
        canonical_request_digest: impl Into<String>,
        rehost_recipe_digest: Option<String>,
    ) -> Result<Self, ManagedCreateAdmissionError> {
        let identity = Self {
            schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
            session_id: session_id.into(),
            idempotency_key: idempotency_key.into(),
            request_digest: request_digest.into(),
            policy_digests: Some(ManagedCreateSuccessorPolicyDigests {
                canonical_request_digest: canonical_request_digest.into(),
                rehost_recipe_digest,
                canonical_rehost_recipe: None,
                conversation_identity: None,
            }),
        };
        validate_successor_identity(&identity)?;
        Ok(identity)
    }

    pub fn with_target_policy(
        session_id: impl Into<String>,
        idempotency_key: impl Into<String>,
        request_digest: impl Into<String>,
        canonical_request_digest: impl Into<String>,
        rehost_recipe_digest: Option<String>,
        canonical_rehost_recipe: Option<String>,
        conversation_identity: Option<ProviderConversationIdentitySeed>,
    ) -> Result<Self, ManagedCreateAdmissionError> {
        let identity = Self {
            schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
            session_id: session_id.into(),
            idempotency_key: idempotency_key.into(),
            request_digest: request_digest.into(),
            policy_digests: Some(ManagedCreateSuccessorPolicyDigests {
                canonical_request_digest: canonical_request_digest.into(),
                rehost_recipe_digest,
                canonical_rehost_recipe,
                conversation_identity,
            }),
        };
        validate_successor_identity(&identity)?;
        Ok(identity)
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    #[must_use]
    pub fn idempotency_key(&self) -> &str {
        &self.idempotency_key
    }

    pub fn ensure_request_policy_digests(
        &self,
        request_digest: &str,
        canonical_request_digest: &str,
        rehost_recipe_digest: Option<&str>,
    ) -> Result<(), ManagedCreateAdmissionError> {
        if self.request_digest != request_digest {
            return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict);
        }
        self.policy_digests.as_ref().map_or(Ok(()), |policy| {
            if policy.canonical_request_digest == canonical_request_digest
                && policy.rehost_recipe_digest.as_deref() == rehost_recipe_digest
            {
                Ok(())
            } else {
                Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
            }
        })
    }

    fn ensure_admitted_policy_digests(
        &self,
        canonical_request_digest: &str,
        rehost_recipe_digest: Option<&str>,
    ) -> Result<(), ManagedCreateAdmissionError> {
        match self.policy_digests.as_ref() {
            Some(policy)
                if policy.canonical_request_digest == canonical_request_digest
                    && policy.rehost_recipe_digest.as_deref() == rehost_recipe_digest =>
            {
                Ok(())
            }
            Some(_) => Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict),
            None if rehost_recipe_digest.is_none()
                && self.request_digest != canonical_request_digest =>
            {
                Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
            }
            None => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedCreateRetirement {
    NoLedger,
    Exact,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedCreateAdmissionError {
    GenerationRetiredExact,
    CanonicalRequestDigestConflict,
    CanonicalConversationIdentityConflict,
    CanonicalRehostRecipeConflict,
    SuccessorRequestDigestConflict,
    SuccessorLineageConflict,
    ConversationWriterConflict {
        provider_id: String,
        owner_workspace_id: String,
        owner_session_id: String,
    },
    /// The conversation's owner hands it to another exact create.
    ConversationWriterHandoffPending(Box<ConversationWriterHandoffRefusal>),
    Ledger(String),
}

/// Who holds a conversation that its owner hands to another create.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConversationWriterHandoffRefusal {
    pub provider_id: String,
    /// The label its preparer gave the handoff, such as the switching Agent.
    pub holder: String,
    pub source_workspace_id: String,
    pub source_session_id: String,
    pub target_workspace_id: String,
    pub target_session_id: String,
    /// Whether the switch's old session has already released the claim.
    pub source_stopped: bool,
}

impl ManagedCreateAdmissionError {
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::GenerationRetiredExact => {
                Some(hmux_runtime_contract::MANAGED_CREATE_RETIRED_EXACT_CODE)
            }
            Self::CanonicalRequestDigestConflict => {
                Some(hmux_runtime_contract::MANAGED_CREATE_REQUEST_DIGEST_CONFLICT_CODE)
            }
            Self::SuccessorRequestDigestConflict => {
                Some(hmux_runtime_contract::MANAGED_CREATE_SUCCESSOR_DIGEST_CONFLICT_CODE)
            }
            Self::ConversationWriterConflict { .. } | Self::ConversationWriterHandoffPending(_) => {
                Some(MANAGED_CONVERSATION_WRITER_CONFLICT_CODE)
            }
            Self::CanonicalConversationIdentityConflict
            | Self::CanonicalRehostRecipeConflict
            | Self::SuccessorLineageConflict
            | Self::Ledger(_) => None,
        }
    }

    /// Whether this exact logical create is bound to a different immutable
    /// source policy. Ordinary create keeps these distinctions; the explicit
    /// advance broker may reconcile the old source without parsing messages.
    #[must_use]
    pub fn canonical_source_changed(&self) -> bool {
        matches!(
            self,
            Self::CanonicalRequestDigestConflict
                | Self::CanonicalConversationIdentityConflict
                | Self::CanonicalRehostRecipeConflict
        )
    }

    #[must_use]
    pub fn successor_lineage_conflict(&self) -> bool {
        matches!(self, Self::SuccessorLineageConflict)
    }
}

impl std::fmt::Display for ManagedCreateAdmissionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GenerationRetiredExact => formatter
                .write_str("managed create generation is retired; use a new logical session id"),
            Self::CanonicalRequestDigestConflict => write!(
                formatter,
                "{}: the same idempotency identity is permanently bound to another canonical create request",
                hmux_runtime_contract::MANAGED_CREATE_REQUEST_DIGEST_CONFLICT_CODE
            ),
            Self::CanonicalConversationIdentityConflict => formatter.write_str(
                "hmux_managed_create_idempotency_conflict: exact conversation identity changed",
            ),
            Self::CanonicalRehostRecipeConflict => formatter.write_str(
                "hmux_managed_create_idempotency_conflict: canonical rehost recipe changed",
            ),
            Self::SuccessorRequestDigestConflict => write!(
                formatter,
                "{}: the terminal source is permanently bound to another successor request",
                hmux_runtime_contract::MANAGED_CREATE_SUCCESSOR_DIGEST_CONFLICT_CODE
            ),
            Self::SuccessorLineageConflict => formatter.write_str(
                "hmux_managed_create_successor_conflict: target lineage is already claimed",
            ),
            Self::ConversationWriterConflict {
                provider_id,
                owner_workspace_id,
                owner_session_id,
            } => write!(
                formatter,
                "{MANAGED_CONVERSATION_WRITER_CONFLICT_CODE}: provider {provider_id} conversation is already reserved by managed session {owner_workspace_id}/{owner_session_id}"
            ),
            Self::ConversationWriterHandoffPending(refusal) if refusal.source_stopped => write!(
                formatter,
                "{MANAGED_CONVERSATION_WRITER_CONFLICT_CODE}: provider {} conversation is held for the runtime switch of {}, whose old session {}/{} has stopped; it starts {}/{} next",
                refusal.provider_id,
                refusal.holder,
                refusal.source_workspace_id,
                refusal.source_session_id,
                refusal.target_workspace_id,
                refusal.target_session_id,
            ),
            Self::ConversationWriterHandoffPending(refusal) => write!(
                formatter,
                "{MANAGED_CONVERSATION_WRITER_CONFLICT_CODE}: provider {} conversation is held for the runtime switch of {}, which waits for its old session {}/{} to stop before it starts {}/{}",
                refusal.provider_id,
                refusal.holder,
                refusal.source_workspace_id,
                refusal.source_session_id,
                refusal.target_workspace_id,
                refusal.target_session_id,
            ),
            Self::Ledger(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ManagedCreateAdmissionError {}

impl From<String> for ManagedCreateAdmissionError {
    fn from(message: String) -> Self {
        Self::Ledger(message)
    }
}

/// Returns the bounded discovery paths whose create/retirement state still
/// needs its manifest as a durable launch witness. GC callers hold the
/// discovery maintenance fence before using this set for deletion.
pub fn pending_session_paths(discovery_root: &Path) -> Result<BTreeSet<PathBuf>, String> {
    pending_session_paths_with(discovery_root, |path| acquire_shard_lock(path).map(Some))
        .map(|paths| paths.expect("blocking shard admission acquires every lease"))
}

/// Capacity maintenance must defer rather than hold the root-exclusive lease
/// while waiting for an unrelated ledger owner.
#[cfg(feature = "local-runtime")]
pub(crate) fn try_pending_session_paths(
    discovery_root: &Path,
) -> Result<Option<BTreeSet<PathBuf>>, String> {
    pending_session_paths_with(discovery_root, |path| {
        RecoveryLock::try_acquire_for_maintenance(open_private_lock(path)?)
    })
}

fn pending_session_paths_with(
    discovery_root: &Path,
    acquire: impl Fn(&Path) -> Result<Option<RecoveryLock>, String>,
) -> Result<Option<BTreeSet<PathBuf>>, String> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(BTreeSet::new()));
        }
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let mut protected = BTreeSet::new();
    for index in 0..LEDGER_SHARDS {
        let lock_path = directory.join(format!("shard_{index:02x}.lock"));
        let shard_path = directory.join(format!("shard_{index:02x}.json"));
        if !private_path_exists(&shard_path)? {
            continue;
        }
        let Some(_lock) = acquire(&lock_path)? else {
            return Ok(None);
        };
        let shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, index)?;
        for record in shard.records.values() {
            let protect = match &record.state {
                ManagedCreateLedgerRecordState::Completed {
                    receipt,
                    retired: false,
                    ..
                } => {
                    let receipt: ManagedCreateReceipt = serde_json::from_str(receipt).map_err(|_| {
                        "hmux_managed_create_ledger_invalid: completed create receipt is malformed"
                            .to_string()
                    })?;
                    receipt
                        .validate()
                        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
                    if receipt.generation_fence().is_none() {
                        return Err(
                            "hmux_managed_create_ledger_invalid: completed create receipt has no generation fence"
                                .to_string(),
                        );
                    }
                    if receipt.workspace_id() != record.workspace_id
                        || receipt.session_id() != record.session_id
                        || receipt.idempotency_key() != record.idempotency_key
                        || receipt.discovery_root() != discovery_root
                        || record
                            .conversation_identity
                            .as_ref()
                            .is_some_and(|identity| identity.provider_id() != receipt.provider_id())
                    {
                        return Err(
                            "hmux_managed_create_ledger_conflict: completed create identity changed"
                                .to_string(),
                        );
                    }
                    true
                }
                state => matches!(
                    state,
                    ManagedCreateLedgerRecordState::RootLineagePending
                        | ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
                        | ManagedCreateLedgerRecordState::SpawnReserved { .. }
                        | ManagedCreateLedgerRecordState::LaunchReleased { .. }
                        | ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { .. }
                ),
            };
            if protect {
                let key = SessionLookupKey::new(&record.workspace_id, &record.session_id)
                    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
                protected.insert(key.relative_path());
            }
        }
    }
    Ok(Some(protected))
}

/// Which launch colours a create uses: the stored rehost seed when the recipe
/// actually carries one, the caller's request otherwise.
///
/// The outer `Option` is "is there a recipe", the inner is "does it carry a
/// seed". Collapsing both to `unwrap_or` made a recipe without a seed win, and
/// the session started on the type's default — opaque black.
fn resolved_launch_colors(
    stored: Option<Option<TerminalDefaultColors>>,
    request: Option<TerminalDefaultColors>,
) -> Option<TerminalDefaultColors> {
    stored.flatten().or(request)
}

pub struct ManagedCreateLedgerReservation {
    directory: PathBuf,
    lock_path: PathBuf,
    shard_path: PathBuf,
    record_key: String,
    record: ManagedCreateLedgerRecord,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedCreateLedgerShard {
    schema_version: u16,
    records: BTreeMap<String, ManagedCreateLedgerRecord>,
}

impl Default for ManagedCreateLedgerShard {
    fn default() -> Self {
        Self {
            schema_version: LEDGER_SHARD_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorShard {
    schema_version: u16,
    records: BTreeMap<String, ManagedCreateSuccessorRecord>,
}

impl Default for ManagedCreateSuccessorShard {
    fn default() -> Self {
        Self {
            schema_version: SUCCESSOR_LEDGER_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorDigestShard {
    schema_version: u16,
    records: BTreeMap<String, ManagedCreateSuccessorDigestRecord>,
}

impl Default for ManagedCreateSuccessorDigestShard {
    fn default() -> Self {
        Self {
            schema_version: SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorDigestRecord {
    schema_version: u16,
    edge_fingerprint: String,
    canonical_request_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raw_rehost_recipe_digest: Option<String>,
    created_unix_ms: u64,
}

/// Additive proof written before the corresponding launch-released ledger
/// record. Keeping this projection outside the shared ledger shard lets older
/// writers preserve evidence they do not understand.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedReleaseShard<T> {
    schema_version: u16,
    records: BTreeMap<String, T>,
}

impl<T> Default for ManagedReleaseShard<T> {
    fn default() -> Self {
        Self {
            schema_version: PROVIDER_RELEASE_GUARD_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedProviderReleaseGuardRecord {
    schema_version: u16,
    launch_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorPredecessorShard {
    schema_version: u16,
    records: BTreeMap<String, ManagedCreateSuccessorPredecessorRecord>,
}

impl Default for ManagedCreateSuccessorPredecessorShard {
    fn default() -> Self {
        Self {
            schema_version: SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorPredecessorRecord {
    schema_version: u16,
    workspace_id: String,
    target_session_id: String,
    target_idempotency_key: String,
    authority: ManagedCreateSuccessorPredecessorAuthority,
    created_unix_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum ManagedCreateSuccessorPredecessorAuthority {
    Root {
        create_fingerprint: String,
        #[serde(default, skip_serializing_if = "is_false")]
        legacy_predecessor_absence_proven: bool,
    },
    Predecessor {
        predecessor: ManagedCreateReconcileRequest,
        edge_fingerprint: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorPredecessorCoverageReceipt {
    schema_version: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    legacy_source_shards_by_target: Vec<[u64; SUCCESSOR_PREDECESSOR_BITMAP_WORDS]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    locator_shards: Vec<predecessor_locator::ShardManifest>,
}

#[derive(Clone, Debug)]
enum CompleteSuccessorPredecessorCoverage {
    LegacyReverseIndex,
    LegacyBitmapRequiresUpgrade,
    FrozenForwardLocator {
        coverage: predecessor_locator::Coverage,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateSuccessorRecord {
    schema_version: u16,
    workspace_id: String,
    source_session_id: String,
    source_idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    successor: Option<ManagedCreateSuccessorIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cleanup_closed_unix_ms: Option<u64>,
    created_unix_ms: u64,
}

/// Bounded history of prior conversations a fresh session observed before
/// switching away (`#3454`), kept on its create record so older records remain
/// ordered after the session switches or stops (`#3427`).
const MAX_PRIOR_OBSERVED_CONVERSATIONS: usize = 32;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PriorObservedConversation {
    conversation_identity: ProviderConversationIdentitySeed,
    observed_order: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedCreateLedgerRecord {
    schema_version: u16,
    workspace_id: String,
    session_id: String,
    idempotency_key: String,
    request_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation_identity: Option<ProviderConversationIdentitySeed>,
    #[serde(default, skip_serializing_if = "is_false")]
    conversation_writer_released: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    canonical_rehost_recipe: Option<String>,
    created_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authority: Option<ManagedCreateLedgerAuthorityV3>,
    /// The conversation the Host currently (or most recently) observed in a
    /// session whose create named none. Updated when the session switches
    /// conversations. Every shipped reader ignores it; one that rewrites the
    /// record drops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observed_conversation_identity: Option<ProviderConversationIdentitySeed>,
    /// Monotonic nanosecond stamp when this record claimed
    /// `observed_conversation_identity`. Optional so shipped readers ignore it
    /// and v0.3.11 records fall back to `created_unix_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observed_conversation_order: Option<u64>,
    /// Earlier conversations this fresh session observed before switching away.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_observed_conversations: Vec<PriorObservedConversation>,
    #[serde(flatten)]
    state: ManagedCreateLedgerRecordState,
}

impl ManagedCreateLedgerRecord {
    /// The conversation this record's writer claim is about: the one its
    /// create named, or else the one its Host observed most recently.
    fn claimed_conversation(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity
            .as_ref()
            .or(self.observed_conversation_identity.as_ref())
    }

    /// Monotonic order at which this fresh record observed `identity`, if ever.
    fn observed_order_of(&self, identity: &ProviderConversationIdentitySeed) -> Option<u64> {
        if self.conversation_identity.is_some() {
            return None;
        }
        if self.observed_conversation_identity.as_ref() == Some(identity) {
            return Some(
                self.observed_conversation_order
                    .unwrap_or_else(|| self.created_unix_ms.saturating_mul(1_000_000)),
            );
        }
        self.prior_observed_conversations
            .iter()
            .find(|entry| &entry.conversation_identity == identity)
            .map(|entry| entry.observed_order)
    }

    /// Whether this record ever claimed or observed `identity`.
    fn claimed_or_observed(&self, identity: &ProviderConversationIdentitySeed) -> bool {
        self.conversation_identity.as_ref() == Some(identity)
            || self.observed_order_of(identity).is_some()
    }

    /// Update the fresh record's current observed conversation to `observed`
    /// at `order`, retaining any previous observation in bounded history so
    /// older records remain ordered after the switch or stop (`#3427`).
    /// Returns the superseded observation, if any.
    fn set_observed_conversation(
        &mut self,
        observed: ProviderConversationIdentitySeed,
        order: u64,
    ) -> Option<ProviderConversationIdentitySeed> {
        self.prior_observed_conversations
            .retain(|entry| entry.conversation_identity != observed);
        let previous = self
            .observed_conversation_identity
            .replace(observed.clone());
        let previous_order = self.observed_conversation_order.replace(order);
        let previous = previous.filter(|prev| prev != &observed);
        if let Some(prev) = previous.as_ref() {
            self.prior_observed_conversations
                .retain(|entry| &entry.conversation_identity != prev);
            self.prior_observed_conversations
                .push(PriorObservedConversation {
                    conversation_identity: prev.clone(),
                    observed_order: previous_order
                        .unwrap_or_else(|| self.created_unix_ms.saturating_mul(1_000_000)),
                });
            if self.prior_observed_conversations.len() > MAX_PRIOR_OBSERVED_CONVERSATIONS {
                let overflow =
                    self.prior_observed_conversations.len() - MAX_PRIOR_OBSERVED_CONVERSATIONS;
                self.prior_observed_conversations.drain(..overflow);
            }
        }
        previous
    }
}

fn next_observed_conversation_order() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static LAST_ORDER: AtomicU64 = AtomicU64::new(0);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |duration| {
            u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
        })
        .max(1);
    let mut previous = LAST_ORDER.load(Ordering::Relaxed);
    loop {
        let next = now_ns.max(previous.saturating_add(1));
        match LAST_ORDER.compare_exchange_weak(previous, next, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => return next,
            Err(observed) => previous = observed,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ManagedCreateLedgerAuthorityV3 {
    lineage: ManagedCreateLineageAuthorityV3,
    successor: ManagedCreateSuccessorSlotV3,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ManagedCreateLineageAuthorityV3 {
    Root {
        #[serde(default, skip_serializing_if = "is_false")]
        legacy_predecessor_absence_proven: bool,
    },
    Predecessor {
        source: ManagedCreateReconcileRequest,
        edge_fingerprint: String,
    },
    /// This record predates direct lineage and retains its immutable sibling
    /// projection as decode-only ancestry authority.
    LegacyV2,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ManagedCreateSuccessorSlotV3 {
    Vacant,
    Intent {
        successor: Box<ManagedCreateSuccessorIdentity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy_digests: Option<ManagedCreateSuccessorPolicyDigests>,
    },
    Closed {
        closed_unix_ms: u64,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedConversationWriterShard {
    schema_version: u16,
    claims: BTreeMap<String, ManagedConversationWriterClaim>,
}

impl Default for ManagedConversationWriterShard {
    fn default() -> Self {
        Self {
            schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
            claims: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedConversationWriterClaim {
    schema_version: u16,
    conversation_identity: ProviderConversationIdentitySeed,
    owner: ManagedConversationWriterOwner,
    /// The owner's create-time conversation, when its provider continued from
    /// it into this one. The owner record keeps that create-time identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continued_from: Option<ProviderConversationIdentitySeed>,
    /// The one create the owner hands this conversation to, while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    handoff: Option<ManagedConversationWriterHandoff>,
    /// The owner's create named no conversation. Its record keeps the one its
    /// Host observed first, which is this claim's conversation. Set by the
    /// file the claim is in, never written into it.
    #[serde(skip)]
    observed: bool,
}

impl ManagedConversationWriterClaim {
    /// The conversation the owner's create record names, or for an observed
    /// claim, the one its Host observed first.
    fn owner_conversation(&self) -> &ProviderConversationIdentitySeed {
        self.continued_from
            .as_ref()
            .unwrap_or(&self.conversation_identity)
    }

    /// Whether `record` is still this claim's owner record as to its
    /// conversation. An observed claim needs a record whose create named none
    /// and whose latest recorded observation, if still present, matches this
    /// claim: an older runtime that rewrote the record dropped the field
    /// without changing the owner, whereas a different observation proves the
    /// fresh session moved on to another conversation (#3454).
    fn owner_record_names_conversation(&self, record: &ManagedCreateLedgerRecord) -> bool {
        if self.observed {
            record.conversation_identity.is_none()
                && record
                    .observed_conversation_identity
                    .as_ref()
                    .is_none_or(|observed| observed == &self.conversation_identity)
        } else {
            record.conversation_identity.as_ref() == Some(self.owner_conversation())
        }
    }

    /// The schema version this claim's optional parts require.
    fn required_schema_version(&self) -> u16 {
        if self.handoff.is_some() {
            HANDOFF_CONVERSATION_WRITER_SCHEMA_VERSION
        } else if self.continued_from.is_some() {
            CONTINUED_CONVERSATION_WRITER_SCHEMA_VERSION
        } else {
            CONVERSATION_WRITER_SCHEMA_VERSION
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedConversationWriterOwner {
    workspace_id: String,
    session_id: String,
    idempotency_key: String,
    request_digest: String,
}

/// One conversation's writer claims, read under its shard lock: the ordinary
/// file every runtime reads, and the observed file beside it.
struct ManagedConversationWriterAdmission {
    directory: PathBuf,
    shard_path: PathBuf,
    claim_key: String,
    shard: ManagedConversationWriterShard,
    observed_path: PathBuf,
    observed: ManagedConversationWriterShard,
    /// Conversations whose observed claim outranks the ordinary one, read
    /// under the lock before any record lock is taken.
    observed_first: BTreeSet<String>,
    _lock: RecoveryLock,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum ManagedCreateLedgerRecordState {
    /// Decode-only write-ahead marker emitted by the preceding v2 lineage
    /// writer while its Root reverse projection was not yet durable.
    RootLineagePending,
    /// A v3 predecessor-owned target that consumes its create capacity but is
    /// not launch-authoritative until the exact source is terminal.
    SuccessorLineagePending,
    /// Additive durable state written by current creators before they inspect
    /// discovery. Legacy `Prepared` records lack this provenance and can never
    /// be promoted automatically.
    PreSpawnAbsenceUnverified,
    Prepared,
    PreSpawnAbsenceCheckpointed,
    SpawnReserved {
        host_process: ProcessDescriptor,
    },
    LaunchReleased {
        host_process: ProcessDescriptor,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        starting_generation: Option<Box<ManagedStartingGeneration>>,
    },
    Completed {
        receipt: String,
        #[serde(default)]
        retired: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retiring_stop_receipt: Option<String>,
    },
    RetiringBeforeCreateCompletion {
        stop_receipt: String,
    },
    RetiredBeforeCreateCompletion {
        stop_receipt: String,
    },
    AbandonedBeforeCreateCompletion,
    /// A predecessor edge was durable but this target had not begun create
    /// admission. This one terminal fact fences both target creation and any
    /// later successor allocation; older readers reject the unknown state.
    CleanupClosedBeforeCreateAdmission,
}

/// What a broker needs from the original request to finish a Ready launch.
/// Older launches without this proof still require the original request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedCreateReceiptPolicy {
    launch_fingerprint: String,
    pub provider_id: String,
    pub permission_mode: hmux_runtime_contract::PermissionMode,
    pub required_host_capabilities: Vec<String>,
}

/// Exact generation evidence checkpointed by a managed Host after its provider
/// process exists but before the Host publishes Ready. This is recovery
/// authority only for an abandoned Starting manifest; a live or unobservable
/// process generation remains fail-closed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedStartingGeneration {
    idempotency_key: String,
    host_process: ProcessDescriptor,
    provider_process: ProcessDescriptor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_containment: Option<ManagedStartingProviderContainment>,
    generation_fence: ManagedCreateGenerationFence,
    endpoint: LocalEndpoint,
    capability_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation_identity: Option<ProviderConversationIdentitySeed>,
}

/// Platform-exact containment established before a managed provider may
/// execute. Older Unix checkpoints omit this field and retain their existing
/// POSIX-session absence proof; Windows cleanup requires the explicit Job
/// ownership variant because leader-process absence alone cannot prove that
/// descendants are gone.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedStartingProviderContainment {
    PosixSessionV1,
    WindowsKillOnJobCloseV1,
}

/// Provider-neutral evidence that one create attempt crossed launch release.
/// The runtime combines this immutable ledger projection with an exact
/// Ready/Exited manifest before constructing destructive stop authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedCreateLaunchedGenerationEvidence {
    host_process: ProcessDescriptor,
    conversation_identity: Option<ProviderConversationIdentitySeed>,
    starting_generation: Option<ManagedStartingGeneration>,
    pub receipt_policy: Option<ManagedCreateReceiptPolicy>,
}

impl ManagedCreateLaunchedGenerationEvidence {
    #[must_use]
    pub fn host_process(&self) -> &ProcessDescriptor {
        &self.host_process
    }

    #[must_use]
    pub fn conversation_identity(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity.as_ref()
    }

    #[must_use]
    pub fn starting_generation(&self) -> Option<&ManagedStartingGeneration> {
        self.starting_generation.as_ref()
    }
}

/// Immutable, owner-only source evidence for one completed logical
/// generation. A persisted conversation identity is an exact additional
/// fence; its absence means no identity was known at create time. An incoming
/// replacement request is never allowed to redefine either fact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedCreateCompletedGenerationEvidence {
    receipt: ManagedCreateReceipt,
    observed_conversation: Option<ProviderConversationIdentitySeed>,
    conversation_identity: Option<ProviderConversationIdentitySeed>,
}

impl ManagedCreateCompletedGenerationEvidence {
    /// Fresh launches can learn a conversation only after thread start.
    /// If the Host has recorded it, it fences resumption like a create seed.
    #[must_use]
    pub fn known_conversation(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity()
            .or(self.observed_conversation.as_ref())
    }

    #[must_use]
    pub fn receipt(&self) -> &ManagedCreateReceipt {
        &self.receipt
    }

    #[must_use]
    pub fn conversation_identity(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity.as_ref()
    }
}

impl ManagedStartingGeneration {
    pub fn new(
        idempotency_key: impl Into<String>,
        host_process: ProcessDescriptor,
        provider_process: ProcessDescriptor,
        generation_fence: ManagedCreateGenerationFence,
        endpoint: LocalEndpoint,
        capability_token: impl Into<String>,
        conversation_identity: Option<ProviderConversationIdentitySeed>,
    ) -> Result<Self, String> {
        let generation = Self {
            idempotency_key: idempotency_key.into(),
            host_process,
            provider_process,
            provider_containment: None,
            generation_fence,
            endpoint,
            capability_token: capability_token.into(),
            conversation_identity,
        };
        validate_starting_generation(&generation)?;
        Ok(generation)
    }

    pub fn with_provider_containment(
        mut self,
        provider_containment: ManagedStartingProviderContainment,
    ) -> Result<Self, String> {
        self.provider_containment = Some(provider_containment);
        validate_starting_generation(&self)?;
        Ok(self)
    }

    #[must_use]
    pub fn idempotency_key(&self) -> &str {
        &self.idempotency_key
    }

    #[must_use]
    pub fn host_process(&self) -> &ProcessDescriptor {
        &self.host_process
    }

    #[must_use]
    pub fn provider_process(&self) -> &ProcessDescriptor {
        &self.provider_process
    }

    #[must_use]
    pub fn provider_containment(&self) -> Option<ManagedStartingProviderContainment> {
        self.provider_containment
    }

    #[must_use]
    pub fn generation_fence(&self) -> &ManagedCreateGenerationFence {
        &self.generation_fence
    }

    #[must_use]
    pub fn endpoint(&self) -> &LocalEndpoint {
        &self.endpoint
    }

    #[must_use]
    pub fn capability_token(&self) -> &str {
        &self.capability_token
    }

    #[must_use]
    pub fn conversation_identity(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity.as_ref()
    }
}

/// Reads one permanent create identity without supplying or comparing a new
/// request digest. A mismatched idempotency key is an authority failure, never
/// a miss and never permission to reuse the logical session.
pub fn reconcile_identity(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileLedgerState, String> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateReconcileLedgerState::NotFound);
        }
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(request.workspace_id(), request.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(ManagedCreateReconcileLedgerState::NotFound);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key).cloned() else {
        return Ok(ManagedCreateReconcileLedgerState::NotFound);
    };
    validate_record(&record, request.workspace_id(), request.session_id())?;
    if record.idempotency_key != request.idempotency_key() {
        return Err(
            "hmux_managed_create_reconcile_authority_unavailable: idempotency identity changed"
                .to_string(),
        );
    }
    reconcile_record_state(
        &directory,
        &lock_path,
        &shard_path,
        &record_key,
        &record,
        request,
    )
}

fn reconcile_record_state(
    directory: &Path,
    lock_path: &Path,
    shard_path: &Path,
    record_key: &str,
    record: &ManagedCreateLedgerRecord,
    request: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileLedgerState, String> {
    let reservation = || ManagedCreateLedgerReservation {
        directory: directory.to_path_buf(),
        lock_path: lock_path.to_path_buf(),
        shard_path: shard_path.to_path_buf(),
        record_key: record_key.to_string(),
        record: record.clone(),
    };
    match &record.state {
        ManagedCreateLedgerRecordState::RootLineagePending => {
            Ok(ManagedCreateReconcileLedgerState::Pending)
        }
        ManagedCreateLedgerRecordState::SuccessorLineagePending => {
            Ok(ManagedCreateReconcileLedgerState::Pending)
        }
        ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified => {
            Ok(ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(reservation()))
        }
        ManagedCreateLedgerRecordState::Prepared => Ok(ManagedCreateReconcileLedgerState::Pending),
        ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed => {
            Ok(ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(reservation()))
        }
        ManagedCreateLedgerRecordState::SpawnReserved { host_process } => {
            Ok(ManagedCreateReconcileLedgerState::SpawnReserved {
                reservation: reservation(),
                host_process: host_process.clone(),
            })
        }
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } => Ok(ManagedCreateReconcileLedgerState::LaunchReleased {
            reservation: reservation(),
            host_process: host_process.clone(),
            starting_generation: starting_generation.clone(),
            provider_release_guard: matching_provider_release_guard(directory, record_key, record)?,
        }),
        ManagedCreateLedgerRecordState::Completed {
            retired: false,
            retiring_stop_receipt: Some(stop_receipt),
            ..
        }
        | ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { stop_receipt } => {
            let receipt = decode_persisted_stop_receipt(
                stop_receipt,
                "hmux_managed_create_ledger_invalid: retiring stop receipt is malformed",
            )?;
            if receipt.workspace_id() != request.workspace_id()
                || receipt.session_id() != request.session_id()
            {
                return Err(
                    "hmux_managed_create_ledger_conflict: retiring stop identity changed"
                        .to_string(),
                );
            }
            Ok(ManagedCreateReconcileLedgerState::Retiring(receipt))
        }
        ManagedCreateLedgerRecordState::Completed {
            receipt,
            retired: false,
            retiring_stop_receipt: None,
        } => {
            let receipt: ManagedCreateReceipt = serde_json::from_str(receipt).map_err(|_| {
                "hmux_managed_create_ledger_invalid: completed create receipt is malformed"
                    .to_string()
            })?;
            receipt
                .validate()
                .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
            if receipt.workspace_id() != request.workspace_id()
                || receipt.session_id() != request.session_id()
                || receipt.idempotency_key() != request.idempotency_key()
            {
                return Err(
                    "hmux_managed_create_ledger_conflict: completed create identity changed"
                        .to_string(),
                );
            }
            Ok(ManagedCreateReconcileLedgerState::Completed(receipt))
        }
        ManagedCreateLedgerRecordState::Completed { retired: true, .. }
        | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { .. }
        | ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => {
            Ok(ManagedCreateReconcileLedgerState::Retired)
        }
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion => {
            Ok(ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion)
        }
    }
}

struct SuccessorSlotReservation {
    _source_lock: RecoveryLock,
    directory: PathBuf,
    source_path: PathBuf,
    source_shard: ManagedCreateLedgerShard,
    source_record: ManagedCreateLedgerRecord,
    record_key: String,
}

struct SuccessorPredecessorReservation {
    directory: PathBuf,
    shard_path: PathBuf,
    payload: Option<BoundedSuccessorShardPayload>,
    _lock: RecoveryLock,
}

struct LockedSuccessorPredecessorShard {
    directory: PathBuf,
    shard_path: PathBuf,
    target_key: String,
    shard: ManagedCreateSuccessorPredecessorShard,
    lock: RecoveryLock,
}

struct BoundedSuccessorShardPayload(Vec<u8>);

struct ManagedCreateLineageContext<'a> {
    canonical_rehost_recipe: Option<&'a str>,
    conversation_identity: Option<&'a ProviderConversationIdentitySeed>,
    admission: ManagedCreateLineageAdmission,
}

enum ManagedCreateSuccessorPredecessorProjection {
    Root,
    Predecessor(ManagedCreateReconcileRequest),
    Missing,
}

enum ManagedCreateSuccessorSourceState {
    Pending,
    CleanupClosed,
    #[cfg(any(feature = "local-runtime", test))]
    Retiring(Box<ManagedStopReceipt>),
    #[cfg(not(any(feature = "local-runtime", test)))]
    Retiring,
    #[cfg(any(feature = "local-runtime", test))]
    Completed(Box<ManagedCreateReceipt>),
    #[cfg(not(any(feature = "local-runtime", test)))]
    Completed,
    Terminal {
        #[cfg(any(feature = "local-runtime", test))]
        stop_receipt: Option<Box<ManagedStopReceipt>>,
    },
}

impl ManagedCreateSuccessorSourceState {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::CleanupClosed | Self::Terminal { .. })
    }
}

enum ManagedCreateSuccessorSlot {
    Vacant(Box<SuccessorSlotReservation>),
    Existing(Box<ManagedCreateSuccessorIdentity>),
    Closed,
}

enum ManagedCreateSuccessorInspection {
    NotFound,
    Found {
        source: ManagedCreateSuccessorSourceState,
        source_record: Box<ManagedCreateLedgerRecord>,
        source_lock: Option<RecoveryLock>,
        slot: ManagedCreateSuccessorSlot,
    },
}

#[cfg(any(feature = "local-runtime", test))]
fn terminal_stop_receipt(
    record: &ManagedCreateLedgerRecord,
) -> Result<Option<Box<ManagedStopReceipt>>, ManagedCreateAdmissionError> {
    let serialized = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            retired: true,
            retiring_stop_receipt,
            ..
        } => Some(retiring_stop_receipt.as_deref().ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: retired completion has no stop receipt"
                    .to_string(),
            )
        })?),
        ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { stop_receipt } => {
            Some(stop_receipt.as_str())
        }
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
        | ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => None,
        ManagedCreateLedgerRecordState::RootLineagePending => None,
        _ => None,
    };
    serialized
        .map(|serialized| {
            decode_persisted_stop_receipt(
                serialized,
                "hmux_managed_create_ledger_invalid: terminal stop receipt is malformed",
            )
            .map(Box::new)
            .map_err(ManagedCreateAdmissionError::Ledger)
        })
        .transpose()
}

fn admitted_rehost_recipe_digest(
    record: &ManagedCreateLedgerRecord,
) -> Result<Option<String>, ManagedCreateAdmissionError> {
    record
        .canonical_rehost_recipe
        .as_deref()
        .map(|serialized| {
            let source_recipe = decode_canonical_rehost_recipe(
                serialized,
                &record.workspace_id,
                &record.session_id,
            )?;
            let rehost = serde_json::to_string(source_recipe.rehost()).map_err(|error| {
                format!("hmux_managed_create_ledger_invalid: rehost recipe digest failed: {error}")
            })?;
            Ok(request_fingerprint(&[&rehost]))
        })
        .transpose()
}

fn ensure_expected_successor_record(
    expected: &ManagedCreateSuccessorIdentity,
    record: &ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    if matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        let direct_predecessor = matches!(
            record
                .authority
                .as_ref()
                .map(|authority| &authority.lineage),
            Some(ManagedCreateLineageAuthorityV3::Predecessor { .. })
        );
        return if record.request_digest
            == if direct_predecessor {
                successor_canonical_request_digest(expected)
            } else {
                expected.request_digest.as_str()
            } {
            Ok(())
        } else {
            Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict)
        };
    }
    let rehost_recipe_digest = admitted_rehost_recipe_digest(record)?;
    expected.ensure_admitted_policy_digests(&record.request_digest, rehost_recipe_digest.as_deref())
}

fn successor_edge_fingerprint(
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<String, ManagedCreateAdmissionError> {
    let serialized = serde_json::to_string(successor).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: edge fingerprint serialization failed"
                .to_string(),
        )
    })?;
    Ok(request_fingerprint(&[
        "managed-create-successor-digest-v1",
        source.workspace_id(),
        source.session_id(),
        source.idempotency_key(),
        &serialized,
    ]))
}

fn managed_create_root_fingerprint(record: &ManagedCreateLedgerRecord) -> String {
    let (recipe_presence, canonical_rehost_recipe) = match &record.canonical_rehost_recipe {
        Some(recipe) => ("present", recipe.as_str()),
        None => ("absent", ""),
    };
    request_fingerprint(&[
        "managed-create-successor-root-v1",
        &record.workspace_id,
        &record.session_id,
        &record.idempotency_key,
        &record.request_digest,
        recipe_presence,
        canonical_rehost_recipe,
    ])
}

fn attach_successor_policy_digests(
    mut successor: ManagedCreateSuccessorIdentity,
    record: Option<&ManagedCreateSuccessorDigestRecord>,
) -> ManagedCreateSuccessorIdentity {
    if let Some(record) = record {
        successor.policy_digests = Some(ManagedCreateSuccessorPolicyDigests {
            canonical_request_digest: record.canonical_request_digest.clone(),
            rehost_recipe_digest: record.raw_rehost_recipe_digest.clone(),
            canonical_rehost_recipe: None,
            conversation_identity: None,
        });
    }
    successor
}

fn successor_digest_record(
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<Option<ManagedCreateSuccessorDigestRecord>, ManagedCreateAdmissionError> {
    successor
        .policy_digests
        .as_ref()
        .map(|policy| {
            Ok(ManagedCreateSuccessorDigestRecord {
                schema_version: SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION,
                edge_fingerprint: successor_edge_fingerprint(source, successor)?,
                canonical_request_digest: policy.canonical_request_digest.clone(),
                raw_rehost_recipe_digest: policy.rehost_recipe_digest.clone(),
                created_unix_ms: unix_time_ms(),
            })
        })
        .transpose()
}

fn successor_canonical_request_digest(successor: &ManagedCreateSuccessorIdentity) -> &str {
    successor
        .policy_digests
        .as_ref()
        .map_or(successor.request_digest.as_str(), |policy| {
            policy.canonical_request_digest.as_str()
        })
}

fn successor_has_direct_lineage(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
) -> Result<bool, ManagedCreateAdmissionError> {
    let Some(record) = read_lineage_create_record(discovery_root, source)? else {
        return Ok(false);
    };
    let Some(ManagedCreateLedgerAuthorityV3 {
        successor:
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            },
        ..
    }) = record.authority.as_ref()
    else {
        return Ok(false);
    };
    let mut successor = successor.as_ref().clone();
    successor.policy_digests = policy_digests.clone();
    successor.ensure_request_policy_digests(
        &expected.request_digest,
        expected
            .policy_digests
            .as_ref()
            .map_or(expected.request_digest.as_str(), |policy| {
                policy.canonical_request_digest.as_str()
            }),
        expected
            .policy_digests
            .as_ref()
            .and_then(|policy| policy.rehost_recipe_digest.as_deref()),
    )?;
    Ok(successor.session_id == expected.session_id
        && successor.idempotency_key == expected.idempotency_key)
}

fn inspect_successor_node(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected_successor: Option<&ManagedCreateSuccessorIdentity>,
) -> Result<ManagedCreateSuccessorInspection, ManagedCreateAdmissionError> {
    source.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateSuccessorInspection::NotFound);
        }
        Err(_) => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            ));
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(ManagedCreateSuccessorInspection::NotFound);
    }
    let source_lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    let index = shard_index(&record_key)?;
    validate_shard(&shard, index)?;
    let Some(source_record) = shard.records.get(&record_key).cloned() else {
        return Ok(ManagedCreateSuccessorInspection::NotFound);
    };
    validate_record(&source_record, source.workspace_id(), source.session_id())?;
    if source_record.idempotency_key != source.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_advance_authority_unavailable: source idempotency identity changed"
                .to_string(),
        ));
    }
    if let Some(expected) = expected_successor {
        ensure_expected_successor_record(expected, &source_record)?;
    }

    let direct_authority = source_record.authority.is_some();
    let (successors, successor_digests) = if direct_authority {
        (
            ManagedCreateSuccessorShard::default(),
            ManagedCreateSuccessorDigestShard::default(),
        )
    } else {
        read_successor_topology_snapshot(&directory, index)?
    };

    let source_state = match reconcile_record_state(
        &directory,
        &lock_path,
        &shard_path,
        &record_key,
        &source_record,
        source,
    )? {
        ManagedCreateReconcileLedgerState::Completed(receipt) => {
            #[cfg(any(feature = "local-runtime", test))]
            {
                ManagedCreateSuccessorSourceState::Completed(Box::new(receipt))
            }
            #[cfg(not(any(feature = "local-runtime", test)))]
            {
                drop(receipt);
                ManagedCreateSuccessorSourceState::Completed
            }
        }
        ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion => {
            ManagedCreateSuccessorSourceState::Terminal {
                #[cfg(any(feature = "local-runtime", test))]
                stop_receipt: None,
            }
        }
        ManagedCreateReconcileLedgerState::Retired
            if matches!(
                &source_record.state,
                ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
            ) =>
        {
            ManagedCreateSuccessorSourceState::CleanupClosed
        }
        ManagedCreateReconcileLedgerState::Retired => ManagedCreateSuccessorSourceState::Terminal {
            #[cfg(any(feature = "local-runtime", test))]
            stop_receipt: terminal_stop_receipt(&source_record)?,
        },
        ManagedCreateReconcileLedgerState::Retiring(stop_receipt) => {
            #[cfg(any(feature = "local-runtime", test))]
            {
                ManagedCreateSuccessorSourceState::Retiring(Box::new(stop_receipt))
            }
            #[cfg(not(any(feature = "local-runtime", test)))]
            {
                drop(stop_receipt);
                ManagedCreateSuccessorSourceState::Retiring
            }
        }
        ManagedCreateReconcileLedgerState::NotFound => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: locked source disappeared during inspection"
                    .to_string(),
            ));
        }
        ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(_)
        | ManagedCreateReconcileLedgerState::PreSpawnAbsenceCheckpointed(_)
        | ManagedCreateReconcileLedgerState::SpawnReserved { .. }
        | ManagedCreateReconcileLedgerState::LaunchReleased { .. }
        | ManagedCreateReconcileLedgerState::Pending => ManagedCreateSuccessorSourceState::Pending,
    };

    let persisted_slot = if let Some(authority) = &source_record.authority {
        match &authority.successor {
            ManagedCreateSuccessorSlotV3::Vacant => None,
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            } => {
                let mut successor = successor.as_ref().clone();
                successor.policy_digests = policy_digests.clone();
                Some(ManagedCreateSuccessorSlot::Existing(Box::new(successor)))
            }
            ManagedCreateSuccessorSlotV3::Closed { .. } => Some(ManagedCreateSuccessorSlot::Closed),
        }
    } else {
        match successors.records.get(&record_key) {
            Some(existing) => {
                validate_successor_record(existing, source, &record_key, index)?;
                Some(match &existing.successor {
                    Some(successor) => ManagedCreateSuccessorSlot::Existing(Box::new(
                        attach_successor_policy_digests(
                            successor.clone(),
                            successor_digests.records.get(&record_key),
                        ),
                    )),
                    None => ManagedCreateSuccessorSlot::Closed,
                })
            }
            None => None,
        }
    };
    if matches!(
        &persisted_slot,
        Some(ManagedCreateSuccessorSlot::Existing(_))
    ) && matches!(
        &source_state,
        ManagedCreateSuccessorSourceState::CleanupClosed
    ) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: cleanup-closed target has a successor edge"
                .to_string(),
        ));
    }
    let inspected_source_record = source_record.clone();
    let (slot, retained_source_lock) = if matches!(
        &source_state,
        ManagedCreateSuccessorSourceState::CleanupClosed
    ) {
        (ManagedCreateSuccessorSlot::Closed, Some(source_lock))
    } else {
        match persisted_slot {
            Some(slot) => (slot, Some(source_lock)),
            None => (
                ManagedCreateSuccessorSlot::Vacant(Box::new(SuccessorSlotReservation {
                    _source_lock: source_lock,
                    directory,
                    source_path: shard_path,
                    source_shard: shard,
                    source_record,
                    record_key,
                })),
                None,
            ),
        }
    };
    Ok(ManagedCreateSuccessorInspection::Found {
        source: source_state,
        source_record: Box::new(inspected_source_record),
        source_lock: retained_source_lock,
        slot,
    })
}

#[cfg(any(feature = "local-runtime", test))]
#[derive(Clone, Copy)]
enum ManagedCreateSuccessorChainMode {
    ReadOnly,
    PrepareReconciliation,
    ClaimCleanup,
}

/// Follows only already-durable successor edges. This never invokes a runtime,
/// mutates a ledger, or allocates a target identity.
#[cfg(any(feature = "local-runtime", test))]
pub fn resolve_successor_chain(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    resolve_successor_chain_with_mode(
        discovery_root,
        source,
        ManagedCreateSuccessorChainMode::ReadOnly,
    )
}

/// A changed launcher cannot replay an immutable successor command. Admit
/// the reserved target under its original policy so ordinary identity-only
/// reconciliation can prove absence and abandon it. Ordinary admission
/// follows the predecessor's writer handoff and refuses a competing writer.
/// This never allocates an edge, spawns a Host or closes the successor slot.
#[cfg(any(feature = "local-runtime", test))]
pub fn prepare_chain_reconciliation(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    resolve_successor_chain_with_mode(
        discovery_root,
        source,
        ManagedCreateSuccessorChainMode::PrepareReconciliation,
    )
}

/// Claims the final create record or source slot for destructive cleanup
/// before exposing a completed target or terminal chain. Pending cleanup and
/// advance serialize on the same create-shard lock.
#[cfg(any(feature = "local-runtime", test))]
pub fn claim_successor_chain_cleanup(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    resolve_successor_chain_with_mode(
        discovery_root,
        source,
        ManagedCreateSuccessorChainMode::ClaimCleanup,
    )
}

#[cfg(any(feature = "local-runtime", test))]
fn resolve_successor_chain_with_mode(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    mode: ManagedCreateSuccessorChainMode,
) -> Result<ManagedCreateSuccessorChainResolution, String> {
    source
        .validate()
        .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
    let mut current = if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
        oldest_successor_ancestor(discovery_root, source)
            .map_err(|error| error.to_string())?
            .0
    } else {
        source.clone()
    };
    let recovered_ancestor = current != *source;
    let mut traversal = ManagedCreateSuccessorTraversal::default();
    let mut identities = Vec::new();
    let mut prior_stop_receipts = Vec::new();
    let mut followed_successor = false;
    let mut expected_successor = None;
    let limit = max_successor_chain_identities();
    loop {
        if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup)
            && identities.len() >= limit
        {
            return Err(format!(
                "hmux_managed_create_successor_capacity: successor chain exceeds {limit} identities"
            ));
        }
        if !traversal.visit(&current) {
            return Err(
                "hmux_managed_create_successor_invalid: successor chain contains an identity cycle"
                    .to_string(),
            );
        }
        identities.push(current.clone());
        let node = inspect_successor_node(discovery_root, &current, expected_successor.as_ref())
            .map_err(|error| error.to_string())?;
        if matches!(mode, ManagedCreateSuccessorChainMode::PrepareReconciliation)
            && let Some(edge) = &expected_successor
            && match &node {
                ManagedCreateSuccessorInspection::NotFound => true,
                ManagedCreateSuccessorInspection::Found { source_record, .. } => matches!(
                    source_record.state,
                    ManagedCreateLedgerRecordState::SuccessorLineagePending
                        // Activation precedes the writer handoff in the same admission.
                        | ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
                ),
            }
        {
            // Admission retakes the shard lock and verifies the durable edge.
            // A retained edge can predate its target record.
            drop(node);
            let policy = edge.policy_digests.as_ref();
            reserve_successor_with_rehost_recipe_and_conversation(
                discovery_root,
                current.workspace_id(),
                current.session_id(),
                current.idempotency_key(),
                successor_canonical_request_digest(edge),
                policy.and_then(|p| p.canonical_rehost_recipe.as_deref()),
                policy.and_then(|p| p.conversation_identity.as_ref()),
            )
            .map_err(|error| error.to_string())?;
            return Ok(ManagedCreateSuccessorChainResolution::Pending {
                chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
            });
        }
        match node {
            ManagedCreateSuccessorInspection::NotFound if followed_successor => {
                let expected = expected_successor.take().ok_or_else(|| {
                    "hmux_managed_create_successor_invalid: unborn target has no predecessor edge"
                        .to_string()
                })?;
                return Ok(ManagedCreateSuccessorChainResolution::UnbornSuccessor {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    expected,
                });
            }
            ManagedCreateSuccessorInspection::NotFound if recovered_ancestor => {
                return Err(
                    "hmux_managed_create_successor_invalid: recovered ancestor has no create record"
                        .to_string(),
                );
            }
            ManagedCreateSuccessorInspection::NotFound => {
                return Ok(ManagedCreateSuccessorChainResolution::NotFound);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Pending,
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Pending {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Retiring(stop_receipt),
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Retiring {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    stop_receipt,
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            } => {
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt: None,
                    },
                );
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Completed(receipt),
                slot,
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    if let ManagedCreateSuccessorSlot::Vacant(reservation) = slot {
                        close_successor_slot(*reservation, &current)
                            .map_err(|error| error.to_string())?;
                    }
                }
                return Ok(ManagedCreateSuccessorChainResolution::Completed {
                    chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                    receipt,
                });
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                ..
            } => {
                if let Some(stop_receipt) = stop_receipt {
                    prior_stop_receipts.push(*stop_receipt);
                }
                let successor = *successor;
                expected_successor = Some(successor.clone());
                current = ManagedCreateReconcileRequest::new(
                    successor.idempotency_key(),
                    successor.session_id(),
                    current.workspace_id(),
                )
                .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
                followed_successor = true;
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if matches!(mode, ManagedCreateSuccessorChainMode::ClaimCleanup) {
                    close_successor_slot(*reservation, &current)
                        .map_err(|error| error.to_string())?;
                }
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt,
                    },
                );
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { stop_receipt },
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => {
                return Ok(
                    ManagedCreateSuccessorChainResolution::TerminalWithoutSuccessor {
                        chain: ManagedCreateSuccessorChain::new(identities, prior_stop_receipts),
                        stop_receipt,
                    },
                );
            }
        }
    }
}

fn record_has_direct_cleanup_fence(record: &ManagedCreateLedgerRecord) -> bool {
    matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) || matches!(
        record
            .authority
            .as_ref()
            .map(|authority| &authority.successor),
        Some(ManagedCreateSuccessorSlotV3::Closed { .. })
    )
}

fn successor_cleanup_is_closed(
    directory: &Path,
    index: usize,
    record_key: &str,
    source: &ManagedCreateReconcileRequest,
) -> Result<bool, ManagedCreateAdmissionError> {
    let (successors, _) = read_successor_topology_snapshot(directory, index)?;
    let Some(record) = successors.records.get(record_key) else {
        return Ok(false);
    };
    validate_successor_record(record, source, record_key, index)?;
    Ok(record.successor.is_none())
}

fn read_successor_topology_snapshot(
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
    static FROZEN_PREDECESSOR_FORWARD_READS: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn note_frozen_predecessor_forward_read() {
    FROZEN_PREDECESSOR_FORWARD_READS.with(|reads| {
        if let Some(current) = reads.get() {
            reads.set(Some(current + 1));
        }
    });
}

fn read_successor_topology_snapshot_with_interleave<F>(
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

fn predecessor_shard_paths(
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

fn read_successor_predecessor_coverage(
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

fn ensure_successor_predecessor_coverage(
    directory: &Path,
) -> Result<CompleteSuccessorPredecessorCoverage, ManagedCreateAdmissionError> {
    ensure_successor_predecessor_coverage_with_interleave(directory, |_| Ok(()))
}

fn ensure_successor_predecessor_coverage_with_interleave<F>(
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

fn ensure_empty_v3_create_shard_fence(directory: &Path) -> Result<PathBuf, String> {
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

fn link_empty_v3_create_shard_fence_at_absent_path(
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

fn replace_with_empty_v3_create_shard_fence(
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
    static INJECT_EMPTY_V3_CREATE_SHARD_HARD_LINK_FAILURE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

fn hard_link_empty_v3_create_shard(source: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if INJECT_EMPTY_V3_CREATE_SHARD_HARD_LINK_FAILURE.with(std::cell::Cell::get) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "injected empty v3 create-shard hard-link failure",
        ));
    }
    fs::hard_link(source, target)
}

fn index_legacy_successor_source_shard(
    directory: &Path,
    source_index: usize,
    locator_entries: &mut Vec<predecessor_locator::Entry>,
) -> Result<(), ManagedCreateAdmissionError> {
    let (successors, _) = read_successor_topology_snapshot(directory, source_index)?;
    for (source_key, record) in &successors.records {
        let source = ManagedCreateReconcileRequest::new(
            &record.source_idempotency_key,
            &record.source_session_id,
            &record.workspace_id,
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        validate_successor_record(record, &source, source_key, source_index)?;
        let Some(successor) = &record.successor else {
            continue;
        };
        let target = ManagedCreateReconcileRequest::new(
            successor.idempotency_key(),
            successor.session_id(),
            source.workspace_id(),
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        let target_key = logical_key(target.workspace_id(), target.session_id());
        locator_entries.push(predecessor_locator::Entry::new(
            &target_key,
            source_index,
            source_key,
        )?);
    }
    Ok(())
}

fn scan_frozen_legacy_predecessor(
    directory: &Path,
    coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateReconcileRequest>, ManagedCreateAdmissionError> {
    let coverage = match coverage {
        CompleteSuccessorPredecessorCoverage::LegacyReverseIndex => return Ok(None),
        CompleteSuccessorPredecessorCoverage::LegacyBitmapRequiresUpgrade => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: predecessor coverage locator upgrade is incomplete"
                    .to_string(),
            ));
        }
        CompleteSuccessorPredecessorCoverage::FrozenForwardLocator { coverage } => coverage,
    };
    let target_key = logical_key(target.workspace_id(), target.session_id());
    match predecessor_locator::lookup(directory, coverage, &target_key)? {
        None => Ok(None),
        Some(predecessor_locator::LocatedAuthority::Conflict) => {
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
        Some(predecessor_locator::LocatedAuthority::Edge {
            source_shard,
            source_record_key,
        }) => read_frozen_predecessor_forward_edge(
            directory,
            source_shard,
            &source_record_key,
            target,
        )
        .map(Some),
    }
}

fn read_frozen_predecessor_forward_edge(
    directory: &Path,
    source_index: usize,
    source_key: &str,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateReconcileRequest, ManagedCreateAdmissionError> {
    if shard_index(source_key).map_err(ManagedCreateAdmissionError::Ledger)? != source_index {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor locator source changed".to_string(),
        ));
    }
    let (successors, _) = read_successor_topology_snapshot(directory, source_index)?;
    let record = successors.records.get(source_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: located forward edge disappeared".to_string(),
        )
    })?;
    let source = ManagedCreateReconcileRequest::new(
        &record.source_idempotency_key,
        &record.source_session_id,
        &record.workspace_id,
    )
    .map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    validate_successor_record(record, &source, source_key, source_index)?;
    let successor = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: located forward edge changed".to_string(),
        )
    })?;
    if record.workspace_id != target.workspace_id() || successor.session_id() != target.session_id()
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor locator target changed".to_string(),
        ));
    }
    if successor.idempotency_key() != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    Ok(source)
}

fn reserve_successor_predecessor_projection(
    directory: &Path,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        source.workspace_id(),
    )
    .map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    let locked = lock_successor_predecessor_shard(directory, &target)?;
    let authority = ManagedCreateSuccessorPredecessorAuthority::Predecessor {
        predecessor: source.clone(),
        edge_fingerprint: successor_edge_fingerprint(source, successor)?,
    };
    if read_successor_predecessor_coverage(directory)?.is_some() {
        if locked.shard.records.contains_key(&locked.target_key) {
            let mut verified = locked.reserve(&target, authority)?;
            verified.payload = None;
            return Ok(verified);
        }
        return Ok(locked.hold());
    }
    locked.reserve(&target, authority)
}

fn lock_successor_predecessor_shard(
    directory: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<LockedSuccessorPredecessorShard, ManagedCreateAdmissionError> {
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path, index) = predecessor_shard_paths(directory, &target_key)?;
    let lock = RecoveryLock::acquire_admission(open_private_lock(&lock_path)?).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: predecessor lock acquisition failed".to_string(),
        )
    })?;
    let shard: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&shard_path)?;
    validate_successor_predecessor_shard(&shard, index)?;
    Ok(LockedSuccessorPredecessorShard {
        directory: directory.to_path_buf(),
        shard_path,
        target_key,
        shard,
        lock,
    })
}

impl LockedSuccessorPredecessorShard {
    fn reserve(
        mut self,
        target: &ManagedCreateReconcileRequest,
        authority: ManagedCreateSuccessorPredecessorAuthority,
    ) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
        let projected = successor_predecessor_record(target, authority);
        let changed =
            merge_successor_predecessor_record(&mut self.shard, &self.target_key, projected)?;
        let payload = changed
            .then(|| serialize_successor_shard(&self.shard))
            .transpose()?;
        Ok(SuccessorPredecessorReservation {
            directory: self.directory,
            shard_path: self.shard_path,
            payload,
            _lock: self.lock,
        })
    }

    fn hold(self) -> SuccessorPredecessorReservation {
        SuccessorPredecessorReservation {
            directory: self.directory,
            shard_path: self.shard_path,
            payload: None,
            _lock: self.lock,
        }
    }
}

fn successor_predecessor_record(
    target: &ManagedCreateReconcileRequest,
    authority: ManagedCreateSuccessorPredecessorAuthority,
) -> ManagedCreateSuccessorPredecessorRecord {
    ManagedCreateSuccessorPredecessorRecord {
        schema_version: SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION,
        workspace_id: target.workspace_id().to_string(),
        target_session_id: target.session_id().to_string(),
        target_idempotency_key: target.idempotency_key().to_string(),
        authority,
        created_unix_ms: unix_time_ms(),
    }
}

fn merge_successor_predecessor_record(
    shard: &mut ManagedCreateSuccessorPredecessorShard,
    target_key: &str,
    projected: ManagedCreateSuccessorPredecessorRecord,
) -> Result<bool, ManagedCreateAdmissionError> {
    let Some(record) = shard.records.get(target_key) else {
        if shard.records.len() >= MAX_SHARD_RECORDS {
            return Err(ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_capacity: predecessor shard reached {MAX_SHARD_RECORDS} logical sessions"
            )));
        }
        shard.records.insert(target_key.to_string(), projected);
        return Ok(true);
    };
    if record.authority == projected.authority {
        return Ok(false);
    }
    let upgrade_root = matches!(
        (&record.authority, &projected.authority),
        (
            ManagedCreateSuccessorPredecessorAuthority::Root {
                create_fingerprint: current_fingerprint,
                legacy_predecessor_absence_proven: false,
            },
            ManagedCreateSuccessorPredecessorAuthority::Root {
                create_fingerprint: projected_fingerprint,
                legacy_predecessor_absence_proven: true,
            },
        ) if current_fingerprint == projected_fingerprint
    );
    let replace_unproven_root = matches!(
        (&record.authority, &projected.authority),
        (
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            },
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. },
        )
    );
    if !upgrade_root && !replace_unproven_root {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    let mut upgraded = record.clone();
    upgraded.authority = projected.authority;
    shard.records.insert(target_key.to_string(), upgraded);
    Ok(true)
}

impl SuccessorPredecessorReservation {
    fn publish(&mut self) -> Result<(), ManagedCreateAdmissionError> {
        if let Some(payload) = self.payload.take() {
            write_bounded_successor_shard(&self.directory, &self.shard_path, payload)?;
        }
        Ok(())
    }
}

fn admit_create_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    create_record: &mut ManagedCreateLedgerRecord,
    create_shard: &ManagedCreateLedgerShard,
    admission: ManagedCreateLineageAdmission,
    record_is_new: bool,
) -> Result<Option<SuccessorPredecessorReservation>, ManagedCreateAdmissionError> {
    if record_is_new && matches!(admission, ManagedCreateLineageAdmission::Root) {
        return prove_root_lineage(discovery_root, predecessor_coverage, target, create_record);
    }
    if let Some(authority) = &create_record.authority {
        match (&authority.lineage, admission) {
            (ManagedCreateLineageAuthorityV3::Root { .. }, ManagedCreateLineageAdmission::Root) => {
                return prove_root_lineage(
                    discovery_root,
                    predecessor_coverage,
                    target,
                    create_record,
                );
            }
            (
                ManagedCreateLineageAuthorityV3::Predecessor { source, .. },
                ManagedCreateLineageAdmission::Successor,
            ) => {
                let source_key = logical_key(source.workspace_id(), source.session_id());
                let source_record = create_shard.records.get(&source_key).ok_or_else(|| {
                    ManagedCreateAdmissionError::Ledger(
                        "hmux_managed_create_successor_invalid: predecessor create authority is absent"
                            .to_string(),
                    )
                })?;
                ensure_successor_predecessor_record_terminal(source_record)?;
                return Ok(None);
            }
            (ManagedCreateLineageAuthorityV3::LegacyV2, _) => {}
            (ManagedCreateLineageAuthorityV3::Root { .. }, _) => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_conflict: Root create authority is already claimed"
                        .to_string(),
                ));
            }
            (ManagedCreateLineageAuthorityV3::Predecessor { .. }, _) => {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
        }
    }
    // A retained v2 Root-pending record is its explicit write-ahead marker.
    // Successor admission can never reinterpret that legacy Root authority.
    if matches!(
        &create_record.state,
        ManagedCreateLedgerRecordState::RootLineagePending
    ) {
        return match admission {
            ManagedCreateLineageAdmission::Root => {
                prove_legacy_root_projection(discovery_root, predecessor_coverage, target).map(Some)
            }
            ManagedCreateLineageAdmission::Successor => Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_conflict: Root create authority is already claimed"
                    .to_string(),
            )),
        };
    }
    match (
        admission,
        predecessor_projection_with_coverage(discovery_root, predecessor_coverage, target)?,
    ) {
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Missing,
        ) => prove_legacy_root_projection(discovery_root, predecessor_coverage, target).map(Some),
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Root,
        ) => Ok(None),
        (
            ManagedCreateLineageAdmission::Root,
            ManagedCreateSuccessorPredecessorProjection::Predecessor(_),
        ) => Err(ManagedCreateAdmissionError::SuccessorLineageConflict),
        (
            ManagedCreateLineageAdmission::Successor,
            ManagedCreateSuccessorPredecessorProjection::Predecessor(source),
        ) => {
            ensure_successor_predecessor_terminal(discovery_root, &source)?;
            Ok(None)
        }
        (
            ManagedCreateLineageAdmission::Successor,
            ManagedCreateSuccessorPredecessorProjection::Root
            | ManagedCreateSuccessorPredecessorProjection::Missing,
        ) => Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: successor create has no predecessor authority"
                .to_string(),
        )),
    }
}

fn prove_root_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    create_record: &mut ManagedCreateLedgerRecord,
) -> Result<Option<SuccessorPredecessorReservation>, ManagedCreateAdmissionError> {
    let Some(ManagedCreateLedgerAuthorityV3 {
        lineage: ManagedCreateLineageAuthorityV3::Root { .. },
        ..
    }) = create_record.authority.as_ref()
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof has no Root create authority"
                .to_string(),
        ));
    };
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(projected) = locked.shard.records.get(&locked.target_key) {
        match &projected.authority {
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
                verify_successor_predecessor_projection(discovery_root, projected, target)?;
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: true,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
                mark_root_lineage_proven(create_record)?;
                return Ok(Some(locked.hold()));
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
            }
        }
    }
    if scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?.is_some() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    mark_root_lineage_proven(create_record)?;
    Ok(Some(locked.hold()))
}

fn prove_legacy_root_projection(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<SuccessorPredecessorReservation, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(projected) = locked.shard.records.get(&locked.target_key) {
        match &projected.authority {
            ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
                verify_successor_predecessor_projection(discovery_root, projected, target)?;
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: true,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
                return Ok(locked.hold());
            }
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            } => {
                verify_successor_root_projection(discovery_root, projected, target)?;
            }
        }
    }
    if scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?.is_some() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    Ok(locked.hold())
}

fn mark_root_lineage_proven(
    create_record: &mut ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    let Some(ManagedCreateLedgerAuthorityV3 {
        lineage:
            ManagedCreateLineageAuthorityV3::Root {
                legacy_predecessor_absence_proven,
            },
        ..
    }) = create_record.authority.as_mut()
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof authority changed".to_string(),
        ));
    };
    *legacy_predecessor_absence_proven = true;
    Ok(())
}

fn ensure_successor_predecessor_terminal(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<(), ManagedCreateAdmissionError> {
    let record = read_lineage_create_record(discovery_root, source)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor create authority is absent"
                .to_string(),
        )
    })?;
    ensure_successor_predecessor_record_terminal(&record)
}

fn ensure_successor_predecessor_record_terminal(
    record: &ManagedCreateLedgerRecord,
) -> Result<(), ManagedCreateAdmissionError> {
    if matches!(
        &record.state,
        ManagedCreateLedgerRecordState::Completed {
            retired: true,
            retiring_stop_receipt: Some(_),
            ..
        } | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { .. }
            | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
    ) {
        Ok(())
    } else {
        Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor source is not terminal".to_string(),
        ))
    }
}

fn predecessor_projection_with_coverage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    if let Some(target_record) = read_lineage_create_record_from_directory(&directory, target)? {
        if let Some(projection) = direct_create_predecessor_projection(
            discovery_root,
            predecessor_coverage,
            target,
            &target_record,
        )? {
            return Ok(projection);
        }
    }
    let target_key = logical_key(target.workspace_id(), target.session_id());
    let (_, shard_path, index) = predecessor_shard_paths(&directory, &target_key)?;
    let shard: ManagedCreateSuccessorPredecessorShard =
        read_successor_state_or_default(&shard_path)?;
    validate_successor_predecessor_shard(&shard, index)?;
    if let Some(record) = shard.records.get(&target_key) {
        validate_successor_predecessor_record(record, target, &target_key, index)?;
        if !matches!(
            record.authority,
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            }
        ) {
            return verify_successor_predecessor_projection(discovery_root, record, target);
        }
    }

    let locked = lock_successor_predecessor_shard(&directory, target)?;
    if let Some(record) = locked.shard.records.get(&locked.target_key) {
        validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
        let unproven_root = matches!(
            &record.authority,
            ManagedCreateSuccessorPredecessorAuthority::Root {
                legacy_predecessor_absence_proven: false,
                ..
            }
        );
        if unproven_root {
            verify_successor_root_projection(discovery_root, record, target)?;
            if let Some(predecessor) =
                scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?
            {
                return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
                    predecessor,
                ));
            }
            return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
        }
        return verify_successor_predecessor_projection(discovery_root, record, target);
    }

    if let Some(predecessor) =
        scan_frozen_legacy_predecessor(&directory, predecessor_coverage, target)?
    {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
            predecessor,
        ));
    }

    let Some(create_record) = read_lineage_create_record(discovery_root, target)? else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Missing);
    };
    if matches!(
        create_record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Missing);
    }
    if create_record.authority.as_ref().is_some_and(|authority| {
        !matches!(authority.lineage, ManagedCreateLineageAuthorityV3::LegacyV2)
    }) {
        drop(locked);
        return direct_create_predecessor_projection(
            discovery_root,
            predecessor_coverage,
            target,
            &create_record,
        )?
        .ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: direct lineage authority disappeared"
                    .to_string(),
            )
        });
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Root)
}

fn direct_create_predecessor_projection(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
    target_record: &ManagedCreateLedgerRecord,
) -> Result<Option<ManagedCreateSuccessorPredecessorProjection>, ManagedCreateAdmissionError> {
    let Some(authority) = &target_record.authority else {
        return Ok(None);
    };
    match &authority.lineage {
        ManagedCreateLineageAuthorityV3::Root {
            legacy_predecessor_absence_proven: true,
        } => {
            if scan_frozen_legacy_predecessor(
                &discovery_root.join(LEDGER_DIRECTORY),
                predecessor_coverage,
                target,
            )?
            .is_some()
            {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            confirm_direct_root_projection(discovery_root, target).map(Some)
        }
        ManagedCreateLineageAuthorityV3::Root {
            legacy_predecessor_absence_proven: false,
        } => recover_unproven_root_lineage(discovery_root, predecessor_coverage, target).map(Some),
        ManagedCreateLineageAuthorityV3::Predecessor {
            source,
            edge_fingerprint,
        } => {
            if scan_frozen_legacy_predecessor(
                &discovery_root.join(LEDGER_DIRECTORY),
                predecessor_coverage,
                target,
            )?
            .is_some_and(|legacy_source| legacy_source != *source)
            {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            let directory = discovery_root.join(LEDGER_DIRECTORY);
            let source_record = read_lineage_create_record_from_directory(&directory, source)?
                .ok_or_else(|| {
                    ManagedCreateAdmissionError::Ledger(
                        "hmux_managed_create_successor_invalid: v3 predecessor source is absent"
                            .to_string(),
                    )
                })?;
            let Some(ManagedCreateLedgerAuthorityV3 {
                successor:
                    ManagedCreateSuccessorSlotV3::Intent {
                        successor,
                        policy_digests,
                    },
                ..
            }) = source_record.authority.as_ref()
            else {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: v3 predecessor has no matching intent"
                        .to_string(),
                ));
            };
            let mut successor = successor.as_ref().clone();
            successor.policy_digests = policy_digests.clone();
            if successor.session_id() != target.session_id()
                || successor.idempotency_key() != target.idempotency_key()
                || successor_edge_fingerprint(source, &successor)? != *edge_fingerprint
            {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: v3 reverse lineage changed".to_string(),
                ));
            }
            ensure_expected_successor_record(&successor, target_record)?;
            confirm_direct_predecessor_projection(discovery_root, target, source, edge_fingerprint)
                .map(Some)
        }
        ManagedCreateLineageAuthorityV3::LegacyV2 => Ok(None),
    }
}

fn confirm_direct_predecessor_projection(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
    source: &ManagedCreateReconcileRequest,
    edge_fingerprint: &str,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    let Some(record) = locked.shard.records.get(&locked.target_key) else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
            source.clone(),
        ));
    };
    let index = shard_index(&locked.target_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
    match &record.authority {
        ManagedCreateSuccessorPredecessorAuthority::Predecessor {
            predecessor,
            edge_fingerprint: projected_fingerprint,
        } => {
            verify_successor_predecessor_projection(discovery_root, record, target)?;
            if predecessor != source || projected_fingerprint != edge_fingerprint {
                return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
            }
            Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
                source.clone(),
            ))
        }
        ManagedCreateSuccessorPredecessorAuthority::Root { .. } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
    }
}

fn confirm_direct_root_projection(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let locked = lock_successor_predecessor_shard(&directory, target)?;
    let Some(record) = locked.shard.records.get(&locked.target_key) else {
        return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
    };
    let index = shard_index(&locked.target_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_successor_predecessor_record(record, target, &locked.target_key, index)?;
    match &record.authority {
        ManagedCreateSuccessorPredecessorAuthority::Predecessor { .. } => {
            verify_successor_predecessor_projection(discovery_root, record, target)?;
            Err(ManagedCreateAdmissionError::SuccessorLineageConflict)
        }
        ManagedCreateSuccessorPredecessorAuthority::Root {
            legacy_predecessor_absence_proven: true,
            ..
        } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Ok(ManagedCreateSuccessorPredecessorProjection::Root)
        }
        ManagedCreateSuccessorPredecessorAuthority::Root {
            legacy_predecessor_absence_proven: false,
            ..
        } => {
            verify_successor_root_projection(discovery_root, record, target)?;
            Ok(ManagedCreateSuccessorPredecessorProjection::Root)
        }
    }
}

fn recover_unproven_root_lineage(
    discovery_root: &Path,
    predecessor_coverage: &CompleteSuccessorPredecessorCoverage,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _create_lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let mut record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: Root proof has no create authority".to_string(),
        )
    })?;
    validate_record(&record, target.workspace_id(), target.session_id())?;
    if record.idempotency_key != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::SuccessorLineageConflict);
    }
    let authority_before = record.authority.clone();
    let mut lineage_lock =
        prove_root_lineage(discovery_root, predecessor_coverage, target, &mut record)?;
    if record.authority != authority_before {
        shard.records.insert(record_key, record);
        write_shard(&directory, &shard_path, &shard)?;
    }
    if let Some(lineage_lock) = lineage_lock.as_mut() {
        lineage_lock.publish()?;
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Root)
}

fn verify_successor_predecessor_projection(
    discovery_root: &Path,
    projected: &ManagedCreateSuccessorPredecessorRecord,
    target: &ManagedCreateReconcileRequest,
) -> Result<ManagedCreateSuccessorPredecessorProjection, ManagedCreateAdmissionError> {
    let ManagedCreateSuccessorPredecessorAuthority::Predecessor {
        predecessor: source,
        edge_fingerprint,
    } = &projected.authority
    else {
        verify_successor_root_projection(discovery_root, projected, target)?;
        return Ok(ManagedCreateSuccessorPredecessorProjection::Root);
    };
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let index = shard_index(&record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    let (successors, _) = read_successor_topology_snapshot(&directory, index)?;
    let Some(record) = successors.records.get(&record_key) else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection has no forward edge"
                .to_string(),
        ));
    };
    validate_successor_record(record, source, &record_key, index)?;
    let successor = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection targets a closure"
                .to_string(),
        )
    })?;
    if successor.session_id() != target.session_id()
        || successor.idempotency_key() != target.idempotency_key()
        || source.workspace_id() != target.workspace_id()
        || edge_fingerprint != &successor_edge_fingerprint(source, successor)?
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection fingerprint mismatch"
                .to_string(),
        ));
    }
    Ok(ManagedCreateSuccessorPredecessorProjection::Predecessor(
        source.clone(),
    ))
}

fn verify_successor_root_projection(
    discovery_root: &Path,
    projected: &ManagedCreateSuccessorPredecessorRecord,
    target: &ManagedCreateReconcileRequest,
) -> Result<(), ManagedCreateAdmissionError> {
    let ManagedCreateSuccessorPredecessorAuthority::Root {
        create_fingerprint, ..
    } = &projected.authority
    else {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection authority changed".to_string(),
        ));
    };
    let record = read_lineage_create_record(discovery_root, target)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection has no create authority"
                .to_string(),
        )
    })?;
    if matches!(
        record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) || create_fingerprint != &managed_create_root_fingerprint(&record)
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: root projection fingerprint mismatch"
                .to_string(),
        ));
    }
    Ok(())
}

fn read_lineage_create_record(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLedgerRecord>, ManagedCreateAdmissionError> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    read_lineage_create_record_from_directory(&directory, target)
}

fn read_lineage_create_record_from_directory(
    directory: &Path,
    target: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLedgerRecord>, ManagedCreateAdmissionError> {
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (_, shard_path) =
        shard_paths(directory, &record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let shard = read_shard_or_default(&shard_path).map_err(ManagedCreateAdmissionError::Ledger)?;
    let index = shard_index(&record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    validate_shard(&shard, index).map_err(ManagedCreateAdmissionError::Ledger)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, target.workspace_id(), target.session_id())
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    if record.idempotency_key != target.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: create lineage identity changed".to_string(),
        ));
    }
    Ok(Some(record.clone()))
}

/// Walks target-keyed lineage while verifying every hop against its immutable
/// forward edge. The one-time coverage receipt binds the exact target-sharded
/// locator trees used to prove a missing retained predecessor before absence
/// is accepted.
fn oldest_successor_ancestor(
    discovery_root: &Path,
    requested: &ManagedCreateReconcileRequest,
) -> Result<(ManagedCreateReconcileRequest, usize), ManagedCreateAdmissionError> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((requested.clone(), 1));
        }
        Err(_) => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            ));
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let predecessor_coverage = ensure_successor_predecessor_coverage(&directory)?;

    let limit = max_successor_chain_identities();
    let mut current = requested.clone();
    let mut visited = BTreeSet::new();
    loop {
        let current_key = (
            current.workspace_id().to_string(),
            current.session_id().to_string(),
            current.idempotency_key().to_string(),
        );
        if !visited.insert(current_key.clone()) {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: successor ancestry contains an identity cycle"
                    .to_string(),
            ));
        }
        if visited.len() > limit {
            return Err(ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_capacity: successor chain exceeds {limit} identities"
            )));
        }
        match predecessor_projection_with_coverage(discovery_root, &predecessor_coverage, &current)?
        {
            ManagedCreateSuccessorPredecessorProjection::Predecessor(predecessor) => {
                current = predecessor;
            }
            ManagedCreateSuccessorPredecessorProjection::Root
            | ManagedCreateSuccessorPredecessorProjection::Missing => {
                return Ok((current, visited.len()));
            }
        }
    }
}

/// Cancels an unlaunched successor. V3 updates its already-reserved target
/// record; retained v2 topology creates the legacy target tombstone.
#[cfg(any(feature = "local-runtime", test))]
pub fn claim_unborn_successor_cleanup(
    discovery_root: &Path,
    target: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
) -> Result<(), String> {
    target
        .validate()
        .map_err(|error| format!("hmux_managed_create_successor_invalid: {error}"))?;
    validate_successor_identity(expected).map_err(|error| error.to_string())?;
    if expected.session_id != target.session_id()
        || expected.idempotency_key != target.idempotency_key()
    {
        return Err(
            "hmux_managed_create_successor_invalid: unborn target changed edge identity"
                .to_string(),
        );
    }
    refuse_legacy_writer(discovery_root).map_err(|error| error.to_string())?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory).map_err(|error| error.to_string())?;
    let record_key = logical_key(target.workspace_id(), target.session_id());
    let (lock_path, shard_path) =
        shard_paths(&directory, &record_key).map_err(|error| error.to_string())?;
    let _target_lock = acquire_shard_lock(&lock_path).map_err(|error| error.to_string())?;
    let mut shard = read_shard_or_default(&shard_path).map_err(|error| error.to_string())?;
    let index = shard_index(&record_key).map_err(|error| error.to_string())?;
    validate_shard(&shard, index).map_err(|error| error.to_string())?;
    if let Some(record) = shard.records.get(&record_key).cloned() {
        validate_record(&record, target.workspace_id(), target.session_id())
            .map_err(|error| error.to_string())?;
        if record.idempotency_key != target.idempotency_key() {
            return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict.to_string());
        }
        ensure_expected_successor_record(expected, &record).map_err(|error| error.to_string())?;
        if matches!(
            record.state,
            ManagedCreateLedgerRecordState::SuccessorLineagePending
        ) {
            let mut closed = record;
            closed.state = ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission;
            shard.records.insert(record_key, closed);
            write_shard(&directory, &shard_path, &shard)?;
        }
        return Ok(());
    }

    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successors =
        read_successor_shard_or_default(&successor_path).map_err(|error| error.to_string())?;
    validate_successor_shard(&successors, index).map_err(|error| error.to_string())?;
    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let successor_digests = read_successor_digest_shard_or_default(&successor_digest_path)
        .map_err(|error| error.to_string())?;
    validate_successor_digest_shard(&successor_digests, &successors, index)
        .map_err(|error| error.to_string())?;
    if let Some(record) = successors.records.get(&record_key) {
        validate_successor_record(record, target, &record_key, index)
            .map_err(|error| error.to_string())?;
        if record.successor.is_some() {
            return Err(
                "hmux_managed_create_successor_invalid: unborn target already has a successor"
                    .to_string(),
            );
        }
    }

    if shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        ));
    }
    let record = ManagedCreateLedgerRecord {
        schema_version: LEDGER_RECORD_SCHEMA_VERSION_V2,
        workspace_id: target.workspace_id().to_string(),
        session_id: target.session_id().to_string(),
        idempotency_key: target.idempotency_key().to_string(),
        request_digest: expected.request_digest.clone(),
        conversation_identity: None,
        conversation_writer_released: false,
        observed_conversation_identity: None,
        observed_conversation_order: None,
        prior_observed_conversations: Vec::new(),
        canonical_rehost_recipe: None,
        created_unix_ms: unix_time_ms(),
        authority: None,
        state: ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission,
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard).map_err(|error| error.to_string())?;
    Ok(())
}

fn preflight_successor_source_ancestry(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
) -> Result<usize, ManagedCreateAdmissionError> {
    // Recovery of an unproven retained Root may write the source create shard.
    // Resolve it before inspect_successor_node returns that shard's lock.
    oldest_successor_ancestor(discovery_root, source).map(|(_, ancestry_len)| ancestry_len)
}

fn prepare_successor_candidate<F>(
    source: &ManagedCreateReconcileRequest,
    source_ancestry_len: usize,
    reservation: &SuccessorSlotReservation,
    allocate: &mut F,
) -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let limit = max_successor_chain_identities();
    if source_ancestry_len >= limit {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_capacity: successor would exceed {limit} identities"
        )));
    }
    if reservation.source_shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let source_index = shard_index(&reservation.record_key)?;
    let mut attempted = BTreeSet::new();
    loop {
        let successor = allocate()?;
        validate_successor_identity(&successor)?;
        if successor.session_id == source.session_id()
            || successor.idempotency_key == source.idempotency_key()
        {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: successor reused the terminal source identity"
                    .to_string(),
            ));
        }
        let candidate = (
            successor.session_id.clone(),
            successor.idempotency_key.clone(),
        );
        if !attempted.insert(candidate) {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_conflict: target create authority is already claimed"
                    .to_string(),
            ));
        }
        let target_key = logical_key(source.workspace_id(), successor.session_id());
        if shard_index(&target_key)? != source_index {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: deterministic target is not in the source create shard"
                    .to_string(),
            ));
        }
        if !reservation.source_shard.records.contains_key(&target_key) {
            return Ok(successor);
        }
    }
}

fn single_successor_allocator<F>(
    allocate: F,
) -> impl FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let mut allocate = Some(allocate);
    move || match allocate.take() {
        Some(allocate) => allocate(),
        None => Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: target create authority is already claimed"
                .to_string(),
        )),
    }
}

/// Durably reserves one immutable successor intent before a caller retires a
/// live source. A forward edge on a non-terminal source is not actionable:
/// source terminal state remains the sole target-launch gate. Exact retries
/// replay an existing edge, including a legacy randomly allocated identity.
pub fn reserve_successor_intent<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_successor_intent_with_conversation(
        discovery_root,
        source,
        None,
        single_successor_allocator(allocate),
    )
}

pub fn reserve_successor_intent_with_conversation<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_successor_intent_with_conversation_and_lock_attempt(
        discovery_root,
        source,
        conversation_identity,
        || {},
        allocate,
    )
}

fn reserve_successor_intent_with_conversation_and_lock_attempt<B, F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    before_conversation_lock: B,
    mut allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    B: FnOnce(),
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    before_conversation_lock();
    let mut conversation_writer_admission = conversation_identity
        .map(|identity| begin_conversation_writer_admission(&directory, identity))
        .transpose()?;
    let released_claim = released_successor_conversation_writer_claim(
        discovery_root,
        conversation_writer_admission.as_ref(),
    )?;
    let mut preflight_ancestry_len = None;
    let (mut reservation, source_ancestry_len) = loop {
        match inspect_successor_node(discovery_root, source, None)? {
            ManagedCreateSuccessorInspection::NotFound => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: intent source is absent".to_string(),
                ));
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            }
            | ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: successor intent slot is closed"
                        .to_string(),
                ));
            }
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                source_record,
                source_lock,
                ..
            } => {
                let _source_lock = source_lock;
                let successor = *successor;
                if let Err(error) = ensure_successor_conversation_writer_available(
                    conversation_writer_admission.as_ref(),
                    released_claim.as_ref(),
                    conversation_identity,
                    &source_record,
                    source,
                    &successor,
                ) {
                    return Ok(ManagedCreateSuccessorLedgerState::ExistingUnavailable {
                        successor,
                        error: Box::new(error),
                    });
                }
                reserve_observed_conversation_for_successor(
                    conversation_writer_admission.as_mut(),
                    conversation_identity,
                    &source_record,
                    &successor,
                )?;
                if !successor_has_direct_lineage(discovery_root, source, &successor)? {
                    let mut predecessor = reserve_successor_predecessor_projection(
                        &discovery_root.join(LEDGER_DIRECTORY),
                        source,
                        &successor,
                    )?;
                    predecessor.publish()?;
                }
                return Ok(ManagedCreateSuccessorLedgerState::Existing(successor));
            }
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if let Some(ancestry_len) = preflight_ancestry_len {
                    break (reservation, ancestry_len);
                }
                drop(reservation);
                preflight_ancestry_len =
                    Some(preflight_successor_source_ancestry(discovery_root, source)?);
            }
        }
    };
    let successor =
        prepare_successor_candidate(source, source_ancestry_len, &reservation, &mut allocate)?;
    ensure_successor_conversation_identity(conversation_identity, &successor)?;
    ensure_successor_conversation_writer_available(
        conversation_writer_admission.as_ref(),
        released_claim.as_ref(),
        conversation_identity,
        &reservation.source_record,
        source,
        &successor,
    )?;
    publish_successor_candidate(&mut reservation, source, &successor, || Ok(()))?;
    reserve_observed_conversation_for_successor(
        conversation_writer_admission.as_mut(),
        conversation_identity,
        &reservation.source_record,
        &successor,
    )?;
    Ok(ManagedCreateSuccessorLedgerState::Created(successor))
}

/// Reserves exactly one immutable successor for a terminal managed-create
/// source. Current records atomically own both directions and target capacity
/// in the source create shard; existing v2 edges replay through their
/// decode-only sibling topology, while a vacant v2 source upgrades to v3.
/// Returning `Pending` or `NotFound` never allocates.
pub fn reserve_terminal_successor<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnOnce() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_terminal_successor_with_conversation(
        discovery_root,
        source,
        None,
        single_successor_allocator(allocate),
    )
}

pub fn reserve_terminal_successor_with_conversation<F>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    allocate: F,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
{
    reserve_terminal_successor_with_conversation_and_interleave(
        discovery_root,
        source,
        conversation_identity,
        allocate,
        || Ok(()),
    )
}

fn reserve_terminal_successor_with_conversation_and_interleave<F, G>(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    conversation_identity: Option<&ProviderConversationIdentitySeed>,
    mut allocate: F,
    after_atomic_publish: G,
) -> Result<ManagedCreateSuccessorLedgerState, ManagedCreateAdmissionError>
where
    F: FnMut() -> Result<ManagedCreateSuccessorIdentity, ManagedCreateAdmissionError>,
    G: FnOnce() -> Result<(), ManagedCreateAdmissionError>,
{
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    let mut conversation_writer_admission = conversation_identity
        .map(|identity| begin_conversation_writer_admission(&directory, identity))
        .transpose()?;
    let released_claim = released_successor_conversation_writer_claim(
        discovery_root,
        conversation_writer_admission.as_ref(),
    )?;
    let mut preflight_ancestry_len = None;
    let (mut reservation, source_ancestry_len) = loop {
        match inspect_successor_node(discovery_root, source, None)? {
            ManagedCreateSuccessorInspection::NotFound => {
                return Ok(ManagedCreateSuccessorLedgerState::NotFound);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::CleanupClosed,
                ..
            } => return Ok(ManagedCreateSuccessorLedgerState::Closed),
            ManagedCreateSuccessorInspection::Found {
                slot: ManagedCreateSuccessorSlot::Closed,
                ..
            } => return Ok(ManagedCreateSuccessorLedgerState::Closed),
            ManagedCreateSuccessorInspection::Found { source, .. } if !source.is_terminal() => {
                return Ok(ManagedCreateSuccessorLedgerState::Pending);
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { .. },
                slot: ManagedCreateSuccessorSlot::Existing(successor),
                source_record,
                source_lock,
            } => {
                let _source_lock = source_lock;
                let successor = *successor;
                if let Err(error) = ensure_successor_conversation_writer_available(
                    conversation_writer_admission.as_ref(),
                    released_claim.as_ref(),
                    conversation_identity,
                    &source_record,
                    source,
                    &successor,
                ) {
                    return Ok(ManagedCreateSuccessorLedgerState::ExistingUnavailable {
                        successor,
                        error: Box::new(error),
                    });
                }
                reserve_observed_conversation_for_successor(
                    conversation_writer_admission.as_mut(),
                    conversation_identity,
                    &source_record,
                    &successor,
                )?;
                if !successor_has_direct_lineage(discovery_root, source, &successor)? {
                    let mut predecessor = reserve_successor_predecessor_projection(
                        &discovery_root.join(LEDGER_DIRECTORY),
                        source,
                        &successor,
                    )?;
                    predecessor.publish()?;
                }
                return Ok(ManagedCreateSuccessorLedgerState::Existing(successor));
            }
            ManagedCreateSuccessorInspection::Found {
                source: ManagedCreateSuccessorSourceState::Terminal { .. },
                slot: ManagedCreateSuccessorSlot::Vacant(reservation),
                ..
            } => {
                if let Some(ancestry_len) = preflight_ancestry_len {
                    break (reservation, ancestry_len);
                }
                drop(reservation);
                preflight_ancestry_len =
                    Some(preflight_successor_source_ancestry(discovery_root, source)?);
            }
            ManagedCreateSuccessorInspection::Found { .. } => {
                return Ok(ManagedCreateSuccessorLedgerState::Pending);
            }
        }
    };
    let successor =
        prepare_successor_candidate(source, source_ancestry_len, &reservation, &mut allocate)?;
    ensure_successor_conversation_identity(conversation_identity, &successor)?;
    ensure_successor_conversation_writer_available(
        conversation_writer_admission.as_ref(),
        released_claim.as_ref(),
        conversation_identity,
        &reservation.source_record,
        source,
        &successor,
    )?;
    publish_successor_candidate(&mut reservation, source, &successor, after_atomic_publish)?;
    reserve_observed_conversation_for_successor(
        conversation_writer_admission.as_mut(),
        conversation_identity,
        &reservation.source_record,
        &successor,
    )?;
    Ok(ManagedCreateSuccessorLedgerState::Created(successor))
}

fn publish_successor_candidate<G>(
    reservation: &mut SuccessorSlotReservation,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
    after_atomic_publish: G,
) -> Result<(), ManagedCreateAdmissionError>
where
    G: FnOnce() -> Result<(), ManagedCreateAdmissionError>,
{
    let source_index =
        shard_index(&reservation.record_key).map_err(ManagedCreateAdmissionError::Ledger)?;
    let target_key = logical_key(
        reservation.source_record.workspace_id.as_str(),
        successor.session_id(),
    );
    if target_key == reservation.record_key || shard_index(&target_key)? != source_index {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: deterministic target is not in the source create shard"
                .to_string(),
        ));
    }
    if reservation.source_shard.records.contains_key(&target_key) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: target create authority is already claimed"
                .to_string(),
        ));
    }
    if reservation.source_shard.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_ledger_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let edge_fingerprint = successor_edge_fingerprint(source, successor)?;
    let policy = successor.policy_digests.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: target policy authority is absent".to_string(),
        )
    })?;
    if policy.rehost_recipe_digest.is_some() != policy.canonical_rehost_recipe.is_some() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: target rehost authority is incomplete"
                .to_string(),
        ));
    }
    let canonical_rehost_recipe = policy.canonical_rehost_recipe.clone();
    let conversation_identity = policy.conversation_identity.clone();
    let source_authority =
        reservation
            .source_record
            .authority
            .get_or_insert(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::LegacyV2,
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            });
    if !matches!(
        source_authority.successor,
        ManagedCreateSuccessorSlotV3::Vacant
    ) {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_conflict: v3 successor slot changed".to_string(),
        ));
    }
    source_authority.successor = ManagedCreateSuccessorSlotV3::Intent {
        successor: Box::new(successor.clone()),
        policy_digests: successor.policy_digests.clone(),
    };
    reservation.source_record.schema_version = LEDGER_RECORD_SCHEMA_VERSION;
    reservation.source_shard.schema_version = LEDGER_SHARD_SCHEMA_VERSION;
    reservation.source_shard.records.insert(
        reservation.record_key.clone(),
        reservation.source_record.clone(),
    );
    reservation.source_shard.records.insert(
        target_key,
        ManagedCreateLedgerRecord {
            schema_version: LEDGER_RECORD_SCHEMA_VERSION,
            workspace_id: source.workspace_id().to_string(),
            session_id: successor.session_id().to_string(),
            idempotency_key: successor.idempotency_key().to_string(),
            request_digest: successor_canonical_request_digest(successor).to_string(),
            conversation_identity,
            conversation_writer_released: false,
            observed_conversation_identity: None,
            observed_conversation_order: None,
            prior_observed_conversations: Vec::new(),
            canonical_rehost_recipe,
            created_unix_ms: unix_time_ms(),
            authority: Some(ManagedCreateLedgerAuthorityV3 {
                lineage: ManagedCreateLineageAuthorityV3::Predecessor {
                    source: source.clone(),
                    edge_fingerprint,
                },
                successor: ManagedCreateSuccessorSlotV3::Vacant,
            }),
            state: ManagedCreateLedgerRecordState::SuccessorLineagePending,
        },
    );
    validate_shard(&reservation.source_shard, source_index)
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    write_shard(
        &reservation.directory,
        &reservation.source_path,
        &reservation.source_shard,
    )
    .map_err(ManagedCreateAdmissionError::Ledger)?;
    after_atomic_publish()?;
    Ok(())
}

/// Publishes the additive split-digest projection for an exact retained v1
/// edge. The v1 edge remains the sole lineage authority and is written first;
/// this operation can therefore safely backfill an interrupted or legacy
/// advance without choosing a new target.
pub fn ensure_successor_digest_projection(
    discovery_root: &Path,
    source: &ManagedCreateReconcileRequest,
    expected: &ManagedCreateSuccessorIdentity,
    canonical_request_digest: &str,
    rehost_recipe_digest: Option<&str>,
) -> Result<(), ManagedCreateAdmissionError> {
    source.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    validate_successor_identity(expected)?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory)?;
    let record_key = logical_key(source.workspace_id(), source.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _source_lock = acquire_shard_lock(&lock_path)?;
    let source_shard = read_shard_or_default(&shard_path)?;
    let index = shard_index(&record_key)?;
    validate_shard(&source_shard, index)?;
    let source_record = source_shard.records.get(&record_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection source disappeared".to_string(),
        )
    })?;
    if source_record.idempotency_key != source.idempotency_key() {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection source identity changed".to_string(),
        ));
    }
    if let Some(ManagedCreateLedgerAuthorityV3 {
        successor:
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            },
        ..
    }) = source_record.authority.as_ref()
    {
        let mut successor = successor.as_ref().clone();
        successor.policy_digests = policy_digests.clone();
        if successor.session_id != expected.session_id
            || successor.idempotency_key != expected.idempotency_key
        {
            return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict);
        }
        successor.ensure_request_policy_digests(
            &expected.request_digest,
            canonical_request_digest,
            rehost_recipe_digest,
        )?;
        return Ok(());
    }

    let successor_path = directory.join(format!("successor_{index:02x}.json"));
    let successors = read_successor_shard_or_default(&successor_path)?;
    validate_successor_shard(&successors, index)?;
    let record = successors.records.get(&record_key).ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection edge disappeared".to_string(),
        )
    })?;
    validate_successor_record(record, source, &record_key, index)?;
    let actual = record.successor.as_ref().ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: projection edge was closed".to_string(),
        )
    })?;
    if actual.session_id != expected.session_id
        || actual.idempotency_key != expected.idempotency_key
        || actual.request_digest != expected.request_digest
    {
        return Err(ManagedCreateAdmissionError::SuccessorRequestDigestConflict);
    }

    let successor_digest_path = directory.join(format!("successor_digest_{index:02x}.json"));
    let mut successor_digests = read_successor_digest_shard_or_default(&successor_digest_path)?;
    validate_successor_digest_shard(&successor_digests, &successors, index)?;
    if let Some(existing) = successor_digests.records.get(&record_key) {
        let actual = attach_successor_policy_digests(actual.clone(), Some(existing));
        actual.ensure_request_policy_digests(
            &expected.request_digest,
            canonical_request_digest,
            rehost_recipe_digest,
        )?;
        return Ok(());
    }
    if successor_digests.records.len() >= MAX_SHARD_RECORDS {
        return Err(ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_capacity: digest shard reached {MAX_SHARD_RECORDS} logical sessions"
        )));
    }
    let projected = ManagedCreateSuccessorIdentity::with_policy_digests(
        &actual.session_id,
        &actual.idempotency_key,
        &actual.request_digest,
        canonical_request_digest,
        rehost_recipe_digest.map(str::to_string),
    )?;
    let digest_record = successor_digest_record(source, &projected)?.ok_or_else(|| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: digest projection was not constructed"
                .to_string(),
        )
    })?;
    successor_digests.records.insert(record_key, digest_record);
    write_successor_shard(&directory, &successor_digest_path, &successor_digests)?;
    Ok(())
}

/// Loads the exact owner-only recovery recipe bound at create admission.
/// `None` means either no logical session exists or it predates recipe storage;
/// rehost callers treat both cases as a typed pre-destructive refusal.
pub fn managed_rehost_recipe(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedRehostSourceRecipe>, String> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let Some(serialized) = record.canonical_rehost_recipe.as_deref() else {
        return Ok(None);
    };
    decode_canonical_rehost_recipe(serialized, workspace_id, session_id).map(Some)
}

/// Loads the immutable create receipt for one live logical generation without
/// reserving or mutating ledger state. Presentation handoff callers use this
/// receipt instead of reconstructing the create idempotency key from a session
/// name or recovery convention.
pub fn completed_create_receipt(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateReceipt>, String> {
    read_completed_generation(discovery_root, workspace_id, session_id, false)
        .map(|evidence| evidence.map(|evidence| evidence.receipt))
}

/// Read an immutable completed create, including one already retiring or
/// retired. This is ancestry evidence, never live or destructive authority.
pub fn historical_create_receipt(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedCreateReceipt>, String> {
    read_completed_generation(discovery_root, workspace_id, session_id, true)
        .map(|evidence| evidence.map(|evidence| evidence.receipt))
}

/// Reads the exact completed source receipt together with the conversation
/// identity persisted by its canonical create admission. This is deliberately
/// not a protocol projection: only Hmux lifecycle brokers consume it.
pub fn completed_generation_evidence(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateCompletedGenerationEvidence>, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let evidence = read_completed_generation(
        discovery_root,
        request.workspace_id(),
        request.session_id(),
        false,
    )?;
    if evidence
        .as_ref()
        .is_some_and(|evidence| evidence.receipt.idempotency_key() != request.idempotency_key())
    {
        return Err(
            "hmux_managed_create_reconcile_authority_unavailable: idempotency identity changed"
                .to_string(),
        );
    }
    Ok(evidence)
}

fn read_completed_generation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    include_retired: bool,
) -> Result<Option<ManagedCreateCompletedGenerationEvidence>, String> {
    refuse_legacy_writer(discovery_root)?;
    let bounded = |value: &str| {
        !value.is_empty() && value.len() <= 4_096 && !value.chars().any(char::is_control)
    };
    if !bounded(workspace_id) || !bounded(session_id) {
        return Err("hmux_managed_create_ledger_invalid: identity is malformed".to_string());
    }
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(
                "hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string(),
            );
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let ManagedCreateLedgerRecordState::Completed {
        receipt,
        retired,
        retiring_stop_receipt,
    } = &record.state
    else {
        return Ok(None);
    };
    if !include_retired && (*retired || retiring_stop_receipt.is_some()) {
        return Ok(None);
    }
    let receipt: ManagedCreateReceipt = serde_json::from_str(receipt).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    receipt
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    if receipt.workspace_id() != workspace_id
        || receipt.session_id() != session_id
        || receipt.idempotency_key() != record.idempotency_key
        || record
            .conversation_identity
            .as_ref()
            .is_some_and(|identity| identity.provider_id() != receipt.provider_id())
    {
        return Err(
            "hmux_managed_create_ledger_conflict: completed create identity changed".to_string(),
        );
    }
    Ok(Some(ManagedCreateCompletedGenerationEvidence {
        receipt,
        observed_conversation: record.observed_conversation_identity.clone(),
        conversation_identity: record.conversation_identity.clone(),
    }))
}

/// Checkpoints the exact provider generation while the Host still owns the
/// Starting lifetime lock. Only the Host process already recorded by the
/// launch-released create intent may publish this evidence.
pub fn checkpoint_starting_generation_exact(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    idempotency_key: &str,
    generation: ManagedStartingGeneration,
) -> Result<(), String> {
    validate_starting_generation(&generation)?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    ensure_private_directory(&directory)?;
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let mut record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: Starting generation has no create intent".to_string()
    })?;
    validate_record(&record, workspace_id, session_id)?;
    if record.idempotency_key != idempotency_key || generation.idempotency_key != idempotency_key {
        return Err(
            "hmux_managed_create_ledger_conflict: Starting generation changed create identity"
                .to_string(),
        );
    }
    let identity = ManagedCreateReconcileRequest::new(idempotency_key, session_id, workspace_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    if record_has_direct_cleanup_fence(&record)
        || successor_cleanup_is_closed(
            &directory,
            shard_index(&record_key)?,
            &record_key,
            &identity,
        )
        .map_err(|error| error.to_string())?
    {
        return Err(
            "hmux_managed_create_retired_exact: cleanup closed this create generation".to_string(),
        );
    }
    record.state = match &record.state {
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } if *host_process == generation.host_process => {
            if starting_generation
                .as_ref()
                .is_some_and(|existing| existing.as_ref() != &generation)
            {
                return Err(
                    "hmux_managed_create_ledger_conflict: Starting generation changed".to_string(),
                );
            }
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: host_process.clone(),
                starting_generation: Some(Box::new(generation)),
            }
        }
        ManagedCreateLedgerRecordState::LaunchReleased { .. } => {
            return Err(
                "hmux_managed_create_ledger_conflict: Starting Host generation changed".to_string(),
            );
        }
        _ => {
            return Err(
                "hmux_managed_create_ledger_invalid: Starting generation is not launch-released"
                    .to_string(),
            );
        }
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard)
}

/// Reads exact Starting generation evidence without reopening or mutating the
/// create intent. Missing evidence is a typed `None`, never inferred from a
/// client request or the process table.
pub fn starting_generation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<ManagedStartingGeneration>, String> {
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, workspace_id, session_id)?;
    let ManagedCreateLedgerRecordState::LaunchReleased {
        starting_generation: Some(generation),
        ..
    } = &record.state
    else {
        return Ok(None);
    };
    validate_starting_generation(generation)?;
    Ok(Some(generation.as_ref().clone()))
}

/// Reads exact launch-release evidence for an identity-only recovery caller.
/// No provider or generation fence is inferred here; those remain manifest
/// facts that the destructive runtime must match before stopping anything.
pub fn launched_generation_evidence(
    discovery_root: &Path,
    request: &ManagedCreateReconcileRequest,
) -> Result<Option<ManagedCreateLaunchedGenerationEvidence>, String> {
    request
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    refuse_legacy_writer(discovery_root)?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
        Ok(_) => ensure_private_directory(&directory)?,
    }
    let record_key = logical_key(request.workspace_id(), request.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    validate_record(record, request.workspace_id(), request.session_id())?;
    if record.idempotency_key != request.idempotency_key() {
        return Err(
            "hmux_managed_create_ledger_conflict: launched generation identity changed".to_string(),
        );
    }
    let ManagedCreateLedgerRecordState::LaunchReleased {
        host_process,
        starting_generation,
    } = &record.state
    else {
        return Ok(None);
    };
    let path = receipt_policy_path(&directory, shard_index(&record_key)?);
    let mut policies = read_release_shard::<ManagedCreateReceiptPolicy>(&path)?;
    let fingerprint = provider_release_launch_fingerprint(record)?;
    Ok(Some(ManagedCreateLaunchedGenerationEvidence {
        host_process: host_process.clone(),
        conversation_identity: record.conversation_identity.clone(),
        starting_generation: starting_generation.as_deref().cloned(),
        receipt_policy: policies
            .records
            .remove(&record_key)
            .filter(|policy| policy.launch_fingerprint == fingerprint),
    }))
}

impl ManagedCreateLedgerReservation {
    /// Resolves replaceable launch colors without changing the immutable
    /// create reservation. A stored rehost source recipe owns its original
    /// presentation seed; ordinary creates use the current request value.
    ///
    /// A recipe that carries no seed does not own one, so it falls through to
    /// the request. Letting `Some(None)` win instead left the session with the
    /// type's default — opaque black — and a TUI that asks for the background
    /// before painting then chose its own dark surface against a themed
    /// terminal (2026-09-01: Codex rendered #1e1e1e under every scheme).
    pub fn resolve_terminal_default_colors(
        &self,
        request_colors: Option<TerminalDefaultColors>,
    ) -> Result<Option<TerminalDefaultColors>, String> {
        self.record
            .canonical_rehost_recipe
            .as_deref()
            .map(|serialized| {
                decode_canonical_rehost_recipe(
                    serialized,
                    &self.record.workspace_id,
                    &self.record.session_id,
                )
                .map(|recipe| recipe.terminal_default_colors())
            })
            .transpose()
            .map(|stored| resolved_launch_colors(stored, request_colors))
    }

    /// Checkpoints absence while discovery maintenance is held, after the
    /// pre-ledger lookup and before any Host child is spawned. Plain legacy
    /// `Prepared` records carry no such proof and remain non-abandonable.
    pub fn checkpoint_pre_spawn_absence(&mut self) -> Result<(), String> {
        match self.record.state {
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed => return Ok(()),
            ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified => {}
            ManagedCreateLedgerRecordState::Prepared => {
                return Err(
                    "hmux_managed_create_recovery_required: an earlier prepared reservation has no durable pre-spawn absence proof"
                        .to_string(),
                );
            }
            _ => {
                return Err(
                    "hmux_managed_create_ledger_invalid: pre-spawn absence checkpoint followed launch"
                        .to_string(),
                );
            }
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed;
        self.publish(next)
    }

    /// Records the exact inert Host child while it is still blocked on stdin.
    pub fn mark_spawn_reserved(&mut self, host_process: ProcessDescriptor) -> Result<(), String> {
        validate_process(&host_process)?;
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: spawn reservation changed twice".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::SpawnReserved { host_process };
        self.publish_forward(next)
    }

    /// Bind just the receipt inputs to the release, without retaining a provider
    /// command, environment or private input for replay.
    pub fn release_request(
        &mut self,
        request: &hmux_runtime_contract::ManagedCreateRequest,
    ) -> Result<(), String> {
        if self.record.request_digest != request_admission::create_request_digest(request)? {
            return Err("managed create release changed the reserved request".into());
        }
        self.release(Some(request))
    }

    pub fn release_with_barrier_proof(&mut self) -> Result<(), String> {
        self.release(None)
    }

    /// Publishes exact barrier capability before crossing the durable boundary
    /// after which the launch packet may be sent. Both projections share the
    /// create-shard lock, so a crash leaves either `SpawnReserved`, which is
    /// inert, or `LaunchReleased` with its matching recovery proof.
    fn release(
        &mut self,
        request: Option<&hmux_runtime_contract::ManagedCreateRequest>,
    ) -> Result<(), String> {
        let ManagedCreateLedgerRecordState::SpawnReserved { host_process } = &self.record.state
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: launch release preceded spawn reservation"
                    .to_string(),
            );
        };
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::LaunchReleased {
            host_process: host_process.clone(),
            starting_generation: None,
        };
        let launch_fingerprint = provider_release_launch_fingerprint(&next)?;
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        let index = shard_index(&self.record_key)?;
        validate_shard(&shard, index)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        if record_has_direct_cleanup_fence(current)
            || successor_cleanup_is_closed(
                &self.directory,
                index,
                &self.record_key,
                &ManagedCreateReconcileRequest::new(
                    current.idempotency_key.clone(),
                    current.session_id.clone(),
                    current.workspace_id.clone(),
                )
                .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?,
            )
            .map_err(|error| error.to_string())?
        {
            return Err(
                "hmux_managed_create_retired_exact: cleanup closed this create generation"
                    .to_string(),
            );
        }
        if current != &self.record {
            return Err(
                "hmux_managed_create_ledger_conflict: record advanced concurrently".to_string(),
            );
        }
        let guard_path = provider_release_guard_path(&self.directory, index);
        let mut guards = read_release_shard(&guard_path)?;
        validate_provider_release_guard_shard(&guards, index)?;
        if guards.records.len() >= MAX_SHARD_RECORDS
            && !guards.records.contains_key(&self.record_key)
        {
            return Err(format!(
                "hmux_managed_provider_release_guard_capacity: shard reached {MAX_SHARD_RECORDS} logical sessions"
            ));
        }
        // Older runtimes rewrite create shards without unknown fields and
        // reject additions to release guards. Keep the receipt inputs in a
        // sibling shard under the same lock, fenced to this exact release.
        if let Some(request) = request {
            let path = receipt_policy_path(&self.directory, index);
            let mut policies = read_release_shard(&path)?;
            policies.records.insert(
                self.record_key.clone(),
                ManagedCreateReceiptPolicy {
                    launch_fingerprint: launch_fingerprint.clone(),
                    provider_id: request.provider_id().to_owned(),
                    permission_mode: request.permission_mode(),
                    required_host_capabilities: request
                        .required_host_capabilities()
                        .map(str::to_owned)
                        .collect(),
                },
            );
            write_release_shard(&self.directory, &path, &policies)?;
        }
        guards.records.insert(
            self.record_key.clone(),
            ManagedProviderReleaseGuardRecord {
                schema_version: PROVIDER_RELEASE_GUARD_SCHEMA_VERSION,
                launch_fingerprint,
            },
        );
        write_release_shard(&self.directory, &guard_path, &guards)?;
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(())
    }

    /// Reopens only an exact attempt whose live broker or shared reconcile
    /// authority proved all launch effects stopped. Recovered callers must not
    /// infer that proof from Host absence alone.
    pub fn reset_after_definite_pre_ready_failure(&mut self) -> Result<(), String> {
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::SpawnReserved { .. }
                | ManagedCreateLedgerRecordState::LaunchReleased { .. }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: no started launch can be reset".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.state = ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified;
        self.publish_forward(next)
    }

    pub fn complete(&mut self, receipt: String) -> Result<String, String> {
        validate_create_receipt(&receipt)?;
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::LaunchReleased { .. }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: completion preceded launch release"
                    .to_string(),
            );
        }
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        validate_shard(&shard, shard_index(&self.record_key)?)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        let current = &with_observation_of(&mut self.record, current)?;
        if current != &self.record {
            match &current.state {
                ManagedCreateLedgerRecordState::Completed {
                    receipt: canonical,
                    retired: false,
                    retiring_stop_receipt: None,
                } => {
                    if !same_record_identity(current, &self.record)
                        || !same_completed_generation(canonical, &receipt)?
                    {
                        return Err(
                            "hmux_managed_create_ledger_conflict: completion changed generation"
                                .to_string(),
                        );
                    }
                    self.record = current.clone();
                    return Ok(canonical.clone());
                }
                ManagedCreateLedgerRecordState::LaunchReleased { .. }
                    if is_exact_host_starting_checkpoint(&self.record, current) => {}
                _ => {
                    return Err(
                        "hmux_managed_create_ledger_conflict: record advanced concurrently"
                            .to_string(),
                    );
                }
            }
        }
        let mut next = current.clone();
        validate_starting_completion(current, &receipt)?;
        next.state = ManagedCreateLedgerRecordState::Completed {
            receipt: receipt.clone(),
            retired: false,
            retiring_stop_receipt: None,
        };
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(receipt)
    }

    /// Publishes a terminal no-create tombstone after the runtime has proved
    /// this exact record never released a live generation, or that its recorded
    /// Host generation and discovery identity are both absent. The CAS rejects
    /// any concurrent launch advancement.
    pub fn abandon_before_completion(&mut self) -> Result<(), String> {
        if !matches!(
            self.record.state,
            ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed
                | ManagedCreateLedgerRecordState::SpawnReserved { .. }
                | ManagedCreateLedgerRecordState::LaunchReleased {
                    starting_generation: None,
                    ..
                }
        ) {
            return Err(
                "hmux_managed_create_ledger_invalid: create generation is not abandonable"
                    .to_string(),
            );
        }
        let mut next = self.record.clone();
        next.conversation_writer_released = next.conversation_identity.is_some();
        next.state = ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion;
        self.publish(next)?;
        forget_released_observation(&self.directory, &self.record);
        Ok(())
    }

    /// Publishes the same terminal tombstone after the runtime retired the
    /// exact checkpointed Starting manifest and proved both recorded process
    /// generations absent. The expected checkpoint keeps this CAS bound to the
    /// evidence that was actually inspected.
    pub fn abandon_starting_before_completion(
        &mut self,
        expected: &ManagedStartingGeneration,
    ) -> Result<(), String> {
        let ManagedCreateLedgerRecordState::LaunchReleased {
            starting_generation: Some(current),
            ..
        } = &self.record.state
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: no Starting generation is abandonable"
                    .to_string(),
            );
        };
        if current.as_ref() != expected {
            return Err(
                "hmux_managed_create_ledger_conflict: Starting generation changed".to_string(),
            );
        }
        let mut next = self.record.clone();
        next.conversation_writer_released = next.conversation_identity.is_some();
        next.state = ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion;
        self.publish(next)?;
        forget_released_observation(&self.directory, &self.record);
        Ok(())
    }

    fn publish(&mut self, next: ManagedCreateLedgerRecord) -> Result<(), String> {
        self.publish_with_cleanup_fence(next, false)
    }

    fn publish_forward(&mut self, next: ManagedCreateLedgerRecord) -> Result<(), String> {
        self.publish_with_cleanup_fence(next, true)
    }

    fn publish_with_cleanup_fence(
        &mut self,
        next: ManagedCreateLedgerRecord,
        refuse_cleanup_closed: bool,
    ) -> Result<(), String> {
        let _lock = acquire_shard_lock(&self.lock_path)?;
        let mut shard = read_shard_or_default(&self.shard_path)?;
        let index = shard_index(&self.record_key)?;
        validate_shard(&shard, index)?;
        let current = shard.records.get(&self.record_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved record disappeared".to_string()
        })?;
        let current = &with_observation_of(&mut self.record, current)?;
        let mut next = next;
        next.observed_conversation_identity = current.observed_conversation_identity.clone();
        next.observed_conversation_order = current.observed_conversation_order;
        next.prior_observed_conversations = current.prior_observed_conversations.clone();
        if current == &next {
            self.record = next;
            return Ok(());
        }
        if refuse_cleanup_closed && record_has_direct_cleanup_fence(current) {
            return Err(
                "hmux_managed_create_retired_exact: cleanup closed this create generation"
                    .to_string(),
            );
        }
        if current != &self.record {
            let cleanup_only_advanced = !refuse_cleanup_closed
                && same_record_identity(current, &self.record)
                && current.state == self.record.state
                && matches!(
                    (
                        current.authority.as_ref(),
                        self.record.authority.as_ref(),
                    ),
                    (
                        Some(ManagedCreateLedgerAuthorityV3 {
                            lineage: current_lineage,
                            successor: ManagedCreateSuccessorSlotV3::Closed { .. },
                        }),
                        Some(ManagedCreateLedgerAuthorityV3 {
                            lineage: reserved_lineage,
                            successor: ManagedCreateSuccessorSlotV3::Vacant,
                        }),
                    ) if current_lineage == reserved_lineage
                );
            if cleanup_only_advanced {
                let mut merged = next;
                merged.authority = current.authority.clone();
                shard
                    .records
                    .insert(self.record_key.clone(), merged.clone());
                write_shard(&self.directory, &self.shard_path, &shard)?;
                self.record = merged;
                return Ok(());
            }
            return Err(
                "hmux_managed_create_ledger_conflict: record advanced concurrently".to_string(),
            );
        }
        if refuse_cleanup_closed {
            let identity = ManagedCreateReconcileRequest::new(
                current.idempotency_key.clone(),
                current.session_id.clone(),
                current.workspace_id.clone(),
            )
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
            if successor_cleanup_is_closed(&self.directory, index, &self.record_key, &identity)
                .map_err(|error| error.to_string())?
            {
                return Err(
                    "hmux_managed_create_retired_exact: cleanup closed this create generation"
                        .to_string(),
                );
            }
        }
        shard.records.insert(self.record_key.clone(), next.clone());
        write_shard(&self.directory, &self.shard_path, &shard)?;
        self.record = next;
        Ok(())
    }
}

fn same_record_identity(
    left: &ManagedCreateLedgerRecord,
    right: &ManagedCreateLedgerRecord,
) -> bool {
    left.schema_version == right.schema_version
        && left.workspace_id == right.workspace_id
        && left.session_id == right.session_id
        && left.idempotency_key == right.idempotency_key
        && left.request_digest == right.request_digest
        && left.conversation_identity == right.conversation_identity
        && left.conversation_writer_released == right.conversation_writer_released
        && left.canonical_rehost_recipe == right.canonical_rehost_recipe
        && left.created_unix_ms == right.created_unix_ms
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManagedProviderReleaseLaunchIdentity<'a> {
    workspace_id: &'a str,
    session_id: &'a str,
    idempotency_key: &'a str,
    request_digest: &'a str,
    conversation_identity: &'a Option<ProviderConversationIdentitySeed>,
    canonical_rehost_recipe: &'a Option<String>,
    created_unix_ms: u64,
    host_process: &'a ProcessDescriptor,
}

/// Fingerprints only the immutable create record identity plus the exact Host
/// generation. Later Starting checkpoints, cleanup projections, and terminal
/// writer release cannot invalidate evidence for this launch.
fn provider_release_launch_fingerprint(
    record: &ManagedCreateLedgerRecord,
) -> Result<String, String> {
    let ManagedCreateLedgerRecordState::LaunchReleased { host_process, .. } = &record.state else {
        return Err(
            "hmux_managed_provider_release_guard_invalid: record is not launch-released"
                .to_string(),
        );
    };
    let identity = ManagedProviderReleaseLaunchIdentity {
        workspace_id: &record.workspace_id,
        session_id: &record.session_id,
        idempotency_key: &record.idempotency_key,
        request_digest: &record.request_digest,
        conversation_identity: &record.conversation_identity,
        canonical_rehost_recipe: &record.canonical_rehost_recipe,
        created_unix_ms: record.created_unix_ms,
        host_process,
    };
    let serialized = serde_json::to_string(&identity).map_err(|_| {
        "hmux_managed_provider_release_guard_failed: launch fingerprint serialization failed"
            .to_string()
    })?;
    Ok(request_fingerprint(&[
        "managed-create-provider-release-guard-v1",
        &serialized,
    ]))
}

fn matching_provider_release_guard(
    directory: &Path,
    record_key: &str,
    record: &ManagedCreateLedgerRecord,
) -> Result<bool, String> {
    let index = shard_index(record_key)?;
    let path = provider_release_guard_path(directory, index);
    if !private_path_exists(&path)? {
        return Ok(false);
    }
    let guards = read_release_shard(&path)?;
    validate_provider_release_guard_shard(&guards, index)?;
    let Some(guard) = guards.records.get(record_key) else {
        return Ok(false);
    };
    Ok(guard.launch_fingerprint == provider_release_launch_fingerprint(record)?)
}

/// The current record as a create that reserved `reserved` compares it. The
/// Host may record or advance its observed conversation while the create still
/// advances its record, and an older runtime that rewrites the shard drops
/// it; neither is a conflict, and the latest observation is kept.
fn with_observation_of(
    reserved: &mut ManagedCreateLedgerRecord,
    current: &ManagedCreateLedgerRecord,
) -> Result<ManagedCreateLedgerRecord, String> {
    let mut current = current.clone();
    if current.observed_conversation_identity.is_some() {
        reserved.observed_conversation_identity = current.observed_conversation_identity.clone();
        reserved.observed_conversation_order = current.observed_conversation_order;
        reserved.prior_observed_conversations = current.prior_observed_conversations.clone();
    } else if reserved.observed_conversation_identity.is_some() {
        current.observed_conversation_identity = reserved.observed_conversation_identity.clone();
        current.observed_conversation_order = reserved.observed_conversation_order;
        current.prior_observed_conversations = reserved.prior_observed_conversations.clone();
    }
    Ok(current)
}

/// The managed Host is the only writer allowed to add this exact checkpoint
/// after the broker released launch. Let the broker consume that additive
/// evidence when it completes the same launch, while every other concurrent
/// state change remains a conflict.
fn is_exact_host_starting_checkpoint(
    broker_record: &ManagedCreateLedgerRecord,
    current: &ManagedCreateLedgerRecord,
) -> bool {
    if !same_record_identity(broker_record, current) {
        return false;
    }
    matches!(
        (&broker_record.state, &current.state),
        (
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: broker_host,
                starting_generation: None,
            },
            ManagedCreateLedgerRecordState::LaunchReleased {
                host_process: current_host,
                starting_generation: Some(generation),
            },
        ) if broker_host == current_host && generation.host_process() == current_host
    )
}

fn validate_starting_completion(
    record: &ManagedCreateLedgerRecord,
    serialized: &str,
) -> Result<(), String> {
    let ManagedCreateLedgerRecordState::LaunchReleased {
        starting_generation: Some(starting),
        ..
    } = &record.state
    else {
        return Ok(());
    };
    let receipt: ManagedCreateReceipt = serde_json::from_str(serialized).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    receipt.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: completed create receipt: {error}")
    })?;
    if receipt.idempotency_key() != record.idempotency_key
        || receipt.workspace_id() != record.workspace_id
        || receipt.session_id() != record.session_id
        || receipt.generation_fence() != Some(starting.generation_fence())
        || starting
            .conversation_identity()
            .is_some_and(|identity| identity.provider_id() != receipt.provider_id())
    {
        return Err(
            "hmux_managed_create_ledger_conflict: completion changed Starting generation"
                .to_string(),
        );
    }
    Ok(())
}

fn same_completed_generation(left: &str, right: &str) -> Result<bool, String> {
    let left: ManagedCreateReceipt = serde_json::from_str(left).map_err(|_| {
        "hmux_managed_create_ledger_invalid: canonical create receipt is malformed".to_string()
    })?;
    let right: ManagedCreateReceipt = serde_json::from_str(right).map_err(|_| {
        "hmux_managed_create_ledger_invalid: competing create receipt is malformed".to_string()
    })?;
    left.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: canonical create receipt: {error}")
    })?;
    right.validate().map_err(|error| {
        format!("hmux_managed_create_ledger_invalid: competing create receipt: {error}")
    })?;
    Ok(left.idempotency_key() == right.idempotency_key()
        && left.session_id() == right.session_id()
        && left.workspace_id() == right.workspace_id()
        && left.provider_id() == right.provider_id()
        && left.permission_mode() == right.permission_mode()
        && left.discovery_root() == right.discovery_root()
        && left.generation_fence() == right.generation_fence())
}

pub fn checkpoint_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
) -> Result<ManagedCreateRetirement, String> {
    update_retirement_exact(discovery_root, receipt, false)
}

pub fn finalize_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
) -> Result<ManagedCreateRetirement, String> {
    update_retirement_exact(discovery_root, receipt, true)
}

fn update_retirement_exact(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<ManagedCreateRetirement, String> {
    let retirement = update_retirement_record(discovery_root, receipt, finalize)?;
    // A retired record no longer writes the conversation its Host observed.
    // Read again without the record's lock, so that the conversation shard
    // is taken first; a retry after a crash forgets it then.
    if finalize
        && let Ok(Some(record)) =
            read_retirement_record(discovery_root, receipt.workspace_id(), receipt.session_id())
    {
        forget_released_observation(&discovery_root.join(LEDGER_DIRECTORY), &record);
    }
    Ok(retirement)
}

fn update_retirement_record(
    discovery_root: &Path,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<ManagedCreateRetirement, String> {
    receipt
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(_) => ensure_private_directory(&directory)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedCreateRetirement::NoLedger);
        }
        Err(_) => {
            return Err("hmux_managed_create_ledger_invalid: directory is unreadable".to_string());
        }
    }
    let record_key = logical_key(receipt.workspace_id(), receipt.session_id());
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(mut record) = shard.records.get(&record_key).cloned() else {
        return Ok(ManagedCreateRetirement::NoLedger);
    };
    validate_record(&record, receipt.workspace_id(), receipt.session_id())?;
    record.state = match &record.state {
        ManagedCreateLedgerRecordState::Completed {
            receipt: create_receipt,
            retired,
            retiring_stop_receipt,
        } => {
            validate_completed_generation(create_receipt, receipt)?;
            if *retired {
                return Ok(ManagedCreateRetirement::Exact);
            }
            validate_retirement_owner(retiring_stop_receipt.as_deref(), receipt, finalize)?;
            ManagedCreateLedgerRecordState::Completed {
                receipt: create_receipt.clone(),
                retired: finalize,
                retiring_stop_receipt: Some(encode_stop_receipt(receipt)?),
            }
        }
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } => {
            validate_uncompleted_generation(
                discovery_root,
                &record,
                host_process,
                starting_generation.as_deref(),
                receipt,
            )?;
            if finalize {
                return Err(
                    "hmux_managed_create_ledger_invalid: retirement was not checkpointed"
                        .to_string(),
                );
            }
            ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion {
                stop_receipt: encode_stop_receipt(receipt)?,
            }
        }
        ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { stop_receipt } => {
            validate_same_stop_generation(stop_receipt, receipt)?;
            if finalize {
                ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion {
                    stop_receipt: stop_receipt.clone(),
                }
            } else {
                record.state.clone()
            }
        }
        ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { stop_receipt } => {
            validate_same_stop_generation(stop_receipt, receipt)?;
            return Ok(ManagedCreateRetirement::Exact);
        }
        ManagedCreateLedgerRecordState::RootLineagePending => {
            return Err(
                "hmux_managed_create_ledger_invalid: Root lineage is not yet admitted".to_string(),
            );
        }
        ManagedCreateLedgerRecordState::SuccessorLineagePending => {
            return Err(
                "hmux_managed_create_ledger_invalid: successor lineage is not yet actionable"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
        | ManagedCreateLedgerRecordState::Prepared
        | ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed => {
            if finalize {
                return Err(
                    "hmux_managed_create_ledger_invalid: retirement was not checkpointed"
                        .to_string(),
                );
            }
            // A current broker reserves `prepared` before checking for an
            // already-running managed generation. When that generation
            // predates the create ledger, the broker deliberately refuses to
            // adopt it and leaves this side-effect-free reservation behind.
            // An exact managed-stop receipt proves the independently fenced
            // predecessor has now exited. Permanently retire the logical ID
            // before allowing the recovery saga to create its fresh target;
            // a concurrent creator still has to CAS this prepared record and
            // therefore cannot release another Host after this checkpoint.
            ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion {
                stop_receipt: encode_stop_receipt(receipt)?,
            }
        }
        ManagedCreateLedgerRecordState::SpawnReserved { .. } => {
            return Err(
                "hmux_managed_create_ledger_invalid: stop does not match a released create generation"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion => {
            return Err(
                "hmux_managed_create_ledger_invalid: abandoned create has no stopped generation"
                    .to_string(),
            );
        }
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => {
            return Err(
                "hmux_managed_create_ledger_invalid: cleanup-closed create has no stopped generation"
                    .to_string(),
            );
        }
    };
    shard.records.insert(record_key, record);
    write_shard(&directory, &shard_path, &shard)?;
    Ok(ManagedCreateRetirement::Exact)
}

fn validate_uncompleted_generation(
    discovery_root: &Path,
    record: &ManagedCreateLedgerRecord,
    host_process: &ProcessDescriptor,
    starting_generation: Option<&ManagedStartingGeneration>,
    stop: &ManagedStopReceipt,
) -> Result<(), String> {
    let root = DiscoveryRoot::open(discovery_root)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let found = root
        .find_manifest_by_session(&record.workspace_id, &record.session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let DiscoveryManifest::Exited(exited) = &found.manifest else {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped uncompleted generation changed"
                .to_string(),
        );
    };
    let common = found.manifest.common();
    let generation = found.manifest.generation();
    if common.session_class != SessionClass::Managed
        || common.claim_linkage.kickoff_action_id.as_deref()
            != Some(record.idempotency_key.as_str())
        || common.host_process.process_id != host_process.process_id
        || common.host_process.start_marker != host_process.start_marker
        || common.lifetime.runner_principal != stop.runner_principal()
        || common.lifetime.runner_instance != stop.runner_instance()
        || common.lifetime.channel_epoch != stop.channel_epoch()
        || generation.host_instance_id != stop.host_instance_id()
        || generation.terminal_epoch.as_deref() != Some(stop.terminal_epoch())
        || starting_generation.is_some_and(|starting| {
            starting.host_process != *host_process
                || starting.provider_process.process_id
                    != exited.tombstone.provider_process.process_id
                || starting.provider_process.start_marker
                    != exited.tombstone.provider_process.start_marker
                || !starting.generation_fence.matches_generation(
                    stop.runner_principal(),
                    stop.runner_instance(),
                    &stop.channel_epoch().to_string(),
                    stop.host_instance_id(),
                    stop.terminal_epoch(),
                )
        })
    {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped uncompleted generation changed"
                .to_string(),
        );
    }
    Ok(())
}

fn validate_completed_generation(
    serialized: &str,
    stop: &ManagedStopReceipt,
) -> Result<(), String> {
    let create: ManagedCreateReceipt = serde_json::from_str(serialized).map_err(|_| {
        "hmux_managed_create_ledger_invalid: completed create receipt is malformed".to_string()
    })?;
    create
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let fence = create.generation_fence().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: completed create receipt has no generation fence"
            .to_string()
    })?;
    if create.workspace_id() != stop.workspace_id()
        || create.session_id() != stop.session_id()
        || !fence.matches_generation(
            stop.runner_principal(),
            stop.runner_instance(),
            &stop.channel_epoch().to_string(),
            stop.host_instance_id(),
            stop.terminal_epoch(),
        )
    {
        return Err(
            "hmux_managed_create_ledger_invalid: stopped generation does not match create receipt"
                .to_string(),
        );
    }
    Ok(())
}

fn validate_retirement_owner(
    serialized: Option<&str>,
    receipt: &ManagedStopReceipt,
    finalize: bool,
) -> Result<(), String> {
    match serialized {
        Some(existing) => validate_same_stop_generation(existing, receipt),
        None if finalize => {
            Err("hmux_managed_create_ledger_invalid: retirement was not checkpointed".to_string())
        }
        None => Ok(()),
    }
}

fn validate_same_stop_generation(
    serialized: &str,
    receipt: &ManagedStopReceipt,
) -> Result<(), String> {
    let existing = decode_persisted_stop_receipt(
        serialized,
        "hmux_managed_create_ledger_invalid: retiring stop receipt is malformed",
    )?;
    let changed = if existing.stop_id() != receipt.stop_id() {
        Some("stop id")
    } else if existing.workspace_id() != receipt.workspace_id() {
        Some("workspace id")
    } else if existing.session_id() != receipt.session_id() {
        Some("session id")
    } else if existing.runner_principal() != receipt.runner_principal() {
        Some("runner principal")
    } else if existing.runner_instance() != receipt.runner_instance() {
        Some("runner instance")
    } else if existing.channel_epoch() != receipt.channel_epoch() {
        Some("channel epoch")
    } else if existing.host_instance_id() != receipt.host_instance_id() {
        Some("Host instance id")
    } else if existing.terminal_epoch() != receipt.terminal_epoch() {
        Some("terminal epoch")
    } else {
        None
    };
    if let Some(changed) = changed {
        return Err(format!(
            "hmux_managed_create_ledger_invalid: another generation owns retirement ({changed} changed)"
        ));
    }
    Ok(())
}

fn encode_stop_receipt(receipt: &ManagedStopReceipt) -> Result<String, String> {
    serde_json::to_string(receipt).map_err(|_| {
        "hmux_managed_create_ledger_failed: stop receipt serialization failed".to_string()
    })
}

fn refuse_legacy_writer(discovery_root: &Path) -> Result<(), String> {
    let legacy = discovery_root.join(LEGACY_LEDGER_DIRECTORY);
    match fs::symlink_metadata(&legacy) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(metadata) if metadata.file_type().is_dir() => {
            let mut entries = fs::read_dir(&legacy).map_err(|_| {
                "hmux_managed_create_ledger_invalid: legacy ledger state is unreadable".to_string()
            })?;
            match entries.next() {
                None => Ok(()),
                Some(Ok(_)) => Err(
                    "hmux_managed_create_ledger_upgrade_required: legacy v1 create ledger contains state and requires explicit reconciliation"
                        .to_string(),
                ),
                Some(Err(_)) => Err(
                    "hmux_managed_create_ledger_invalid: legacy ledger state is unreadable"
                        .to_string(),
                ),
            }
        }
        Ok(_) => Err(
            "hmux_managed_create_ledger_invalid: legacy ledger path is not a directory".to_string(),
        ),
        Err(_) => {
            Err("hmux_managed_create_ledger_invalid: legacy ledger state is unreadable".to_string())
        }
    }
}

fn begin_conversation_writer_admission(
    directory: &Path,
    identity: &ProviderConversationIdentitySeed,
) -> Result<ManagedConversationWriterAdmission, String> {
    let claim_key = conversation_writer_key(identity);
    let index = shard_index(&claim_key)?;
    let paths = ConversationWriterPaths::new(directory, index);
    let lock = acquire_shard_lock(&paths.lock)?;
    let (shard, observed) = read_conversation_writer_shards(&paths, index)?;
    let observed_first = observed_claims_outranking_ordinary(directory, &shard, &observed);
    Ok(ManagedConversationWriterAdmission {
        directory: directory.to_path_buf(),
        shard_path: paths.ordinary,
        claim_key,
        shard,
        observed_path: paths.observed,
        observed,
        observed_first,
        _lock: lock,
    })
}

/// The conversations of one shard whose observed claim outranks the ordinary
/// claim: that owner released it while the observed claim's session still
/// runs. Both files hold a conversation only after a move was cut short, or
/// once an older runtime claimed it where it can't see the observed claim.
/// An unreleased ordinary claim wins, and so does one whose owner this
/// runtime can't read. Read under the shard's lock, before any record lock,
/// the order every admission keeps.
fn observed_claims_outranking_ordinary(
    directory: &Path,
    ordinary: &ManagedConversationWriterShard,
    observed: &ManagedConversationWriterShard,
) -> BTreeSet<String> {
    let Some(discovery_root) = directory.parent() else {
        return BTreeSet::new();
    };
    let released = |claim: &ManagedConversationWriterClaim| {
        conversation_writer_owner_is_released(discovery_root, directory, claim)
    };
    observed
        .claims
        .iter()
        .filter(|(key, observed_claim)| {
            ordinary.claims.get(*key).is_some_and(|ordinary_claim| {
                matches!(released(ordinary_claim), Ok(true))
                    && matches!(released(observed_claim), Ok(false))
            })
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// The claim of each conversation in one shard, ordered as
/// [`ManagedConversationWriterAdmission::claim`] orders them.
fn conversation_writer_claims<'a>(
    ordinary: &'a ManagedConversationWriterShard,
    observed: &'a ManagedConversationWriterShard,
    observed_first: &'a BTreeSet<String>,
) -> impl Iterator<Item = &'a ManagedConversationWriterClaim> {
    ordinary
        .claims
        .iter()
        .filter(|(key, _)| !observed_first.contains(*key))
        .chain(observed.claims.iter().filter(|(key, _)| {
            observed_first.contains(*key) || !ordinary.claims.contains_key(*key)
        }))
        .map(|(_, claim)| claim)
}

/// The files of one conversation writer shard. Both are read and written
/// only under `lock`.
struct ConversationWriterPaths {
    lock: PathBuf,
    ordinary: PathBuf,
    observed: PathBuf,
}

impl ConversationWriterPaths {
    fn new(directory: &Path, index: usize) -> Self {
        Self {
            lock: directory.join(format!("{CONVERSATION_WRITER_FILE}_{index:02x}.lock")),
            ordinary: directory.join(format!("{CONVERSATION_WRITER_FILE}_{index:02x}.json")),
            observed: directory.join(format!(
                "{OBSERVED_CONVERSATION_WRITER_FILE}_{index:02x}.json"
            )),
        }
    }
}

/// Both files of one shard, validated, under its lock. An observed claim
/// never continues another conversation.
fn read_conversation_writer_shards(
    paths: &ConversationWriterPaths,
    index: usize,
) -> Result<
    (
        ManagedConversationWriterShard,
        ManagedConversationWriterShard,
    ),
    String,
> {
    let shard = read_conversation_writer_shard_or_default(&paths.ordinary)?;
    validate_conversation_writer_shard(&shard, index)?;
    let mut observed = read_conversation_writer_shard_or_default(&paths.observed)?;
    validate_conversation_writer_shard(&observed, index)?;
    for claim in observed.claims.values_mut() {
        if claim.continued_from.is_some() {
            return Err(
                "hmux_managed_conversation_writer_invalid: an observed claim continues another"
                    .to_string(),
            );
        }
        claim.observed = true;
    }
    Ok((shard, observed))
}

impl ManagedConversationWriterAdmission {
    /// The conversation's claim. An ordinary claim wins over an observed one,
    /// as every runtime reads it, unless its owner released it while the
    /// observed claim's session still runs: that session still writes the
    /// conversation, so a new create of it is refused.
    fn claim(&self) -> Option<&ManagedConversationWriterClaim> {
        let observed = self.observed.claims.get(&self.claim_key);
        if self.observed_first.contains(&self.claim_key) {
            return observed;
        }
        self.shard.claims.get(&self.claim_key).or(observed)
    }

    fn commit(
        &mut self,
        identity: &ProviderConversationIdentitySeed,
        owner: ManagedConversationWriterOwner,
    ) -> Result<(), String> {
        // The owner admitting itself again leaves its claim, and a handoff it
        // prepared, as they are.
        if self.claim().is_some_and(|claim| claim.owner == owner) {
            return Ok(());
        }
        let claim = ManagedConversationWriterClaim {
            schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
            conversation_identity: identity.clone(),
            owner,
            continued_from: None,
            handoff: None,
            observed: false,
        };
        self.write_claim(claim)
    }

    /// Write the conversation's claim into the file its kind belongs in. The
    /// new claim is written first, and only then is the other file's claim
    /// of the same conversation removed: an ordinary claim replaces an
    /// observed one when a create that names the conversation takes it, and
    /// an observed claim replaces an ordinary one only once that owner has
    /// released it with no successor. A crash between leaves both, which
    /// reads as the observed claim while its session runs, and as the
    /// ordinary one once it stops. Every write also drops observed claims
    /// that an ordinary one in this shard outranks.
    fn write_claim(&mut self, claim: ManagedConversationWriterClaim) -> Result<(), String> {
        if self.claim() == Some(&claim) {
            return Ok(());
        }
        let key = self.claim_key.clone();
        if claim.observed {
            insert_conversation_writer_claim(&mut self.observed, &key, claim)?;
            self.drop_outranked_observations(Some(&key));
            write_conversation_writer_shard(&self.directory, &self.observed_path, &self.observed)?;
            if self.shard.claims.remove(&key).is_some() {
                write_conversation_writer_shard(&self.directory, &self.shard_path, &self.shard)?;
            }
        } else {
            insert_conversation_writer_claim(&mut self.shard, &key, claim)?;
            write_conversation_writer_shard(&self.directory, &self.shard_path, &self.shard)?;
            self.observed_first.remove(&key);
            if self.drop_outranked_observations(None) {
                write_conversation_writer_shard(
                    &self.directory,
                    &self.observed_path,
                    &self.observed,
                )?;
            }
        }
        Ok(())
    }

    /// Drop observed claims of conversations the ordinary file also claims
    /// and outranks, except `keep`. Whether any went.
    fn drop_outranked_observations(&mut self, keep: Option<&String>) -> bool {
        let before = self.observed.claims.len();
        let ordinary = &self.shard.claims;
        let observed_first = &self.observed_first;
        self.observed.claims.retain(|key, _| {
            Some(key) == keep || !ordinary.contains_key(key) || observed_first.contains(key)
        });
        self.observed.claims.len() != before
    }

    /// Drop this shard's observed claims whose owners retired or abandoned
    /// their records, or no longer own them, and that reserve nothing for a
    /// successor. A claim whose owner hands the conversation to a switch's
    /// target, or names a successor that takes it, stays until that successor
    /// takes it or closes, as an ordinary released claim does. Takes each
    /// owner's record locks after this shard's, the order every admission
    /// keeps.
    fn prune_released_observations(&mut self) -> Result<(), String> {
        let directory = &self.directory;
        let before = self.observed.claims.len();
        self.observed.claims.retain(|_, claim| {
            !observed_owner_is_gone(directory, claim)
                || !matches!(
                    conversation_writer_successor_owner(directory, claim),
                    Ok(None)
                )
        });
        if self.observed.claims.len() == before {
            return Ok(());
        }
        write_conversation_writer_shard(&self.directory, &self.observed_path, &self.observed)
    }
}

fn insert_conversation_writer_claim(
    shard: &mut ManagedConversationWriterShard,
    key: &str,
    claim: ManagedConversationWriterClaim,
) -> Result<(), String> {
    if !shard.claims.contains_key(key) && shard.claims.len() >= MAX_SHARD_RECORDS {
        return Err(format!(
            "hmux_managed_conversation_writer_capacity: shard reached {MAX_SHARD_RECORDS} exact conversations"
        ));
    }
    shard.claims.insert(key.to_string(), claim);
    Ok(())
}

/// Whether an observed claim's owner no longer writes its conversation: its
/// record retired or abandoned, or is no longer the claim's owner. A record
/// this runtime can't read keeps the claim.
fn observed_owner_is_gone(directory: &Path, claim: &ManagedConversationWriterClaim) -> bool {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let record = (|| -> Result<Option<ManagedCreateLedgerRecord>, String> {
        let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
        if !private_path_exists(&shard_path)? {
            return Ok(None);
        }
        let _lock = acquire_shard_lock(&lock_path)?;
        let mut shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, shard_index(&record_key)?)?;
        Ok(shard.records.remove(&record_key))
    })();
    match record {
        Ok(None) => true,
        Ok(Some(record)) => {
            record.idempotency_key != claim.owner.idempotency_key
                || record.request_digest != claim.owner.request_digest
                || !claim.owner_record_names_conversation(&record)
                || conversation_writer_is_released(&record)
        }
        Err(_) => false,
    }
}

/// Drop the observed claim of `record`, which retired or abandoned, from the
/// shard of the conversation its Host observed first, unless it reserves
/// that conversation for a successor. The caller holds no
/// ledger lock: this takes the conversation shard's and then the record's.
/// It is best effort, as the record's own transition is already durable: a
/// claim it leaves (a crash, a shard this runtime can't read, or a record an
/// older runtime rewrote without its observation) goes with the next
/// observed claim written in its shard.
fn forget_released_observation(directory: &Path, record: &ManagedCreateLedgerRecord) {
    let Some(observed) = record.observed_conversation_identity.as_ref() else {
        return;
    };
    if record.conversation_identity.is_some() || !conversation_writer_is_released(record) {
        return;
    }
    forget_superseded_observation(directory, observed);
}

/// Drop any released or superseded observed claims from `observed`'s writer
/// shard. Caller holds no ledger lock, so lock order stays conversation shard
/// first, then record shard.
fn forget_superseded_observation(directory: &Path, observed: &ProviderConversationIdentitySeed) {
    if let Ok(mut admission) = begin_conversation_writer_admission(directory, observed) {
        let _ = admission.prune_released_observations();
    }
}

/// A source whose create named no conversation reserves the one its Host
/// observed for the successor it now names, as an ordinary claim does. Its
/// own claim went when it retired or abandoned, so with no claim left it
/// writes it again, under the conversation shard lock the successor's
/// reservation holds. The successor's own claim replaces it.
///
/// Only a successor not yet admitted needs it. Once the successor was
/// admitted it held the conversation itself, under this lock, so no claim
/// left means it let the conversation go, and a replayed Resume must not
/// reserve it again.
fn reserve_observed_conversation_for_successor(
    admission: Option<&mut ManagedConversationWriterAdmission>,
    identity: Option<&ProviderConversationIdentitySeed>,
    source_record: &ManagedCreateLedgerRecord,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), String> {
    let (Some(admission), Some(identity)) = (admission, identity) else {
        return Ok(());
    };
    if admission.claim().is_some()
        || source_record.conversation_identity.is_some()
        || source_record.observed_conversation_identity.as_ref() != Some(identity)
    {
        return Ok(());
    }
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        &source_record.workspace_id,
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let awaits_admission = read_lineage_create_record_from_directory(&admission.directory, &target)
        .map_err(|error| error.to_string())?
        .is_some_and(|record| {
            matches!(
                record.state,
                ManagedCreateLedgerRecordState::SuccessorLineagePending
            )
        });
    if !awaits_admission {
        return Ok(());
    }
    admission.write_claim(ManagedConversationWriterClaim {
        schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
        conversation_identity: identity.clone(),
        owner: ManagedConversationWriterOwner {
            workspace_id: source_record.workspace_id.clone(),
            session_id: source_record.session_id.clone(),
            idempotency_key: source_record.idempotency_key.clone(),
            request_digest: source_record.request_digest.clone(),
        },
        continued_from: None,
        handoff: None,
        observed: true,
    })
}

fn ensure_successor_conversation_identity(
    expected_identity: Option<&ProviderConversationIdentitySeed>,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), ManagedCreateAdmissionError> {
    let successor_identity = successor
        .policy_digests
        .as_ref()
        .and_then(|policy| policy.conversation_identity.as_ref());
    if successor_identity != expected_identity {
        return Err(ManagedCreateAdmissionError::CanonicalConversationIdentityConflict);
    }
    Ok(())
}

struct ReleasedSuccessorConversationClaim {
    successor_owner: Option<ManagedConversationWriterOwner>,
}

fn released_successor_conversation_writer_claim(
    discovery_root: &Path,
    admission: Option<&ManagedConversationWriterAdmission>,
) -> Result<Option<ReleasedSuccessorConversationClaim>, ManagedCreateAdmissionError> {
    let Some(admission) = admission else {
        return Ok(None);
    };
    let Some(claim) = admission.claim() else {
        return Ok(None);
    };
    if !conversation_writer_owner_is_released(discovery_root, &admission.directory, claim)? {
        return Ok(None);
    }
    Ok(Some(ReleasedSuccessorConversationClaim {
        successor_owner: conversation_writer_successor_owner(&admission.directory, claim)?,
    }))
}

fn ensure_successor_conversation_writer_available(
    admission: Option<&ManagedConversationWriterAdmission>,
    released_claim: Option<&ReleasedSuccessorConversationClaim>,
    expected_identity: Option<&ProviderConversationIdentitySeed>,
    source_record: &ManagedCreateLedgerRecord,
    source: &ManagedCreateReconcileRequest,
    successor: &ManagedCreateSuccessorIdentity,
) -> Result<(), ManagedCreateAdmissionError> {
    let (Some(admission), Some(_)) = (admission, expected_identity) else {
        return Ok(());
    };
    let Some(claim) = admission.claim() else {
        return Ok(());
    };
    let source_owner = ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: source.session_id().to_string(),
        idempotency_key: source.idempotency_key().to_string(),
        request_digest: source_record.request_digest.clone(),
    };
    let target_owner = ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: successor.session_id().to_string(),
        idempotency_key: successor.idempotency_key().to_string(),
        request_digest: successor_canonical_request_digest(successor).to_string(),
    };
    if let Some(handoff) = &claim.handoff
        && handoff.target != target_owner
    {
        return Err(handoff.refusal(claim, released_claim.is_some()));
    }
    if (claim.owner == source_owner && claim.owner_record_names_conversation(source_record))
        || claim.owner == target_owner
    {
        return Ok(());
    }
    if released_claim.is_some_and(|released| {
        released
            .successor_owner
            .as_ref()
            .is_none_or(|owner| owner == &target_owner)
    }) {
        return Ok(());
    }
    Err(ManagedCreateAdmissionError::ConversationWriterConflict {
        provider_id: claim.conversation_identity.provider_id().to_string(),
        owner_workspace_id: claim.owner.workspace_id.clone(),
        owner_session_id: claim.owner.session_id.clone(),
    })
}

/// The caller keeps the exact conversation shard locked through the target
/// session's Prepared publish and the final claim update.
fn ensure_conversation_writer_available(
    discovery_root: &Path,
    directory: &Path,
    admission: &ManagedConversationWriterAdmission,
    candidate: &ManagedConversationWriterOwner,
) -> Result<(), ManagedCreateAdmissionError> {
    let Some(claim) = admission.claim() else {
        return Ok(());
    };
    if claim.owner == *candidate {
        return Ok(());
    }
    if let Some(handoff) = &claim.handoff
        && handoff.target != *candidate
    {
        let stopped = conversation_writer_owner_is_released(discovery_root, directory, claim)?;
        return Err(handoff.refusal(claim, stopped));
    }
    if claim.owner.workspace_id == candidate.workspace_id
        && claim.owner.session_id == candidate.session_id
    {
        if claim.owner.idempotency_key == candidate.idempotency_key
            && conversation_writer_claim_matches_owner_record(directory, claim)?
        {
            // The immutable logical owner is intact. Its canonical request
            // digest is classified by the create ledger below; the claim is
            // not rewritten on this path.
            return Ok(());
        }
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_conversation_writer_invalid: claim owner changed".to_string(),
        ));
    }
    if conversation_writer_owner_is_released(discovery_root, directory, claim)? {
        if let Some(successor_owner) = conversation_writer_successor_owner(directory, claim)? {
            if *candidate == successor_owner {
                return Ok(());
            }
            return Err(ManagedCreateAdmissionError::ConversationWriterConflict {
                provider_id: claim.conversation_identity.provider_id().to_string(),
                owner_workspace_id: successor_owner.workspace_id,
                owner_session_id: successor_owner.session_id,
            });
        }
        return Ok(());
    }
    Err(ManagedCreateAdmissionError::ConversationWriterConflict {
        provider_id: claim.conversation_identity.provider_id().to_string(),
        owner_workspace_id: claim.owner.workspace_id.clone(),
        owner_session_id: claim.owner.session_id.clone(),
    })
}

fn conversation_writer_successor_owner(
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<Option<ManagedConversationWriterOwner>, String> {
    if let Some(handoff) = &claim.handoff {
        return Ok(Some(handoff.target.clone()));
    }
    let source = ManagedCreateReconcileRequest::new(
        &claim.owner.idempotency_key,
        &claim.owner.session_id,
        &claim.owner.workspace_id,
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(record) = read_lineage_create_record_from_directory(directory, &source)
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(ManagedCreateLedgerAuthorityV3 {
        successor:
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            },
        ..
    }) = record.authority.as_ref()
    else {
        return Ok(None);
    };
    let mut successor = successor.as_ref().clone();
    successor.policy_digests = policy_digests.clone();
    let target = ManagedCreateReconcileRequest::new(
        successor.idempotency_key(),
        successor.session_id(),
        source.workspace_id(),
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let target_record = read_lineage_create_record_from_directory(directory, &target)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: reserved conversation successor is absent"
                .to_string()
        })?;
    if matches!(
        target_record.state,
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission
    ) {
        return Ok(None);
    }
    if target_record.conversation_identity.as_ref() != Some(&claim.conversation_identity) {
        return Ok(None);
    }
    Ok(Some(ManagedConversationWriterOwner {
        workspace_id: source.workspace_id().to_string(),
        session_id: successor.session_id().to_string(),
        idempotency_key: successor.idempotency_key().to_string(),
        request_digest: successor_canonical_request_digest(&successor).to_string(),
    }))
}

fn conversation_writer_claim_matches_owner_record(
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<bool, String> {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(false);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(false);
    };
    Ok(record.workspace_id == claim.owner.workspace_id
        && record.session_id == claim.owner.session_id
        && record.idempotency_key == claim.owner.idempotency_key
        && record.request_digest == claim.owner.request_digest
        && claim.owner_record_names_conversation(record))
}

fn conversation_writer_owner_is_released(
    discovery_root: &Path,
    directory: &Path,
    claim: &ManagedConversationWriterClaim,
) -> Result<bool, String> {
    let record_key = logical_key(&claim.owner.workspace_id, &claim.owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer owner shard is absent"
                .to_string(),
        );
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let record = shard.records.get(&record_key).cloned().ok_or_else(|| {
        "hmux_managed_create_ledger_invalid: conversation writer owner is absent".to_string()
    })?;
    if record.workspace_id != claim.owner.workspace_id
        || record.session_id != claim.owner.session_id
        || record.idempotency_key != claim.owner.idempotency_key
        || record.request_digest != claim.owner.request_digest
    {
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer owner changed".to_string(),
        );
    }
    if !claim.owner_record_names_conversation(&record) {
        if claim.observed && record.conversation_identity.is_none() {
            // The fresh session moved on to another observed conversation;
            // this superseded claim is released even if a crash left it before
            // pruning.
            return Ok(true);
        }
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer owner changed".to_string(),
        );
    }
    if conversation_writer_is_released(&record) {
        return Ok(true);
    }
    if !completed_conversation_writer_has_exited(discovery_root, &record)? {
        return Ok(false);
    }
    // Every shipped reader refuses the release flag on a record whose create
    // named no conversation. An observed claim is released by the same exit
    // proof each time, until retirement retires the record with its tombstone.
    if record.conversation_identity.is_none() {
        return Ok(true);
    }
    let mut released = record;
    released.conversation_writer_released = true;
    shard.records.insert(record_key, released);
    write_shard(directory, &shard_path, &shard)?;
    Ok(true)
}

/// Persist the terminal writer fact immediately after the managed Host
/// publishes its exact Exited generation. A later admission repeats the same
/// proof, while GC protects the tombstone until this checkpoint succeeds.
pub fn release_exited_conversation_writer(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<bool, String> {
    SessionLookupKey::new(workspace_id, session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(false);
    };
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(false);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key).cloned() else {
        return Ok(false);
    };
    if record.workspace_id != workspace_id || record.session_id != session_id {
        return Err(
            "hmux_managed_create_ledger_invalid: exited writer identity changed".to_string(),
        );
    }
    if record.conversation_identity.is_none() || conversation_writer_is_released(&record) {
        return Ok(false);
    }
    if !completed_conversation_writer_has_exited(discovery_root, &record)? {
        return Ok(false);
    }
    let mut released = record;
    released.conversation_writer_released = true;
    shard.records.insert(record_key, released);
    write_shard(&directory, &shard_path, &shard)?;
    Ok(true)
}

/// The live generation, other than `own`, that holds this exact
/// conversation's writer claim. A caller that retires its own generation
/// before it starts a replacement asks this first, so a conflict held by
/// another generation stops nothing. Only the exit checkpoint every admission
/// repeats is written.
pub fn conversation_writer_holder(
    discovery_root: &Path,
    identity: &ProviderConversationIdentitySeed,
    own: &[&ManagedCreateReconcileRequest],
) -> Result<Option<ManagedCreateReconcileRequest>, String> {
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let admission = begin_conversation_writer_admission(&directory, identity)?;
    let Some(claim) = admission.claim() else {
        return Ok(None);
    };
    let is_own = |owner: &ManagedConversationWriterOwner| {
        own.iter().any(|request| {
            request.workspace_id() == owner.workspace_id
                && request.session_id() == owner.session_id
                && request.idempotency_key() == owner.idempotency_key
        })
    };
    if is_own(&claim.owner) {
        return Ok(None);
    }
    let holder = if conversation_writer_owner_is_released(discovery_root, &directory, claim)? {
        conversation_writer_successor_owner(&directory, claim)?
    } else {
        Some(claim.owner.clone())
    };
    holder
        .filter(|owner| !is_own(owner))
        .map(|owner| {
            ManagedCreateReconcileRequest::new(
                owner.idempotency_key,
                owner.session_id,
                owner.workspace_id,
            )
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))
        })
        .transpose()
}

/// The session that wrote this exact conversation after `source` did: the
/// claim's owner, or once that owner exited, the one create it hands the
/// conversation to or continues it into, when that is not `source`. Unlike
/// [`conversation_writer_holder`], an owner that exited without a successor
/// still counts: no session wrote the conversation after it.
///
/// Only a source that claimed this conversation is ordered by the claim: its
/// create named it, or its create named none and its Host observed this one
/// first. For any other source, and when nobody ever claimed the
/// conversation, the answer is `None`. So is it for a source whose record an
/// older runtime rewrote without its observation.
pub fn conversation_writer_after(
    discovery_root: &Path,
    identity: &ProviderConversationIdentitySeed,
    source_workspace_id: &str,
    source_session_id: &str,
) -> Result<Option<ManagedCreateReconcileRequest>, String> {
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(None);
    };
    let source_key = logical_key(source_workspace_id, source_session_id);
    let (lock_path, shard_path) = shard_paths(&directory, &source_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let source_claimed_it = {
        let _lock = acquire_shard_lock(&lock_path)?;
        let shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, shard_index(&source_key)?)?;
        shard
            .records
            .get(&source_key)
            .is_some_and(|record| record.claimed_or_observed(identity))
    };
    if !source_claimed_it {
        return Ok(None);
    }
    let Some(writer) = last_conversation_writer(discovery_root, &directory, identity)? else {
        return Ok(None);
    };
    if writer.workspace_id == source_workspace_id && writer.session_id == source_session_id {
        return Ok(None);
    }
    ManagedCreateReconcileRequest::new(
        writer.idempotency_key,
        writer.session_id,
        writer.workspace_id,
    )
    .map(Some)
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))
}

/// The session that wrote `identity` last, also once it exited.
fn last_conversation_writer(
    discovery_root: &Path,
    directory: &Path,
    identity: &ProviderConversationIdentitySeed,
) -> Result<Option<ManagedConversationWriterOwner>, String> {
    let admission = begin_conversation_writer_admission(directory, identity)?;
    let Some(claim) = admission.claim() else {
        // When a fresh session took over `identity` and later stopped (or
        // switched away), its live observed claim was pruned to keep the
        // observed file bounded. Create records retain the observation and
        // its monotonic order so older records stay ordered against it (#3427).
        return latest_observed_conversation_writer(directory, identity);
    };
    let successor = if conversation_writer_owner_is_released(discovery_root, directory, claim)? {
        conversation_writer_successor_owner(directory, claim)?
    } else {
        None
    };
    Ok(Some(successor.unwrap_or_else(|| claim.owner.clone())))
}

/// The most recent fresh session whose create record observed `identity`.
/// Called under `identity`'s conversation shard lock when no live or ordinary
/// claim remains in the shard; scans existing create shards one lock at a time,
/// preserving the ledger's conversation-first lock order.
fn latest_observed_conversation_writer(
    directory: &Path,
    identity: &ProviderConversationIdentitySeed,
) -> Result<Option<ManagedConversationWriterOwner>, String> {
    let mut latest: Option<(u64, u64, ManagedConversationWriterOwner)> = None;
    for index in 0..LEDGER_SHARDS {
        let lock_path = directory.join(format!("shard_{index:02x}.lock"));
        let shard_path = directory.join(format!("shard_{index:02x}.json"));
        if !private_path_exists(&shard_path)? {
            continue;
        }
        let _lock = acquire_shard_lock(&lock_path)?;
        let shard = read_shard_or_default(&shard_path)?;
        validate_shard(&shard, index)?;
        for record in shard.records.values() {
            let Some(order) = record.observed_order_of(identity) else {
                continue;
            };
            let candidate = ManagedConversationWriterOwner {
                workspace_id: record.workspace_id.clone(),
                session_id: record.session_id.clone(),
                idempotency_key: record.idempotency_key.clone(),
                request_digest: record.request_digest.clone(),
            };
            let supersedes = latest
                .as_ref()
                .is_none_or(|(best_order, best_created, best)| {
                    (
                        order,
                        record.created_unix_ms,
                        candidate.workspace_id.as_str(),
                        candidate.session_id.as_str(),
                        candidate.idempotency_key.as_str(),
                    ) > (
                        *best_order,
                        *best_created,
                        best.workspace_id.as_str(),
                        best.session_id.as_str(),
                        best.idempotency_key.as_str(),
                    )
                });
            if supersedes {
                latest = Some((order, record.created_unix_ms, candidate));
            }
        }
    }
    Ok(latest.map(|(_, _, owner)| owner))
}

/// The private ledger directory, when one was ever created; never creates it.
fn existing_ledger_directory(discovery_root: &Path) -> Result<Option<PathBuf>, String> {
    let directory = discovery_root.join(LEDGER_DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => {
            Err("hmux_managed_create_ledger_invalid: ledger directory is unreadable".to_string())
        }
        Ok(_) => {
            ensure_private_directory(&directory)?;
            Ok(Some(directory))
        }
    }
}

fn conversation_writer_is_released(record: &ManagedCreateLedgerRecord) -> bool {
    record.conversation_writer_released
        || matches!(
            record.state,
            ManagedCreateLedgerRecordState::Completed { retired: true, .. }
                | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { .. }
                | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
        )
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn conversation_writer_key(identity: &ProviderConversationIdentitySeed) -> String {
    digest(&format!(
        "managed-conversation-writer-v1\0{}\0{}",
        identity.provider_id(),
        identity.conversation_id()
    ))
}

fn validate_conversation_writer_shard(
    shard: &ManagedConversationWriterShard,
    expected_index: usize,
) -> Result<(), String> {
    if shard.schema_version > CONVERSATION_WRITER_SCHEMA_VERSION
        || shard
            .claims
            .values()
            .any(|claim| claim.schema_version > HANDOFF_CONVERSATION_WRITER_SCHEMA_VERSION)
    {
        return Err(MANAGED_CONVERSATION_WRITER_NEWER.to_string());
    }
    if shard.schema_version != CONVERSATION_WRITER_SCHEMA_VERSION
        || shard.claims.len() > MAX_SHARD_RECORDS
    {
        return Err(
            "hmux_managed_conversation_writer_invalid: shard schema or capacity changed"
                .to_string(),
        );
    }
    for (key, claim) in &shard.claims {
        claim
            .conversation_identity
            .validate()
            .map_err(|error| format!("hmux_managed_conversation_writer_invalid: {error}"))?;
        validate_identity(
            &claim.owner.workspace_id,
            &claim.owner.session_id,
            &claim.owner.idempotency_key,
            &claim.owner.request_digest,
        )?;
        let continuation_valid = claim.continued_from.as_ref().is_none_or(|created| {
            created.validate().is_ok() && *created != claim.conversation_identity
        });
        let handoff_valid = claim
            .handoff
            .as_ref()
            .is_none_or(|handoff| handoff.validate(&claim.owner).is_ok());
        if claim.schema_version != claim.required_schema_version()
            || !continuation_valid
            || !handoff_valid
            || conversation_writer_key(&claim.conversation_identity) != *key
            || shard_index(key)? != expected_index
        {
            return Err(
                "hmux_managed_conversation_writer_invalid: claim identity changed".to_string(),
            );
        }
    }
    Ok(())
}

fn read_conversation_writer_shard_or_default(
    path: &Path,
) -> Result<ManagedConversationWriterShard, String> {
    if !private_path_exists(path)? {
        return Ok(ManagedConversationWriterShard::default());
    }
    let file = open_private_existing(path, "managed conversation writer shard")?;
    let metadata = file
        .metadata()
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is unreadable".to_string())?;
    if metadata.len() > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    let mut payload = Vec::new();
    file.take(MAX_SHARD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is unreadable".to_string())?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    serde_json::from_slice(&payload)
        .map_err(|_| "hmux_managed_conversation_writer_invalid: shard is malformed".to_string())
}

fn write_conversation_writer_shard(
    directory: &Path,
    path: &Path,
    shard: &ManagedConversationWriterShard,
) -> Result<(), String> {
    let payload = serde_json::to_vec(shard).map_err(|_| {
        "hmux_managed_conversation_writer_failed: shard serialization failed".to_string()
    })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_conversation_writer_capacity: shard is too large".to_string());
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            "hmux_managed_conversation_writer_invalid: shard path is malformed".to_string()
        })?;
    let temporary = directory.join(format!(".{stem}.tmp"));
    if private_path_exists(&temporary)? {
        let stale =
            open_private_existing(&temporary, "managed conversation writer temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            "hmux_managed_conversation_writer_failed: stale temporary removal failed".to_string()
        })?;
        sync_private_directory(directory)?;
    }
    let write_result = (|| -> Result<(), String> {
        let mut file = open_private_new(&temporary)?;
        file.write_all(&payload).map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard write failed".to_string()
        })?;
        file.sync_all().map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard sync failed".to_string()
        })?;
        ensure_same_open_file(&temporary, &file)?;
        if private_path_exists(path)? {
            let existing = open_private_existing(path, "managed conversation writer shard")?;
            ensure_same_open_file(path, &existing)?;
        }
        drop(file);
        replace_private_file(&temporary, path).map_err(|_| {
            "hmux_managed_conversation_writer_failed: shard publish failed".to_string()
        })?;
        sync_private_directory(directory)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}

fn logical_key(workspace_id: &str, session_id: &str) -> String {
    digest(&format!(
        "managed-create-ledger-v2\0{workspace_id}\0{session_id}"
    ))
}

/// Returns whether a deterministic successor session is routed through the
/// same atomic create shard as its source. The shard hash remains the sole
/// routing authority for both legacy and v3 records.
pub fn successor_session_shares_create_shard(
    source: &ManagedCreateReconcileRequest,
    target_session_id: &str,
) -> Result<bool, ManagedCreateAdmissionError> {
    source.validate().map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    SessionLookupKey::new(source.workspace_id(), target_session_id).map_err(|error| {
        ManagedCreateAdmissionError::Ledger(format!(
            "hmux_managed_create_successor_invalid: {error}"
        ))
    })?;
    let source_index = shard_index(&logical_key(source.workspace_id(), source.session_id()))
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    let target_index = shard_index(&logical_key(source.workspace_id(), target_session_id))
        .map_err(ManagedCreateAdmissionError::Ledger)?;
    Ok(source_index == target_index)
}

fn shard_index(record_key: &str) -> Result<usize, String> {
    let prefix = record_key
        .get(..2)
        .ok_or_else(|| "hmux_managed_create_ledger_invalid: record key is malformed".to_string())?;
    let index = usize::from_str_radix(prefix, 16)
        .map_err(|_| "hmux_managed_create_ledger_invalid: record key is malformed".to_string())?;
    if index >= LEDGER_SHARDS {
        return Err("hmux_managed_create_ledger_invalid: shard is out of range".to_string());
    }
    Ok(index)
}

fn shard_paths(directory: &Path, record_key: &str) -> Result<(PathBuf, PathBuf), String> {
    let index = shard_index(record_key)?;
    Ok((
        directory.join(format!("shard_{index:02x}.lock")),
        directory.join(format!("shard_{index:02x}.json")),
    ))
}

fn receipt_policy_path(directory: &Path, index: usize) -> PathBuf {
    directory.join(format!("receipt_policy_{index:02x}.json"))
}

fn provider_release_guard_path(directory: &Path, index: usize) -> PathBuf {
    directory.join(format!("provider_release_guard_{index:02x}.json"))
}

fn acquire_shard_lock(path: &Path) -> Result<RecoveryLock, String> {
    RecoveryLock::acquire_admission(open_private_lock(path)?)
        .map_err(|_| "hmux_managed_create_ledger_failed: shard lock acquisition failed".to_string())
}

fn validate_identity(
    workspace_id: &str,
    session_id: &str,
    idempotency_key: &str,
    request_digest: &str,
) -> Result<(), String> {
    let bounded = |value: &str| {
        !value.is_empty() && value.len() <= 4_096 && !value.chars().any(char::is_control)
    };
    if !bounded(workspace_id)
        || !bounded(session_id)
        || !bounded(idempotency_key)
        || request_digest.len() != 64
        || !request_digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("hmux_managed_create_ledger_invalid: identity is malformed".to_string());
    }
    Ok(())
}

fn validate_digest(value: &str, label: &str) -> Result<(), String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!(
            "hmux_managed_create_ledger_invalid: {label} is malformed"
        ));
    }
    Ok(())
}

fn validate_successor_identity(
    identity: &ManagedCreateSuccessorIdentity,
) -> Result<(), ManagedCreateAdmissionError> {
    let bounded = |value: &str| {
        !value.is_empty() && value.len() <= 4_096 && !value.chars().any(char::is_control)
    };
    let valid_digest =
        |digest: &str| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit());
    if identity.schema_version != SUCCESSOR_LEDGER_SCHEMA_VERSION
        || !bounded(&identity.session_id)
        || !bounded(&identity.idempotency_key)
        || !valid_digest(&identity.request_digest)
        || identity.policy_digests.as_ref().is_some_and(|policy| {
            !valid_digest(&policy.canonical_request_digest)
                || policy
                    .rehost_recipe_digest
                    .as_deref()
                    .is_some_and(|digest| !valid_digest(digest))
        })
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: successor identity is malformed".to_string(),
        ));
    }
    Ok(())
}

fn validate_successor_record(
    record: &ManagedCreateSuccessorRecord,
    source: &ManagedCreateReconcileRequest,
    record_key: &str,
    expected_index: usize,
) -> Result<(), ManagedCreateAdmissionError> {
    match (&record.successor, record.cleanup_closed_unix_ms) {
        (Some(successor), None) => {
            validate_successor_identity(successor)?;
            if successor.session_id == record.source_session_id
                || successor.idempotency_key == record.source_idempotency_key
            {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: successor reused its source identity"
                        .to_string(),
                ));
            }
        }
        (None, Some(closed_unix_ms)) if closed_unix_ms != 0 => {}
        _ => {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: record must contain exactly one edge or cleanup closure"
                    .to_string(),
            ));
        }
    }
    if record.schema_version != SUCCESSOR_LEDGER_SCHEMA_VERSION
        || record.workspace_id != source.workspace_id()
        || record.source_session_id != source.session_id()
        || record.source_idempotency_key != source.idempotency_key()
        || logical_key(&record.workspace_id, &record.source_session_id) != record_key
        || shard_index(record_key)? != expected_index
        || record.created_unix_ms == 0
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: successor record identity changed".to_string(),
        ));
    }
    Ok(())
}

fn validate_successor_shard(
    shard: &ManagedCreateSuccessorShard,
    expected_index: usize,
) -> Result<(), ManagedCreateAdmissionError> {
    if shard.schema_version != SUCCESSOR_LEDGER_SCHEMA_VERSION
        || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: shard schema or capacity changed".to_string(),
        ));
    }
    for (key, record) in &shard.records {
        let source = ManagedCreateReconcileRequest::new(
            &record.source_idempotency_key,
            &record.source_session_id,
            &record.workspace_id,
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        validate_successor_record(record, &source, key, expected_index)?;
    }
    Ok(())
}

fn validate_successor_digest_shard(
    shard: &ManagedCreateSuccessorDigestShard,
    successors: &ManagedCreateSuccessorShard,
    expected_index: usize,
) -> Result<(), ManagedCreateAdmissionError> {
    if shard.schema_version != SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION
        || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: digest shard schema or capacity changed"
                .to_string(),
        ));
    }
    let valid_digest =
        |digest: &str| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit());
    for (key, record) in &shard.records {
        let edge_record = successors.records.get(key).ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: digest projection has no edge".to_string(),
            )
        })?;
        let successor = edge_record.successor.as_ref().ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: cleanup closure has a digest projection"
                    .to_string(),
            )
        })?;
        let source = ManagedCreateReconcileRequest::new(
            &edge_record.source_idempotency_key,
            &edge_record.source_session_id,
            &edge_record.workspace_id,
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        if record.schema_version != SUCCESSOR_DIGEST_LEDGER_SCHEMA_VERSION
            || shard_index(key)? != expected_index
            || record.edge_fingerprint != successor_edge_fingerprint(&source, successor)?
            || !valid_digest(&record.canonical_request_digest)
            || record
                .raw_rehost_recipe_digest
                .as_deref()
                .is_some_and(|digest| !valid_digest(digest))
            || record.created_unix_ms == 0
        {
            return Err(ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: digest projection changed".to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_successor_predecessor_record(
    record: &ManagedCreateSuccessorPredecessorRecord,
    target: &ManagedCreateReconcileRequest,
    record_key: &str,
    expected_index: usize,
) -> Result<(), ManagedCreateAdmissionError> {
    if record.schema_version != SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION
        || record.workspace_id != target.workspace_id()
        || record.target_session_id != target.session_id()
        || record.target_idempotency_key != target.idempotency_key()
        || logical_key(&record.workspace_id, &record.target_session_id) != record_key
        || shard_index(record_key).map_err(ManagedCreateAdmissionError::Ledger)? != expected_index
        || record.created_unix_ms == 0
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor projection changed".to_string(),
        ));
    }
    let valid_fingerprint = |fingerprint: &str| {
        fingerprint.len() == 64 && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
    };
    match &record.authority {
        ManagedCreateSuccessorPredecessorAuthority::Root {
            create_fingerprint, ..
        } => {
            if !valid_fingerprint(create_fingerprint) {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: root projection changed".to_string(),
                ));
            }
        }
        ManagedCreateSuccessorPredecessorAuthority::Predecessor {
            predecessor,
            edge_fingerprint,
        } => {
            predecessor.validate().map_err(|error| {
                ManagedCreateAdmissionError::Ledger(format!(
                    "hmux_managed_create_successor_invalid: {error}"
                ))
            })?;
            if predecessor.workspace_id() != target.workspace_id()
                || predecessor == target
                || !valid_fingerprint(edge_fingerprint)
            {
                return Err(ManagedCreateAdmissionError::Ledger(
                    "hmux_managed_create_successor_invalid: predecessor projection changed"
                        .to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_successor_predecessor_shard(
    shard: &ManagedCreateSuccessorPredecessorShard,
    expected_index: usize,
) -> Result<(), ManagedCreateAdmissionError> {
    if shard.schema_version != SUCCESSOR_PREDECESSOR_LEDGER_SCHEMA_VERSION
        || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: predecessor shard schema or capacity changed"
                .to_string(),
        ));
    }
    for (key, record) in &shard.records {
        let target = ManagedCreateReconcileRequest::new(
            &record.target_idempotency_key,
            &record.target_session_id,
            &record.workspace_id,
        )
        .map_err(|error| {
            ManagedCreateAdmissionError::Ledger(format!(
                "hmux_managed_create_successor_invalid: {error}"
            ))
        })?;
        validate_successor_predecessor_record(record, &target, key, expected_index)?;
    }
    Ok(())
}

fn validate_process(process: &ProcessDescriptor) -> Result<(), String> {
    if process.process_id <= 1
        || process.start_marker.is_empty()
        || process.start_marker.len() > 4_096
    {
        return Err(
            "hmux_managed_create_ledger_invalid: Host process proof is malformed".to_string(),
        );
    }
    Ok(())
}

fn validate_starting_generation(generation: &ManagedStartingGeneration) -> Result<(), String> {
    if generation.idempotency_key.is_empty()
        || generation.idempotency_key.len() > 4_096
        || generation.idempotency_key.chars().any(char::is_control)
    {
        return Err(
            "hmux_managed_create_ledger_invalid: Starting create identity is malformed".to_string(),
        );
    }
    validate_process(&generation.host_process)?;
    validate_process(&generation.provider_process)?;
    if generation.host_process == generation.provider_process {
        return Err(
            "hmux_managed_create_ledger_invalid: Host and provider generations are identical"
                .to_string(),
        );
    }
    let fence = &generation.generation_fence;
    ManagedCreateGenerationFence::new(
        fence.runner_principal(),
        fence.runner_instance(),
        fence.channel_epoch(),
        fence.host_instance_id(),
        fence.terminal_epoch(),
    )
    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let limits = hmux_host::local_discovery::ManifestLimits::default();
    if generation.endpoint.address.is_empty()
        || generation.endpoint.address.len() > limits.max_endpoint_bytes
        || generation.capability_token.is_empty()
        || generation.capability_token.len() > limits.max_capability_token_bytes
    {
        return Err(
            "hmux_managed_create_ledger_invalid: Starting transport identity is malformed"
                .to_string(),
        );
    }
    if let Some(identity) = &generation.conversation_identity {
        identity
            .validate()
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    }
    Ok(())
}

fn validate_record(
    record: &ManagedCreateLedgerRecord,
    workspace_id: &str,
    session_id: &str,
) -> Result<(), String> {
    validate_identity(
        &record.workspace_id,
        &record.session_id,
        &record.idempotency_key,
        &record.request_digest,
    )?;
    if !matches!(
        record.schema_version,
        LEDGER_RECORD_SCHEMA_VERSION_V2 | LEDGER_RECORD_SCHEMA_VERSION
    ) || record.workspace_id != workspace_id
        || record.session_id != session_id
        || record.created_unix_ms == 0
    {
        return Err("hmux_managed_create_ledger_invalid: record identity changed".to_string());
    }
    match (record.schema_version, record.authority.as_ref()) {
        (LEDGER_RECORD_SCHEMA_VERSION_V2, None) | (LEDGER_RECORD_SCHEMA_VERSION, Some(_)) => {}
        _ => {
            return Err(
                "hmux_managed_create_ledger_invalid: record authority version changed".to_string(),
            );
        }
    }
    if record.prior_observed_conversations.len() > MAX_PRIOR_OBSERVED_CONVERSATIONS {
        return Err(
            "hmux_managed_create_ledger_invalid: prior observed conversations exceed capacity"
                .to_string(),
        );
    }
    for identity in [
        &record.conversation_identity,
        &record.observed_conversation_identity,
    ]
    .into_iter()
    .flatten()
    .chain(
        record
            .prior_observed_conversations
            .iter()
            .map(|entry| &entry.conversation_identity),
    ) {
        identity
            .validate()
            .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    }
    if let Some(serialized) = record.canonical_rehost_recipe.as_deref() {
        decode_canonical_rehost_recipe(serialized, workspace_id, session_id)?;
    }
    if record.conversation_writer_released
        && (record.conversation_identity.is_none()
            || !matches!(
                record.state,
                ManagedCreateLedgerRecordState::Completed { .. }
                    | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion
            ))
    {
        return Err(
            "hmux_managed_create_ledger_invalid: conversation writer release is malformed"
                .to_string(),
        );
    }
    match &record.state {
        ManagedCreateLedgerRecordState::SpawnReserved { host_process } => {
            validate_process(host_process)?;
        }
        ManagedCreateLedgerRecordState::LaunchReleased {
            host_process,
            starting_generation,
        } => {
            validate_process(host_process)?;
            if let Some(starting) = starting_generation {
                validate_starting_generation(starting)?;
                if record
                    .conversation_identity
                    .as_ref()
                    .zip(starting.conversation_identity())
                    .is_some_and(|(recorded, starting)| recorded != starting)
                {
                    return Err(
                        "hmux_managed_create_ledger_invalid: Starting conversation identity changed"
                            .to_string(),
                    );
                }
                if starting.host_process != *host_process {
                    return Err(
                        "hmux_managed_create_ledger_invalid: Starting Host generation changed"
                            .to_string(),
                    );
                }
            }
        }
        ManagedCreateLedgerRecordState::Completed {
            receipt,
            retired: _,
            retiring_stop_receipt,
        } => {
            validate_create_receipt(receipt)?;
            if let Some(stop) = retiring_stop_receipt {
                validate_stop_receipt(stop)?;
            }
        }
        ManagedCreateLedgerRecordState::RetiringBeforeCreateCompletion { stop_receipt }
        | ManagedCreateLedgerRecordState::RetiredBeforeCreateCompletion { stop_receipt } => {
            validate_stop_receipt(stop_receipt)?;
        }
        ManagedCreateLedgerRecordState::CleanupClosedBeforeCreateAdmission => {
            let direct_unborn_successor = matches!(
                record
                    .authority
                    .as_ref()
                    .map(|authority| &authority.lineage),
                Some(ManagedCreateLineageAuthorityV3::Predecessor { .. })
            );
            if record.conversation_writer_released
                || (!direct_unborn_successor
                    && (record.conversation_identity.is_some()
                        || record.canonical_rehost_recipe.is_some()))
            {
                return Err(
                    "hmux_managed_create_ledger_invalid: cleanup-closed create has incompatible authority"
                        .to_string(),
                );
            }
        }
        ManagedCreateLedgerRecordState::SuccessorLineagePending
        | ManagedCreateLedgerRecordState::PreSpawnAbsenceUnverified
        | ManagedCreateLedgerRecordState::RootLineagePending
        | ManagedCreateLedgerRecordState::Prepared
        | ManagedCreateLedgerRecordState::PreSpawnAbsenceCheckpointed
        | ManagedCreateLedgerRecordState::AbandonedBeforeCreateCompletion => {}
    }
    if let Some(authority) = &record.authority {
        match &authority.lineage {
            ManagedCreateLineageAuthorityV3::Root { .. }
            | ManagedCreateLineageAuthorityV3::LegacyV2 => {}
            ManagedCreateLineageAuthorityV3::Predecessor {
                source,
                edge_fingerprint,
            } => {
                source
                    .validate()
                    .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
                validate_digest(edge_fingerprint, "v3 successor edge fingerprint")?;
            }
        }
        match &authority.successor {
            ManagedCreateSuccessorSlotV3::Vacant => {}
            ManagedCreateSuccessorSlotV3::Intent {
                successor,
                policy_digests,
            } => {
                validate_successor_identity(successor).map_err(|error| error.to_string())?;
                let policy = policy_digests.as_ref().ok_or_else(|| {
                    "hmux_managed_create_ledger_invalid: v3 target policy authority is absent"
                        .to_string()
                })?;
                validate_digest(
                    &policy.canonical_request_digest,
                    "v3 canonical request digest",
                )?;
                if let Some(recipe) = &policy.rehost_recipe_digest {
                    validate_digest(recipe, "v3 rehost recipe digest")?;
                }
                if policy.rehost_recipe_digest.is_some() != policy.canonical_rehost_recipe.is_some()
                {
                    return Err(
                        "hmux_managed_create_ledger_invalid: v3 rehost authority is incomplete"
                            .to_string(),
                    );
                }
                if let Some(identity) = &policy.conversation_identity {
                    identity
                        .validate()
                        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
                }
            }
            ManagedCreateSuccessorSlotV3::Closed { closed_unix_ms } => {
                if *closed_unix_ms == 0 {
                    return Err(
                        "hmux_managed_create_ledger_invalid: v3 successor closure changed"
                            .to_string(),
                    );
                }
            }
        }
    }
    if matches!(
        record.state,
        ManagedCreateLedgerRecordState::SuccessorLineagePending
    ) && !matches!(
        record
            .authority
            .as_ref()
            .map(|authority| &authority.lineage),
        Some(ManagedCreateLineageAuthorityV3::Predecessor { .. })
    ) {
        return Err(
            "hmux_managed_create_ledger_invalid: pending successor has no predecessor".to_string(),
        );
    }
    Ok(())
}

fn validate_create_receipt(receipt: &str) -> Result<(), String> {
    if receipt.is_empty()
        || receipt.len() > usize::try_from(MAX_RECORD_BYTES / 2).unwrap_or(usize::MAX)
        || serde_json::from_str::<serde_json::Value>(receipt).is_err()
    {
        return Err("hmux_managed_create_ledger_invalid: receipt is not bounded JSON".to_string());
    }
    Ok(())
}

fn validate_stop_receipt(receipt: &str) -> Result<(), String> {
    decode_persisted_stop_receipt(
        receipt,
        "hmux_managed_create_ledger_invalid: stop receipt is malformed",
    )
    .map(|_| ())
}

fn decode_persisted_stop_receipt(
    serialized: &str,
    malformed_error: &str,
) -> Result<ManagedStopReceipt, String> {
    let mut value: serde_json::Value =
        serde_json::from_str(serialized).map_err(|_| malformed_error.to_string())?;
    if value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        == Some(ARCHIVED_UNTOUCHED_STOP_RECEIPT_VERSION)
    {
        let object = value
            .as_object_mut()
            .ok_or_else(|| malformed_error.to_string())?;
        let is_archived_untouched_receipt =
            object.get("schema").and_then(serde_json::Value::as_str) == Some(MANAGED_STOP_SCHEMA)
                && object
                    .get("requireUntouchedAgent")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true);
        if !is_archived_untouched_receipt {
            return Err(
                "hmux_managed_create_ledger_invalid: managed stop receipt has an unsupported schema"
                    .to_string(),
            );
        }
        object.insert(
            "schemaVersion".to_string(),
            serde_json::Value::from(CURRENT_STOP_RECEIPT_VERSION),
        );
        object.remove("requireUntouchedAgent");
    }
    let receipt: ManagedStopReceipt =
        serde_json::from_value(value).map_err(|_| malformed_error.to_string())?;
    receipt
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    Ok(receipt)
}

fn validate_shard(shard: &ManagedCreateLedgerShard, expected_index: usize) -> Result<(), String> {
    if !matches!(
        shard.schema_version,
        LEDGER_SHARD_SCHEMA_VERSION_V2 | LEDGER_SHARD_SCHEMA_VERSION
    ) || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(
            "hmux_managed_create_ledger_invalid: shard schema or capacity changed".to_string(),
        );
    }
    for (key, record) in &shard.records {
        if shard.schema_version == LEDGER_SHARD_SCHEMA_VERSION_V2
            && record.schema_version != LEDGER_RECORD_SCHEMA_VERSION_V2
        {
            return Err(
                "hmux_managed_create_ledger_invalid: v2 shard contains a newer record".to_string(),
            );
        }
        if logical_key(&record.workspace_id, &record.session_id) != *key
            || shard_index(key)? != expected_index
        {
            return Err(
                "hmux_managed_create_ledger_invalid: shard record identity changed".to_string(),
            );
        }
        validate_record(record, &record.workspace_id, &record.session_id)?;
    }
    for record in shard.records.values() {
        let Some(ManagedCreateLedgerAuthorityV3 {
            successor:
                ManagedCreateSuccessorSlotV3::Intent {
                    successor,
                    policy_digests,
                },
            ..
        }) = record.authority.as_ref()
        else {
            continue;
        };
        let target_key = logical_key(&record.workspace_id, successor.session_id());
        if shard_index(&target_key)? != expected_index {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 successor changed create shard".to_string(),
            );
        }
        let target = shard.records.get(&target_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: v3 successor target is absent".to_string()
        })?;
        let Some(ManagedCreateLedgerAuthorityV3 {
            lineage:
                ManagedCreateLineageAuthorityV3::Predecessor {
                    source,
                    edge_fingerprint,
                },
            ..
        }) = target.authority.as_ref()
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 successor reverse lineage is absent"
                    .to_string(),
            );
        };
        if source.workspace_id() != record.workspace_id
            || source.session_id() != record.session_id
            || source.idempotency_key() != record.idempotency_key
        {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 successor predecessor changed".to_string(),
            );
        }
        let mut successor = successor.as_ref().clone();
        successor.policy_digests = policy_digests.clone();
        let target_request_digest = successor_canonical_request_digest(&successor);
        if successor_edge_fingerprint(source, &successor).map_err(|error| error.to_string())?
            != *edge_fingerprint
            || target.idempotency_key != successor.idempotency_key
            || target.request_digest != target_request_digest
        {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 successor policy changed".to_string(),
            );
        }
        let (canonical_rehost_recipe, conversation_identity, rehost_recipe_digest) = policy_digests
            .as_ref()
            .map_or((None, None, None), |policy| {
                (
                    policy.canonical_rehost_recipe.as_ref(),
                    policy.conversation_identity.as_ref(),
                    policy.rehost_recipe_digest.as_deref(),
                )
            });
        if target.canonical_rehost_recipe.as_ref() != canonical_rehost_recipe
            || target.conversation_identity.as_ref() != conversation_identity
            || admitted_rehost_recipe_digest(target)
                .map_err(|error| error.to_string())?
                .as_deref()
                != rehost_recipe_digest
        {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 successor full policy changed".to_string(),
            );
        }
    }
    for target in shard.records.values() {
        let Some(ManagedCreateLedgerAuthorityV3 {
            lineage:
                ManagedCreateLineageAuthorityV3::Predecessor {
                    source,
                    edge_fingerprint,
                },
            ..
        }) = target.authority.as_ref()
        else {
            continue;
        };
        let source_key = logical_key(source.workspace_id(), source.session_id());
        let source_record = shard.records.get(&source_key).ok_or_else(|| {
            "hmux_managed_create_ledger_invalid: v3 predecessor source is absent".to_string()
        })?;
        let Some(ManagedCreateLedgerAuthorityV3 {
            successor:
                ManagedCreateSuccessorSlotV3::Intent {
                    successor,
                    policy_digests,
                },
            ..
        }) = source_record.authority.as_ref()
        else {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 predecessor has no forward intent"
                    .to_string(),
            );
        };
        let mut successor = successor.as_ref().clone();
        successor.policy_digests = policy_digests.clone();
        if source.idempotency_key() != source_record.idempotency_key
            || source.workspace_id() != target.workspace_id
            || successor.session_id() != target.session_id
            || successor.idempotency_key() != target.idempotency_key
            || successor_edge_fingerprint(source, &successor).map_err(|error| error.to_string())?
                != *edge_fingerprint
        {
            return Err(
                "hmux_managed_create_ledger_invalid: v3 predecessor lineage changed".to_string(),
            );
        }
    }
    Ok(())
}

fn validate_provider_release_guard_shard(
    shard: &ManagedReleaseShard<ManagedProviderReleaseGuardRecord>,
    expected_index: usize,
) -> Result<(), String> {
    for (key, guard) in &shard.records {
        if shard_index(key)? != expected_index
            || guard.schema_version != PROVIDER_RELEASE_GUARD_SCHEMA_VERSION
            || guard.launch_fingerprint.len() != 64
            || !guard
                .launch_fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(
                "hmux_managed_provider_release_guard_invalid: shard record changed".to_string(),
            );
        }
    }
    Ok(())
}

/// Writers replace a shard atomically under its lock, but lineage reads take
/// no lock: their callers can already hold this or another shard's lock. The
/// open therefore accepts a replacement published while it was opening.
fn read_shard_or_default(path: &Path) -> Result<ManagedCreateLedgerShard, String> {
    if !private_path_exists(path)? {
        return Ok(ManagedCreateLedgerShard::default());
    }
    let file = open_private_current(path, "managed create ledger shard")?;
    let metadata = file
        .metadata()
        .map_err(|_| "hmux_managed_create_ledger_invalid: shard is unreadable".to_string())?;
    if metadata.len() > MAX_SHARD_BYTES {
        return Err("hmux_managed_create_ledger_capacity: shard is too large".to_string());
    }
    let mut payload = Vec::new();
    file.take(MAX_SHARD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| "hmux_managed_create_ledger_invalid: shard is unreadable".to_string())?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_create_ledger_capacity: shard is too large".to_string());
    }
    serde_json::from_slice(&payload)
        .map_err(|_| "hmux_managed_create_ledger_invalid: shard is malformed".to_string())
}

fn read_release_shard<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<ManagedReleaseShard<T>, String> {
    if !private_path_exists(path)? {
        return Ok(ManagedReleaseShard::default());
    }
    let file = open_private_existing(path, "managed provider release guard shard")?;
    let metadata = file.metadata().map_err(|_| {
        "hmux_managed_provider_release_guard_invalid: shard is unreadable".to_string()
    })?;
    if metadata.len() > MAX_SHARD_BYTES {
        return Err("hmux_managed_provider_release_guard_capacity: shard is too large".to_string());
    }
    let mut payload = Vec::new();
    file.take(MAX_SHARD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| {
            "hmux_managed_provider_release_guard_invalid: shard is unreadable".to_string()
        })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_provider_release_guard_capacity: shard is too large".to_string());
    }
    let shard: ManagedReleaseShard<T> = serde_json::from_slice(&payload).map_err(|_| {
        "hmux_managed_provider_release_guard_invalid: shard is malformed".to_string()
    })?;
    if shard.schema_version != PROVIDER_RELEASE_GUARD_SCHEMA_VERSION
        || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(
            "hmux_managed_provider_release_guard_invalid: shard schema or capacity changed".into(),
        );
    }
    Ok(shard)
}

fn read_successor_shard_or_default(
    path: &Path,
) -> Result<ManagedCreateSuccessorShard, ManagedCreateAdmissionError> {
    read_successor_state_or_default(path)
}

fn read_successor_digest_shard_or_default(
    path: &Path,
) -> Result<ManagedCreateSuccessorDigestShard, ManagedCreateAdmissionError> {
    read_successor_state_or_default(path)
}

fn read_successor_state_or_default<T>(path: &Path) -> Result<T, ManagedCreateAdmissionError>
where
    T: Default + DeserializeOwned,
{
    if !private_path_exists(path)? {
        return Ok(T::default());
    }
    let mut file = open_private_existing(path, "managed create successor shard")?;
    let metadata = file.metadata().map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: shard is unreadable".to_string(),
        )
    })?;
    if metadata.len() > MAX_SHARD_BYTES {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_capacity: shard is too large".to_string(),
        ));
    }
    let mut payload = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_SHARD_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: shard is unreadable".to_string(),
            )
        })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_capacity: shard is too large".to_string(),
        ));
    }
    let state = serde_json::from_slice(&payload).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_invalid: shard is malformed".to_string(),
        )
    })?;
    ensure_same_open_file(path, &file)?;
    Ok(state)
}

fn write_successor_shard<T: Serialize>(
    directory: &Path,
    path: &Path,
    shard: &T,
) -> Result<(), ManagedCreateAdmissionError> {
    write_bounded_successor_shard(directory, path, serialize_successor_shard(shard)?)
}

fn serialize_successor_shard<T: Serialize>(
    shard: &T,
) -> Result<BoundedSuccessorShardPayload, ManagedCreateAdmissionError> {
    let payload = serde_json::to_vec(shard).map_err(|_| {
        ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_failed: shard serialization failed".to_string(),
        )
    })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err(ManagedCreateAdmissionError::Ledger(
            "hmux_managed_create_successor_capacity: shard is too large".to_string(),
        ));
    }
    Ok(BoundedSuccessorShardPayload(payload))
}

fn write_bounded_successor_shard(
    directory: &Path,
    path: &Path,
    payload: BoundedSuccessorShardPayload,
) -> Result<(), ManagedCreateAdmissionError> {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_invalid: shard path is malformed".to_string(),
            )
        })?;
    let temporary = directory.join(format!(".{stem}.tmp"));
    if private_path_exists(&temporary)? {
        let stale = open_private_existing(&temporary, "managed create successor temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_failed: stale temporary removal failed".to_string(),
            )
        })?;
        sync_private_directory(directory)?;
    }
    let write_result = (|| -> Result<(), ManagedCreateAdmissionError> {
        let mut file = open_private_new(&temporary)?;
        file.write_all(&payload.0).map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_failed: shard write failed".to_string(),
            )
        })?;
        file.sync_all().map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_failed: shard sync failed".to_string(),
            )
        })?;
        ensure_same_open_file(&temporary, &file)?;
        if private_path_exists(path)? {
            let existing = open_private_existing(path, "managed create successor shard")?;
            ensure_same_open_file(path, &existing)?;
        }
        drop(file);
        replace_private_file(&temporary, path).map_err(|_| {
            ManagedCreateAdmissionError::Ledger(
                "hmux_managed_create_successor_failed: shard publish failed".to_string(),
            )
        })?;
        sync_private_directory(directory)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}

fn write_release_shard<T: Serialize>(
    directory: &Path,
    path: &Path,
    shard: &ManagedReleaseShard<T>,
) -> Result<(), String> {
    if shard.records.len() > MAX_SHARD_RECORDS {
        return Err("hmux_managed_provider_release_guard_capacity: too many records".into());
    }
    let payload = serde_json::to_vec(shard).map_err(|_| {
        "hmux_managed_provider_release_guard_failed: shard serialization failed".to_string()
    })?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_provider_release_guard_capacity: shard is too large".to_string());
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            "hmux_managed_provider_release_guard_invalid: shard path is malformed".to_string()
        })?;
    let temporary = directory.join(format!(".{stem}.tmp"));
    if private_path_exists(&temporary)? {
        let stale =
            open_private_existing(&temporary, "managed provider release guard temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            "hmux_managed_provider_release_guard_failed: stale temporary removal failed".to_string()
        })?;
        sync_private_directory(directory)?;
    }
    let write_result = (|| -> Result<(), String> {
        let mut file = open_private_new(&temporary)?;
        file.write_all(&payload).map_err(|_| {
            "hmux_managed_provider_release_guard_failed: shard write failed".to_string()
        })?;
        file.sync_all().map_err(|_| {
            "hmux_managed_provider_release_guard_failed: shard sync failed".to_string()
        })?;
        ensure_same_open_file(&temporary, &file)?;
        if private_path_exists(path)? {
            let existing = open_private_existing(path, "managed provider release guard shard")?;
            ensure_same_open_file(path, &existing)?;
        }
        drop(file);
        replace_private_file(&temporary, path).map_err(|_| {
            "hmux_managed_provider_release_guard_failed: shard publish failed".to_string()
        })?;
        sync_private_directory(directory)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}

fn write_shard(
    directory: &Path,
    path: &Path,
    shard: &ManagedCreateLedgerShard,
) -> Result<(), String> {
    let payload = serde_json::to_vec(shard)
        .map_err(|_| "hmux_managed_create_ledger_failed: shard serialization failed".to_string())?;
    if payload.len() as u64 > MAX_SHARD_BYTES {
        return Err("hmux_managed_create_ledger_capacity: shard is too large".to_string());
    }
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "hmux_managed_create_ledger_invalid: shard path is malformed".to_string())?;
    let temporary = directory.join(format!(".{stem}.tmp"));
    if private_path_exists(&temporary)? {
        let stale = open_private_existing(&temporary, "managed create ledger temporary shard")?;
        ensure_same_open_file(&temporary, &stale)?;
        fs::remove_file(&temporary).map_err(|_| {
            "hmux_managed_create_ledger_failed: stale temporary removal failed".to_string()
        })?;
        sync_private_directory(directory)?;
    }
    let write_result = (|| -> Result<(), String> {
        let mut file = open_private_new(&temporary)?;
        file.write_all(&payload)
            .map_err(|_| "hmux_managed_create_ledger_failed: shard write failed".to_string())?;
        file.sync_all()
            .map_err(|_| "hmux_managed_create_ledger_failed: shard sync failed".to_string())?;
        ensure_same_open_file(&temporary, &file)?;
        if private_path_exists(path)? {
            let existing = open_private_existing(path, "managed create ledger shard")?;
            ensure_same_open_file(path, &existing)?;
        }
        drop(file);
        replace_private_file(&temporary, path)
            .map_err(|_| "hmux_managed_create_ledger_failed: shard publish failed".to_string())?;
        sync_private_directory(directory)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
}
