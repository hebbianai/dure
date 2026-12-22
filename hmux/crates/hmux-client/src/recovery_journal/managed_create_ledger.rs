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
mod conversation_writer;
mod conversation_writer_exit;
mod generation_evidence;
#[cfg(test)]
mod launch_colour_resolution_tests;
mod launch_release;
mod legacy_successor_index;
mod predecessor_coverage;
mod predecessor_locator;
mod request_admission;
mod reservation;
mod retirement;
mod root_lineage;
mod successor_chain;
mod successor_intent;
#[cfg(all(test, unix))]
mod tests;

#[cfg(any(feature = "local-runtime", test))]
use cleanup::close_successor_slot;
#[cfg(any(feature = "local-runtime", test))]
pub use cleanup::{
    close_abandoned_create, close_exact_create, close_retired_create, closed_retired_chain,
    closed_retired_chain_receipt, resolve_create_origin,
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
use conversation_writer::*;
pub use conversation_writer::{
    conversation_writer_after, conversation_writer_holder, release_exited_conversation_writer,
};
use conversation_writer_exit::completed_conversation_writer_has_exited;
pub use generation_evidence::{
    checkpoint_starting_generation_exact, completed_create_receipt, completed_generation_evidence,
    historical_create_receipt, launched_generation_evidence, managed_rehost_recipe,
    starting_generation,
};
use launch_release::*;
use legacy_successor_index::*;
use predecessor_coverage::*;
use request_admission::decode_canonical_rehost_recipe;
pub use request_admission::{
    ManagedCreateLineageAdmission, prepare_root_request, reserve, reserve_request,
    reserve_successor_with_rehost_recipe_and_conversation, reserve_with_rehost_recipe,
    reserve_with_rehost_recipe_and_conversation,
};
use reservation::reserve_with_lineage_admission;
pub use retirement::{
    ManagedSessionRetirementObservation, checkpoint_retirement_exact, final_stop_receipt,
    finalize_retirement_exact, observe_session_retirement, retiring_stop_receipt,
};
#[cfg(any(feature = "local-runtime", test))]
pub use retirement::{close_finalized_create, close_stopped_creation};
use root_lineage::*;
use successor_chain::*;
#[cfg(any(feature = "local-runtime", test))]
pub use successor_chain::{claim_successor_chain_cleanup, resolve_successor_chain};
#[cfg(any(feature = "local-runtime", test))]
pub use successor_intent::claim_unborn_successor_cleanup;
pub use successor_intent::{
    ensure_successor_digest_projection, reserve_successor_intent,
    reserve_successor_intent_with_conversation, reserve_terminal_successor,
    reserve_terminal_successor_with_conversation,
};
#[cfg(test)]
use successor_intent::{
    publish_successor_candidate, reserve_successor_intent_with_conversation_and_lock_attempt,
    reserve_terminal_successor_with_conversation_and_interleave,
};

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
struct ManagedProviderReleaseGuardShard {
    schema_version: u16,
    records: BTreeMap<String, ManagedProviderReleaseGuardRecord>,
}

impl Default for ManagedProviderReleaseGuardShard {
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
    /// The first conversation the Host observed in a session whose create
    /// named none. Set once and never replaced. Every shipped reader ignores
    /// it; one that rewrites the record drops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observed_conversation_identity: Option<ProviderConversationIdentitySeed>,
    #[serde(flatten)]
    state: ManagedCreateLedgerRecordState,
}

impl ManagedCreateLedgerRecord {
    /// The conversation this record's writer claim is about: the one its
    /// create named, or else the one its Host observed first.
    fn claimed_conversation(&self) -> Option<&ProviderConversationIdentitySeed> {
        self.conversation_identity
            .as_ref()
            .or(self.observed_conversation_identity.as_ref())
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
    /// conversation. An observed claim needs only a record whose create named
    /// none: the observation there orders the source (see
    /// `conversation_writer_after`), and an older runtime that rewrote the
    /// record dropped it without changing the owner.
    fn owner_record_names_conversation(&self, record: &ManagedCreateLedgerRecord) -> bool {
        if self.observed {
            record.conversation_identity.is_none()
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
    conversation_identity: Option<ProviderConversationIdentitySeed>,
}

impl ManagedCreateCompletedGenerationEvidence {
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

fn is_false(value: &bool) -> bool {
    !*value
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
    for identity in [
        &record.conversation_identity,
        &record.observed_conversation_identity,
    ]
    .into_iter()
    .flatten()
    {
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
    shard: &ManagedProviderReleaseGuardShard,
    expected_index: usize,
) -> Result<(), String> {
    if shard.schema_version != PROVIDER_RELEASE_GUARD_SCHEMA_VERSION
        || shard.records.len() > MAX_SHARD_RECORDS
    {
        return Err(
            "hmux_managed_provider_release_guard_invalid: shard schema or capacity changed"
                .to_string(),
        );
    }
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

fn read_provider_release_guard_shard_or_default(
    path: &Path,
) -> Result<ManagedProviderReleaseGuardShard, String> {
    if !private_path_exists(path)? {
        return Ok(ManagedProviderReleaseGuardShard::default());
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
    serde_json::from_slice(&payload)
        .map_err(|_| "hmux_managed_provider_release_guard_invalid: shard is malformed".to_string())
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

fn write_provider_release_guard_shard(
    directory: &Path,
    path: &Path,
    shard: &ManagedProviderReleaseGuardShard,
) -> Result<(), String> {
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
