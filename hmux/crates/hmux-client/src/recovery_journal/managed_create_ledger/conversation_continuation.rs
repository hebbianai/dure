//! A managed provider names the conversation it writes once it runs, and can
//! continue past it (Claude's `/clear`, or a resume that starts a new session
//! id). Its Host verifies each; the ledger then records the same generation
//! as the conversation's writer, so no other create can start a second writer
//! of it while this one runs.
//!
//! A session whose create named a conversation claimed it at admission, and
//! claims each one its provider continues into. One whose create named none
//! claims only the first conversation its Host observes: its create record
//! keeps that observation, and the claim lives in the observed file beside
//! the ordinary claims. That is what lets a later rehost of this session be
//! ordered against a newer session of the same conversation, and what lets
//! retiring the record find and drop its one observed claim.

use super::*;

/// How a Host's observation reached the writer claims.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversationContinuationClaim {
    /// This generation now holds the conversation's writer claim.
    Claimed,
    /// It already held it.
    Held,
    /// Another live generation holds it; that claim is kept.
    HeldByAnother {
        workspace_id: String,
        session_id: String,
    },
    /// This generation claims another conversation, and the claim stays
    /// there: its create named that one and the provider did not report
    /// continuing from it, or its Host observed that one first.
    ClaimsAnother,
    /// No create record grants this session a writer claim (a legacy or
    /// standalone session, or one that already released its writer).
    NotManaged,
}

/// Record that the exact managed session `workspace_id`/`session_id` now writes
/// `continued`, the successor its Host verified. The claim stays owned by the
/// session's create record and is released with it when the session exits.
pub fn claim_continued_conversation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    continued: &ProviderConversationIdentitySeed,
) -> Result<ConversationContinuationClaim, String> {
    claim_observed(
        discovery_root,
        workspace_id,
        session_id,
        continued,
        Observation::Continued,
    )
}

/// Record that the exact managed session `workspace_id`/`session_id` writes
/// `observed`, the first conversation its Host verified in this provider
/// run. A session whose create named none claims it, and its create record
/// keeps it.
pub fn claim_first_observed_conversation(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    observed: &ProviderConversationIdentitySeed,
) -> Result<ConversationContinuationClaim, String> {
    claim_observed(
        discovery_root,
        workspace_id,
        session_id,
        observed,
        Observation::First,
    )
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Observation {
    /// The provider named a conversation without a predecessor.
    First,
    /// The provider continued into it from the one it wrote before.
    Continued,
}

fn claim_observed(
    discovery_root: &Path,
    workspace_id: &str,
    session_id: &str,
    observed: &ProviderConversationIdentitySeed,
    observation: Observation,
) -> Result<ConversationContinuationClaim, String> {
    SessionLookupKey::new(workspace_id, session_id)
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    observed
        .validate()
        .map_err(|error| format!("hmux_managed_create_ledger_invalid: {error}"))?;
    let Some(directory) = existing_ledger_directory(discovery_root)? else {
        return Ok(ConversationContinuationClaim::NotManaged);
    };
    // Admission order: the conversation shard first, then owner records.
    let mut admission = begin_conversation_writer_admission(&directory, observed)?;
    let Some(writer) = live_writer(&directory, workspace_id, session_id)? else {
        return Ok(ConversationContinuationClaim::NotManaged);
    };
    // An unreleased ordinary claim wins, so a writer an older runtime admitted
    // where it can't see an observed claim is named here, never overruled.
    if let Some(claim) = admission.claim() {
        if claim.owner == writer.owner {
            // A record that lost its observation (an older runtime's
            // rewrite, or a crash before the record's write) keeps it again,
            // so retiring it finds the claim and the source stays ordered.
            if claim.observed && writer.conversation.is_none() && observation == Observation::First
            {
                record_first_observation(&directory, &writer.owner, observed, || Ok(()))?;
            }
            return Ok(ConversationContinuationClaim::Held);
        }
        let holder = if conversation_writer_owner_is_released(discovery_root, &directory, claim)? {
            conversation_writer_successor_owner(&directory, claim)?
        } else {
            Some(claim.owner.clone())
        };
        if let Some(holder) = holder {
            return Ok(ConversationContinuationClaim::HeldByAnother {
                workspace_id: holder.workspace_id,
                session_id: holder.session_id,
            });
        }
    }
    let continued_from = match (&writer.conversation, observation) {
        (Some(claimed), _) if claimed == observed => {
            return Ok(ConversationContinuationClaim::Held);
        }
        // A create that named its conversation claims only what its provider
        // reports continuing from it; a session claims one observed
        // conversation, the first.
        (Some(claimed), Observation::Continued) if !writer.observed => Some(claimed.clone()),
        (Some(_), _) => {
            return Ok(ConversationContinuationClaim::ClaimsAnother);
        }
        // A continuation of a conversation the record does not keep (its
        // observation was never recorded, or an older runtime rewrote the
        // record without it) is not a first observation.
        (None, Observation::Continued) => {
            return Ok(ConversationContinuationClaim::NotManaged);
        }
        (None, Observation::First) => None,
    };
    let first = continued_from.is_none();
    let mut claim = ManagedConversationWriterClaim {
        schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
        conversation_identity: observed.clone(),
        owner: writer.owner.clone(),
        continued_from,
        handoff: None,
        observed: first,
    };
    claim.schema_version = claim.required_schema_version();
    if !first {
        admission.write_claim(claim)?;
        return Ok(ConversationContinuationClaim::Claimed);
    }
    // A new observed claim first drops those whose owners are gone, so the
    // observed file holds no more than the sessions that still run.
    admission.prune_released_observations()?;
    if !record_first_observation(&directory, &writer.owner, observed, || {
        admission.write_claim(claim)
    })? {
        return Ok(ConversationContinuationClaim::NotManaged);
    }
    Ok(ConversationContinuationClaim::Claimed)
}

/// A session whose create record still holds its writer claim.
struct LiveWriter {
    owner: ManagedConversationWriterOwner,
    /// The conversation its record claims: the create's, or the one its Host
    /// observed first. `None` for a fresh session not yet observed.
    conversation: Option<ProviderConversationIdentitySeed>,
    /// `conversation` is an observation, not the create's.
    observed: bool,
}

fn live_writer(
    directory: &Path,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<LiveWriter>, String> {
    let record_key = logical_key(workspace_id, session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    if !private_path_exists(&shard_path)? {
        return Ok(None);
    }
    let _lock = acquire_shard_lock(&lock_path)?;
    let shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get(&record_key) else {
        return Ok(None);
    };
    if record.workspace_id != workspace_id || record.session_id != session_id {
        return Err(
            "hmux_managed_create_ledger_invalid: continued writer identity changed".to_string(),
        );
    }
    if conversation_writer_is_released(record) {
        return Ok(None);
    }
    Ok(Some(LiveWriter {
        owner: ManagedConversationWriterOwner {
            workspace_id: record.workspace_id.clone(),
            session_id: record.session_id.clone(),
            idempotency_key: record.idempotency_key.clone(),
            request_digest: record.request_digest.clone(),
        },
        conversation: record.claimed_conversation().cloned(),
        observed: record.conversation_identity.is_none(),
    }))
}

/// Keep `observed` on the record of the exact live generation `owner`, whose
/// create named no conversation, after `write_claim` claimed it; both happen
/// under the record's shard lock. The claim comes first: a record that keeps
/// an observation always had its claim, while a claim whose record lost the
/// observation is what an older runtime's rewrite leaves anyway. It is set
/// once: whether the record now keeps this observation.
fn record_first_observation(
    directory: &Path,
    owner: &ManagedConversationWriterOwner,
    observed: &ProviderConversationIdentitySeed,
    write_claim: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let record_key = logical_key(&owner.workspace_id, &owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get_mut(&record_key) else {
        return Ok(false);
    };
    if record.idempotency_key != owner.idempotency_key
        || record.request_digest != owner.request_digest
        || record.conversation_identity.is_some()
        || conversation_writer_is_released(record)
        || record
            .observed_conversation_identity
            .as_ref()
            .is_some_and(|existing| existing != observed)
    {
        return Ok(false);
    }
    write_claim()?;
    if record.observed_conversation_identity.is_none() {
        record.observed_conversation_identity = Some(observed.clone());
        write_shard(directory, &shard_path, &shard)?;
    }
    Ok(true)
}
