//! A person can give one command a value before the agent asks for it.
//! Only the holder knows whether a value still exists.
use super::*;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Preview {
    Offer(Target),
    Answer(CardRef),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Target {
    conversation: ResourceId,
    agent_id: AgentIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SendFirst {
    target: Target,
    label: String,
    value: Secret,
}

pub(super) fn declined(reason: SecretRefusal) -> Value {
    let reason = json!(reason);
    let reason = reason.as_str().unwrap_or("unsupported");
    json!({"schemaVersion":1,"refused":{"refused":format!("secret.{reason}")}})
}

async fn resolve(state: &ServiceState, target: &Target) -> Option<(AgentRef, String)> {
    let claim = CallerAgentClaimV1 {
        agent_id: Some(target.agent_id.clone()),
        session: None,
    };
    let sender = notices::resolve(state, &claim).await?;
    let agent = agent_ref(&sender).ok()?;
    if !here(state, &agent).await.ok()? || !protocol::agent_ok(&sender.name) {
        return None;
    }
    let root = session_root(state, &sender).await.ok()?;
    #[cfg(test)]
    if secrets(state).test().parents.is_some() {
        return Some((agent, sender.name));
    }
    let live = tokio::task::spawn_blocking(move || {
        hmux_client::exact_local_process_generation(root.process_id).ok() == Some(root)
    })
    .await
    .ok()?;
    live.then_some((agent, sender.name))
}

pub(super) async fn preview(
    state: &ServiceState,
    check: Preview,
) -> Result<Value, BackendDispatchError> {
    let (opened, home) = opened(state, None).await?;
    let (agent, name) = match check {
        Preview::Offer(target) => {
            let Some((agent, name)) = resolve(state, &target).await else {
                return Ok(declined(SecretRefusal::TargetUnavailable));
            };
            if !opened
                .direct_with(home, agent.clone(), target.conversation)
                .await
                .map_err(personal_error)?
            {
                return Ok(declined(SecretRefusal::TargetUnavailable));
            }
            (agent, Some(name))
        }
        Preview::Answer(card) => {
            let Some(card) = opened
                .secret_card(&home, card.conversation, card.seq)
                .await
                .map_err(personal_error)?
                .filter(|card| card.open)
            else {
                return Ok(declined(SecretRefusal::SettledCard));
            };
            (card.agent, None)
        }
    };
    if !Secrets::room(&secrets(state).0.kept().0, &agent) {
        return Ok(declined(SecretRefusal::NoRoom));
    }
    Ok(json!({"schemaVersion":1,"ready":true,"agent":name}))
}

pub(super) async fn give(
    state: &ServiceState,
    give: SendFirst,
    request_id: &str,
) -> Result<Value, BackendDispatchError> {
    let SendFirst {
        target,
        label,
        value,
    } = give;
    if !protocol::value_ok(value.text().as_bytes())
        || label.trim() != label
        || !protocol::label_ok(&label)
        || value.text() == label
        || dure_team::redact::holds_known_key(&label)
    {
        return Ok(declined(SecretRefusal::InvalidInput));
    }
    let (opened, home) = opened(state, None).await?;
    let Some((agent, _)) = resolve(state, &target).await else {
        return Ok(declined(SecretRefusal::TargetUnavailable));
    };
    let conversation = target.conversation;
    let accepted = |seq: u64| json!({"schemaVersion":1,"accepted":{"submissionId":request_id,"conversation":conversation,"seq":seq}});
    let id = submission_id("offer", request_id)?;
    let holder = secrets(state);
    // One transport retry can acknowledge its own still-live submission.
    // Nothing derived from the value survives to recognize it later.
    {
        let (kept, _) = holder.0.kept();
        if let Some(it) = kept
            .iter()
            .find(|it| matches!(&it.purpose,Purpose::Offered(client) if client==&id))
        {
            return Ok(
                if it.agent == agent
                    && it.conversation == conversation
                    && it.label == label
                    && matches!(&it.state,Holding::Ready(original) if value.text()==original.text())
                {
                    accepted(it.seq)
                } else {
                    declined(SecretRefusal::SettledCard)
                },
            );
        }
    }
    let reserve = holder.clone();
    let slot = opened
        .offer_secret(
            home,
            agent.clone(),
            conversation.clone(),
            id,
            label.clone(),
            move |message| {
                reserve.reserve(Given {
                    message: message.id.clone(),
                    conversation: message.conversation.clone(),
                    seq: message.seq,
                    agent,
                    label,
                    purpose: Purpose::Offered(message.client_id.clone()),
                    given_at_ms: 0,
                    until_ms: 0,
                    state: Holding::Pending,
                })
            },
        )
        .await
        .map_err(personal_error)?;
    let slot = match slot {
        Ok(slot) => slot,
        Err(reason) => return Ok(declined(reason)),
    };
    let seq = slot.seq;
    let held = holder.accept(slot, value);
    state.phone_hub.personal_progress.invalidate();
    Ok(if held.is_some_and(|card| card["state"] == "held") {
        accepted(seq)
    } else {
        declined(SecretRefusal::SettledCard)
    })
}

pub(super) async fn read(
    state: &ServiceState,
    card: CardRef,
) -> Result<Value, BackendDispatchError> {
    let (opened, _) = opened(state, None).await?;
    let status = secrets(state)
        .0
        .kept()
        .0
        .iter()
        .find(|it| it.is(&card.conversation, card.seq))
        .and_then(Given::status);
    let message = opened
        .authored_message(card.conversation, card.seq)
        .await
        .map_err(personal_error)?
        .ok_or_else(|| refused("not_a_card"))?;
    let record = opened
        .secret_offer(message.id)
        .await
        .map_err(personal_error)?
        .ok_or_else(|| refused("not_a_card"))?;
    let status = match record.used_at_ms {
        Some(at) => Some(card_status(
            card.seq,
            message.created_at_ms,
            Some((Ended::Used, at)),
        )),
        None => status,
    };
    Ok(json!({
        "schemaVersion": 1,
        "offer": {"label": record.label, "source": record.source, "command": record.command},
        "cards": status.into_iter().collect::<Vec<_>>()
    }))
}
