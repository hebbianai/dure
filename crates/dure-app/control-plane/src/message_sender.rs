//! Who a tracked message, or an answer to a Decision, is sent for. The
//! sending CLI names the Hmux Session it runs in, the sender's own `--from`
//! label and its `--replaces` key; the backend resolves that Session to its
//! one bound Agent and records the Agent on the Message or answer. Only an
//! Agent resolved this way lets a later exact repeat, or the next Message of
//! the same replace key, take over the Message's wake
//! (`InteractionRecord::supersedes`). An answer replaces nothing, so its
//! sender takes no key. Neither is an authenticated identity: the Session is
//! whatever the CLI's environment names, as for the `dure send` header, so
//! the sender grants no authority.
use agent_orchestration::contract::AnswerDecisionRequest;
use agent_orchestration::domain::{InteractionSender, SenderAgentRef};
use serde::Deserialize;
use serde_json::Value;

use crate::agent_runtime_session_lookup::session_agent;
use crate::{BackendDispatchError, ServiceState, valid_token};

/// What the sending CLI reports about itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MessageSenderClaimV1 {
    #[serde(default)]
    session: Option<SenderSessionV1>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    replace_key: Option<String>,
}

impl MessageSenderClaimV1 {
    /// A sender this backend names itself, by `label` alone.
    pub(crate) fn labelled(label: String) -> Self {
        Self {
            session: None,
            label: Some(label),
            replace_key: None,
        }
    }
}

/// The exact Hmux Session the sending CLI runs in, from its environment.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SenderSessionV1 {
    session_id: String,
    workspace_id: String,
}

/// The sender to record. A Session that no single Agent's binding names, or
/// a store that cannot say, records no Agent: the message is still sent, and
/// its sender is the label and replace key alone, which replace nothing, or
/// unknown.
pub(crate) async fn resolve(
    state: &ServiceState,
    claim: Option<MessageSenderClaimV1>,
) -> Result<Option<InteractionSender>, BackendDispatchError> {
    let Some(claim) = claim else {
        return Ok(None);
    };
    let invalid = || BackendDispatchError::terminal("orchestration_request_invalid");
    let agent = match &claim.session {
        Some(session) if valid_token(&session.session_id) && valid_token(&session.workspace_id) => {
            sender_agent(state, session).await
        }
        Some(_) => return Err(invalid()),
        None => None,
    };
    if agent.is_none() && claim.label.is_none() && claim.replace_key.is_none() {
        return Ok(None);
    }
    let sender = InteractionSender {
        agent,
        label: claim.label,
        replace_key: claim.replace_key,
    };
    sender.validate().map_err(|_| invalid())?;
    Ok(Some(sender))
}

/// `interaction.answer`'s request with its sender resolved. The body is the
/// domain request, whose own fields are closed, and beside them the claim of
/// the answering process, if it sent one.
pub(crate) async fn answer_request(
    state: &ServiceState,
    body: Value,
) -> Result<AnswerDecisionRequest, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("orchestration_request_invalid");
    let Value::Object(mut fields) = body else {
        return Err(invalid());
    };
    let claim = fields
        .remove("sender")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| invalid())?;
    let mut request: AnswerDecisionRequest =
        serde_json::from_value(Value::Object(fields)).map_err(|_| invalid())?;
    request.sender = resolve(state, claim).await?;
    Ok(request)
}

async fn sender_agent(state: &ServiceState, session: &SenderSessionV1) -> Option<SenderAgentRef> {
    let agent_id = session_agent(state, &session.session_id, &session.workspace_id).await?;
    SenderAgentRef::new(agent_id.as_str()).ok()
}
