//! Which sessions here run, or last ran, one exact provider
//! conversation. A live Host says which one it runs, and an exited session's
//! record keeps the one its Host verified last. A Host that died with its
//! provider left nothing to say, so that session is reported as unknown.

use crate::{
    ClientError, LocalSessionCatalog, ProviderConversationIdentityDescriptor, SessionDescriptor,
    SessionHealth, SessionSelector, inspect_local_sessions,
};
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionConversationMatch {
    This,
    Another,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSession {
    pub session_id: String,
    pub workspace_id: String,
    pub health: SessionHealth,
    pub conversation: SessionConversationMatch,
}

/// Every session of `provider_id` in `descriptors`, with what is known of its
/// conversation. A Host or a record not reached within `total_budget` is
/// unknown too, so a caller never reads its silence as another conversation.
#[must_use]
pub fn sessions_of_conversation(
    catalog: &LocalSessionCatalog,
    descriptors: Vec<SessionDescriptor>,
    provider_id: &str,
    conversation_id: &str,
    maximum_workers: usize,
    total_budget: Duration,
) -> Vec<ConversationSession> {
    let candidates = descriptors
        .into_iter()
        .filter(|session| session.provider_id == provider_id)
        .collect();
    let started = Instant::now();
    inspect_local_sessions(catalog, candidates, maximum_workers, total_budget)
        .into_iter()
        .map(|inspection| {
            let identity = if inspection.health == SessionHealth::Exited {
                (started.elapsed() < total_budget)
                    .then(|| exited_conversation(catalog, &inspection.descriptor).ok())
                    .flatten()
                    .flatten()
            } else {
                inspection
                    .provider_conversation_identity
                    .map(|identity| *identity)
            };
            let conversation = match identity {
                None => SessionConversationMatch::Unknown,
                Some(identity)
                    if identity.provider_id == provider_id
                        && identity.conversation_id == conversation_id =>
                {
                    SessionConversationMatch::This
                }
                Some(_) => SessionConversationMatch::Another,
            };
            ConversationSession {
                session_id: inspection.descriptor.session_id,
                workspace_id: inspection.descriptor.workspace_id,
                health: inspection.health,
                conversation,
            }
        })
        .collect()
}

/// The conversation the exited generation `descriptor` names last had, as its
/// Host recorded it with the exit. `None` when that record names none; an error
/// when the record can't be read any more.
pub(crate) fn exited_conversation(
    catalog: &LocalSessionCatalog,
    descriptor: &SessionDescriptor,
) -> Result<Option<ProviderConversationIdentityDescriptor>, ClientError> {
    Ok(exited_session(catalog, descriptor)?.exited_conversation_identity())
}

/// The record of the exited generation `descriptor` names; an error when it
/// can't be read any more.
pub(crate) fn exited_session(
    catalog: &LocalSessionCatalog,
    descriptor: &SessionDescriptor,
) -> Result<crate::LocalSession, ClientError> {
    let session = catalog.open(&SessionSelector::new(
        descriptor.session_id.clone(),
        Some(descriptor.workspace_id.clone()),
    ))?;
    if !session.descriptor().same_generation(descriptor) {
        return Err(ClientError::transport(
            "hmux_identity_mismatch",
            "the session's record is another generation's now",
        ));
    }
    Ok(session)
}
