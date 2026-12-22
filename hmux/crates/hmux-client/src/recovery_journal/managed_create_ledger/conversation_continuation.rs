//! A managed provider names the conversation it writes once it runs, and can
//! continue past it (Claude's `/clear`, or a resume that starts a new session
//! id). Its Host verifies each; the ledger then records the same generation
//! as the conversation's writer, so no other create can start a second writer
//! of it while this one runs.
//!
//! A session whose create named a conversation claimed it at admission, and
//! claims each one its provider continues into. One whose create named none
//! claims the conversation its Host currently observes: its create record
//! keeps that observation, the claim lives in the observed file beside the
//! ordinary claims, and switching to another conversation replaces that claim
//! so the observed file holds at most one entry per running session. That is
//! what lets a later rehost of this session or an older record be ordered
//! against a newer session of the same conversation, and what lets retiring
//! the record find and drop its observed claim.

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
            let superseded = if claim.observed && writer.conversation.as_ref() != Some(observed) {
                record_observed_conversation(&directory, &writer.owner, observed, || Ok(()))?
                    .and_then(|previous| previous)
            } else {
                None
            };
            drop(admission);
            if let Some(previous) = superseded {
                forget_superseded_observation(&directory, &previous);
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
    let continued_from = match (&writer.conversation, writer.observed, observation) {
        (Some(claimed), false, _) if claimed == observed => {
            return Ok(ConversationContinuationClaim::Held);
        }
        // A create that named its conversation claims only what its provider
        // reports continuing from it.
        (Some(claimed), false, Observation::Continued) => Some(claimed.clone()),
        (Some(_), false, Observation::First) => {
            return Ok(ConversationContinuationClaim::ClaimsAnother);
        }
        // A fresh session holds whichever conversation it currently runs,
        // replacing any earlier observed claim so the observed file stays
        // bounded to at most one entry per running session (#3454).
        (_, true, _) => None,
        (None, false, _) => {
            return Ok(ConversationContinuationClaim::NotManaged);
        }
    };
    let observed_claim = continued_from.is_none();
    let mut claim = ManagedConversationWriterClaim {
        schema_version: CONVERSATION_WRITER_SCHEMA_VERSION,
        conversation_identity: observed.clone(),
        owner: writer.owner.clone(),
        continued_from,
        handoff: None,
        observed: observed_claim,
    };
    claim.schema_version = claim.required_schema_version();
    if !observed_claim {
        admission.write_claim(claim)?;
        return Ok(ConversationContinuationClaim::Claimed);
    }
    // A new observed claim first drops those whose owners are gone, so the
    // observed file holds no more than the sessions that still run.
    admission.prune_released_observations()?;
    let Some(previous) =
        record_observed_conversation(&directory, &writer.owner, observed, || {
            admission.write_claim(claim)
        })?
    else {
        return Ok(ConversationContinuationClaim::NotManaged);
    };
    drop(admission);
    if let Some(previous) = previous {
        forget_superseded_observation(&directory, &previous);
    }
    Ok(ConversationContinuationClaim::Claimed)
}

/// A session whose create record still holds its writer claim.
struct LiveWriter {
    owner: ManagedConversationWriterOwner,
    /// The conversation its record claims: the create's, or the one its Host
    /// observed most recently. `None` for a fresh session not yet observed.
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
/// observation is what an older runtime's rewrite leaves anyway. Returns
/// `None` if the owner is no longer a live fresh generation, otherwise
/// `Some(previous)` with any superseded observation whose claim should be
/// pruned once the caller releases the new conversation's shard lock.
fn record_observed_conversation(
    directory: &Path,
    owner: &ManagedConversationWriterOwner,
    observed: &ProviderConversationIdentitySeed,
    write_claim: impl FnOnce() -> Result<(), String>,
) -> Result<Option<Option<ProviderConversationIdentitySeed>>, String> {
    let record_key = logical_key(&owner.workspace_id, &owner.session_id);
    let (lock_path, shard_path) = shard_paths(directory, &record_key)?;
    let _lock = acquire_shard_lock(&lock_path)?;
    let mut shard = read_shard_or_default(&shard_path)?;
    validate_shard(&shard, shard_index(&record_key)?)?;
    let Some(record) = shard.records.get_mut(&record_key) else {
        return Ok(None);
    };
    if record.idempotency_key != owner.idempotency_key
        || record.request_digest != owner.request_digest
        || record.conversation_identity.is_some()
        || conversation_writer_is_released(record)
    {
        return Ok(None);
    }
    write_claim()?;
    let previous = if record.observed_conversation_identity.as_ref() != Some(observed) {
        let previous =
            record.set_observed_conversation(observed.clone(), next_observed_conversation_order());
        write_shard(directory, &shard_path, &shard)?;
        previous
    } else {
        None
    };
    Ok(Some(previous))
}
