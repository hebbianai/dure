//! A person can give an agent a value before the agent asks for it.
//! Only the holder knows whether a value still exists.
use super::*;
use crate::team::Offered;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Preview {
    Offer(Target),
    Answer(CardRef),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Target {
    pub(super) conversation: ResourceId,
    pub(super) agent_id: AgentIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SendFirst {
    target: Target,
    label: String,
    value: Secret,
    pub(super) deadline_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Read {
    conversation: ResourceId,
    seq: u64,
    #[serde(default)]
    pub(super) until: bool,
}

pub(super) fn declined(reason: SecretRefusal) -> Value {
    let reason = json!(reason);
    let reason = reason.as_str().unwrap_or("unsupported");
    json!({"schemaVersion":1,"refused":{"refused":format!("secret.{reason}")}})
}

pub(super) async fn resolve(state: &ServiceState, target: &Target) -> Option<(AgentRef, String)> {
    let claim = CallerAgentClaimV1 {
        agent_id: Some(target.agent_id.clone()),
        session: None,
    };
    let sender = notices::resolve(state, &claim).await?;
    let agent = agent_ref(&sender).ok()?;
    if !here(state, &agent).await.ok()? || !protocol::agent_ok(&sender.name) {
        return None;
    }
    let root = session_root(state, &sender.agent_id).await.ok()?;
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

pub(super) async fn direct(
    state: &ServiceState,
    opened: &crate::team::Opened,
    home: &dure_team::id::HomeId,
    target: &Target,
) -> Result<Option<(AgentRef, String)>, BackendDispatchError> {
    let Some(resolved) = resolve(state, target).await else {
        return Ok(None);
    };
    Ok(opened
        .direct_with(
            home.clone(),
            resolved.0.clone(),
            target.conversation.clone(),
        )
        .await
        .map_err(personal_error)?
        .then_some(resolved))
}

pub(super) async fn preview(
    state: &ServiceState,
    check: Preview,
    kept: bool,
) -> Result<Value, BackendDispatchError> {
    let (opened, home) = opened(state, None).await?;
    let (agent, name) = match check {
        Preview::Offer(target) => {
            let Some((agent, name)) = direct(state, &opened, &home, &target).await? else {
                return Ok(declined(SecretRefusal::TargetUnavailable));
            };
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
    let mut ready =
        json!({"schemaVersion":1,"ready":true,"agent":name,"nowMs":secrets(state).0.now_ms()});
    if kept {
        let recorded = recorded_project(state, &agent).await;
        ready["agentName"] = json!(recorded.as_ref().map(|(name, _)| name));
        ready["project"] = json!(recorded.map(|(_, project)| project));
    }
    Ok(ready)
}

pub(super) fn valid(label: &str, value: &str) -> bool {
    protocol::value_ok(value.as_bytes())
        && label.trim() == label
        && protocol::label_ok(label)
        && value != label
        && !dure_team::redact::holds_known_key(label)
}

pub(super) async fn give(
    state: &ServiceState,
    give: SendFirst,
    kept: Option<Kept>,
    request_id: &str,
    latest_start_ms: Option<i64>,
) -> Result<Value, BackendDispatchError> {
    let SendFirst {
        target,
        label,
        value,
        deadline_ms,
    } = give;
    if !valid(&label, value.text()) {
        return Ok(declined(SecretRefusal::InvalidInput));
    }
    let (opened, home) = opened(state, None).await?;
    let agent = resolve(state, &target).await.map(|(agent, _)| agent);
    let origin = match &agent {
        Some(agent) => match origin(state, agent, kept, latest_start_ms).await {
            Ok(origin) => origin,
            Err(reason) => return Ok(declined(reason)),
        },
        None if kept.is_some() => return Ok(declined(SecretRefusal::TargetUnavailable)),
        None => Origin::default(),
    };
    let entry = origin.entry.clone();
    let conversation = target.conversation;
    let accepted = |seq: u64| {
        json!({
            "schemaVersion":1,
            "accepted":{"submissionId":request_id,"conversation":conversation,"seq":seq}
        })
    };
    let unknown = |seq: u64| {
        json!({
            "schemaVersion":1, "unconfirmed":{"conversation":conversation,"seq":seq}
        })
    };
    let holder = secrets(state);
    let slot = stage(
        holder,
        &opened,
        home,
        Post {
            agent,
            conversation: conversation.clone(),
            id: submission_id(
                if latest_start_ms.is_some() {
                    "server-offer"
                } else {
                    "offer"
                },
                request_id,
            )?,
            label: label.clone(),
            source: protocol::Source::Computer {},
            deadline_ms,
            origin,
        },
    )
    .await?;
    let slot = match slot {
        Offered::New(slot) => slot,
        Offered::Refused(reason) => return Ok(declined(reason)),
        Offered::Known(seq) => {
            return Ok(
                match holder.repeat(
                    &conversation,
                    seq,
                    target.agent_id.as_str(),
                    Some(&label),
                    deadline_ms,
                    (value.text(), entry.as_ref()),
                ) {
                    Repeat::Pending | Repeat::Gone => unknown(seq),
                    Repeat::Same => accepted(seq),
                    Repeat::Different => declined(SecretRefusal::SettledCard),
                },
            );
        }
    };
    let seq = slot.seq;
    // Removal before reservation could not see this slot. After
    // reservation it ends even a pending slot under the holder lock.
    if super::super::personal_ops::removed(state, &target.agent_id).await? {
        return Ok(unknown(seq));
    }
    let held = holder.accept(slot, value);
    state.phone_hub.personal_progress.invalidate();
    Ok(if held.is_some_and(|card| card["state"] == "held") {
        accepted(seq)
    } else {
        unknown(seq)
    })
}

pub(super) struct Post {
    pub(super) agent: Option<AgentRef>,
    pub(super) conversation: ResourceId,
    pub(super) id: ClientId,
    pub(super) label: String,
    pub(super) source: protocol::Source,
    pub(super) deadline_ms: Option<i64>,
    pub(super) origin: Origin,
}

pub(super) async fn stage(
    holder: &Secrets,
    opened: &crate::team::Opened,
    home: dure_team::id::HomeId,
    Post {
        agent,
        conversation,
        id,
        label,
        source,
        deadline_ms,
        origin,
    }: Post,
) -> Result<Offered<Slot>, BackendDispatchError> {
    #[cfg(test)]
    holder.pause(|test| test.pause_give.take()).await;
    let reserve = holder.clone();
    let record = waiting::recorder(opened);
    opened
        .offer_secret(
            home,
            agent,
            conversation,
            id.clone(),
            (label, deadline_ms),
            move |message, agent, label| {
                let phone_name = match &source {
                    protocol::Source::Computer {} => None,
                    protocol::Source::Phone { name } => Some(name.clone()),
                };
                let deadline = deadline_ms
                    .map(|at| waiting::Deadline::new(&reserve.0, at))
                    .transpose()?;
                let slot = reserve.reserve(Given {
                    message: message.id.clone(),
                    conversation: message.conversation.clone(),
                    seq: message.seq,
                    agent,
                    label: label.to_owned(),
                    source,
                    purpose: Purpose::Offered,
                    given_at_ms: 0,
                    deadline,
                    record_end: deadline.map(|_| record(message.id.clone())),
                    origin,
                    state: Holding::Pending(id),
                })?;
                Ok((slot, phone_name))
            },
        )
        .await
        .map_err(personal_error)
}

pub(super) async fn read(state: &ServiceState, card: Read) -> Result<Value, BackendDispatchError> {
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
    let mut offer = json!({"label": record.label, "source": record.source});
    let status = if let Some(wait) = record.wait {
        if !card.until {
            return Ok(json!({"schemaVersion":1,"cards":[]}));
        }
        offer["uses"] = json!(record.uses);
        offer["earlier"] = json!(record.earlier);
        timed_status(card.seq, message.created_at_ms, wait, status)
    } else {
        offer["command"] = json!(record.command);
        match record.used_at_ms {
            Some(at) => Some(card_status(
                card.seq,
                message.created_at_ms,
                Some((Ended::Used, at)),
            )),
            None => status,
        }
    };
    if let Some(name) = record.phone_name {
        offer["phoneName"] = json!(name);
    }
    Ok(json!({
        "schemaVersion": 1,
        "offer": offer,
        "cards": status.into_iter().collect::<Vec<_>>()
    }))
}
