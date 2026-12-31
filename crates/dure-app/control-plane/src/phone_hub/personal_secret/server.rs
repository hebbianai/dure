//! A desktop answer or offer for a server's own agent. The app sends the
//! statement it displayed, never a destination for this backend to dial.
use super::*;
use dure_app::{DomainStore as _, is_agent_bootstrap_project};
use dure_team::ask::{ServerAction, ServerCard};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    generation: String,
    card: ServerCard,
    action: ServerAction<Secret>,
    kept: Option<Kept>,
}

#[derive(Clone, Copy)]
pub(super) struct Preview<'a> {
    pub(super) card: &'a ServerCard,
    generation: &'a str,
    current: &'a str,
    pub(super) latest_start_ms: Option<i64>,
}

impl Preview<'_> {
    /// Called under the holder lock, both on reservation and on take-back.
    pub(super) fn matches(self, given: &Given) -> bool {
        let card = self.card;
        self.generation == self.current
            && given.is(&card.conversation, card.seq)
            && given.message == card.message
            && given.agent == card.agent
            && given.label == card.label
            && matches!(&given.purpose, Purpose::Asked { name, command, folder }
                if name == &card.name && command == &card.command && folder == &card.folder)
    }
}

fn changed() -> BackendDispatchError {
    refused("preview_changed")
}

pub(super) async fn dispatch(
    state: &ServiceState,
    body: &Value,
    keeps: bool,
) -> Result<Value, BackendDispatchError> {
    if keeps && body.get("card").is_none() {
        return offer_or_revoke(state, body).await;
    }
    let Request {
        schema_version,
        generation,
        card,
        action,
        kept,
    } = Request::deserialize(body).map_err(|_| invalid("request"))?;
    if kept.is_some() && !(keeps && matches!(action, ServerAction::Give { .. })) {
        return Err(invalid("request"));
    }
    let shown = Preview {
        card: &card,
        generation: &generation,
        current: &state.descriptor.generation,
        latest_start_ms: match &action {
            ServerAction::Give {
                latest_start_ms, ..
            } => Some(*latest_start_ms),
            _ => None,
        },
    };
    if schema_version != 1 || shown.current != shown.generation {
        return Err(changed());
    }
    let (opened, home) = opened(state, None).await?;
    let actual = opened
        .secret_card(&home, card.conversation.clone(), card.seq)
        .await
        .map_err(personal_error)?
        .ok_or_else(changed)?;
    if actual.message != card.message
        || actual.agent != card.agent
        || actual.label != card.label
        || actual.name != card.name
        || actual.command != card.command
        || actual.folder != card.folder
    {
        return Err(changed());
    }
    let holder = secrets(state);
    let target = offer::Target {
        conversation: card.conversation.clone(),
        agent_id: AgentIdV1::new(card.agent.as_str()).map_err(|_| changed())?,
    };
    let local = async || {
        offer::direct(state, &opened, &home, &target)
            .await?
            .filter(|(agent, _)| agent == &card.agent)
            .ok_or_else(changed)
    };
    let mut ready = None;
    match action {
        ServerAction::Inspect {} => {
            if actual.open {
                ready = Some(local().await?.1);
            }
        }
        ServerAction::Give {
            submission_id,
            value,
            ..
        } => {
            if !protocol::value_ok(value.text().as_bytes()) {
                return Err(invalid("value"));
            }
            local().await?;
            let entry = kept.as_ref().and_then(|it| it.entry.clone());
            let id = submission_id_for(&card, &submission_id)?;
            let result = answer::stage(
                state,
                &opened,
                &home,
                CardRef {
                    conversation: card.conversation.clone(),
                    seq: card.seq,
                },
                id,
                answer::From::Server(shown, kept),
            )
            .await?;
            match result {
                answer::Answer::New(slot) => {
                    #[cfg(test)]
                    holder.pause(|test| test.pause_install.take()).await;
                    local().await?;
                    holder.accept(slot, value).ok_or_else(changed)?;
                }
                answer::Answer::Known
                    if matches!(
                        holder.repeat(
                            &card.conversation,
                            card.seq,
                            card.agent.as_str(),
                            None,
                            None,
                            (value.text(), entry.as_ref())
                        ),
                        Repeat::Same
                    ) => {}
                answer::Answer::Refused(SecretRefusal::NoRoom) => {
                    return Ok(offer::declined(SecretRefusal::NoRoom));
                }
                _ => return Err(changed()),
            }
        }
        ServerAction::TakeBack {} => {
            let receipt = {
                let (mut kept, now) = holder.0.kept();
                kept.iter_mut()
                    .find(|it| shown.matches(it) && it.active())
                    .map(|it| it.end(Ended::TakenBack, now))
            };
            if let Some(receipt) = receipt {
                state.phone_hub.personal_progress.invalidate();
                receipt.saved().await?;
            } else if actual.open {
                // A delayed submission can still reserve this card. An
                // empty slot is not confirmation of a successful take-back.
                return Err(refused("given_already"));
            }
        }
    }
    let (live, now_ms) = {
        let (kept, now_ms) = holder.0.kept();
        let held = kept.iter().find(|it| it.is(&card.conversation, card.seq));
        if held.is_some_and(|it| !shown.matches(it)) {
            return Err(changed());
        }
        // The conversation can announce a committed answer before its value
        // is installed. Never report a transient slot as an empty card.
        let live = held
            .map(|it| it.status().ok_or_else(|| refused("given_already")))
            .transpose()?;
        if ready.is_some() && live.is_none() && !Secrets::room(&kept, &card.agent) {
            return Ok(offer::declined(SecretRefusal::NoRoom));
        }
        (live, now_ms)
    };
    let cards = with_releases(
        &opened,
        card.conversation,
        Some(card.seq),
        live.into_iter().collect(),
    )
    .await?;
    let mut reply = json!({ "schemaVersion": 1, "ready": ready.is_some() && cards.is_empty(), "held": cards.first(), "nowMs":now_ms });
    if keeps
        && cards.is_empty()
        && let Some(name) = ready
    {
        reply["agentName"] = json!(name);
        reply["project"] = json!(project(state, &card.agent).await);
    }
    Ok(reply)
}

fn submission_id_for(card: &ServerCard, id: &ClientId) -> Result<ClientId, BackendDispatchError> {
    submission_id(
        "server",
        &format!(
            "{}:{}:{}",
            card.conversation.as_str(),
            card.seq,
            id.as_str()
        ),
    )
}

/// Match the desktop's registered project folder, not the command's working
/// directory. A bootstrap project can span unrelated agents, so use this
/// agent's own checkout, as for the names in the phone's list.
pub(super) async fn project(state: &ServiceState, agent: &AgentRef) -> Option<String> {
    let agent = state
        .store
        .agent(&AgentIdV1::new(agent.as_str()).ok()?)
        .await
        .ok()??;
    let workspace = state.store.workspace(&agent.workspace_id).await.ok()??;
    let folder = if is_agent_bootstrap_project(&workspace.project_id) {
        tokio::task::spawn_blocking(move || {
            let root = std::path::PathBuf::from(workspace.root_path);
            crate::project_catalog::repository_folder(&root)
                .unwrap_or(root)
                .into_os_string()
                .into_string()
                .ok()
        })
        .await
        .ok()??
    } else {
        state
            .store
            .project(&workspace.project_id)
            .await
            .ok()??
            .root_path
    };
    dure_team::decision::check_project(&folder).ok()?;
    Some(folder)
}

pub(super) async fn check_project(
    state: &ServiceState,
    agent: &AgentRef,
    expected: Option<String>,
) -> Result<(), BackendDispatchError> {
    // A moved agent must not collect a value the person gave for another project.
    if expected.is_some() && project(state, agent).await != expected {
        return Err(refused("settled"));
    }
    Ok(())
}

pub(super) fn offer_id(id: &str) -> Result<ClientId, BackendDispatchError> {
    submission_id("offer", &format!("server:{id}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckOffer {
    target: offer::Target,
    submission_id: ClientId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OfferOrRevoke {
    schema_version: u16,
    generation: String,
    preview: Option<offer::Target>,
    send_first: Option<offer::SendFirst>,
    submission_id: Option<ClientId>,
    latest_start_ms: Option<i64>,
    kept: Option<Kept>,
    check_offer: Option<CheckOffer>,
    offer: Option<offer::Read>,
    take_back: Option<CardRef>,
    end_kept: Option<EntryId>,
}

/// Only operations on an offer and revocation by ID. An offer
/// reference alone must never be enough to take back an answered request.
async fn offer_or_revoke(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request = OfferOrRevoke::deserialize(body).map_err(|_| invalid("request"))?;
    if request.schema_version != 1 || state.descriptor.generation != request.generation {
        return Err(changed());
    }
    let actions = [
        request.preview.is_some(),
        request.send_first.is_some(),
        request.check_offer.is_some(),
        request.offer.is_some(),
        request.take_back.is_some(),
        request.end_kept.is_some(),
    ];
    if actions.into_iter().filter(|a| *a).count() != 1 {
        return Err(invalid("request"));
    }
    if let Some(give) = request.send_first {
        let (Some(id), Some(limit), Some(kept)) =
            (request.submission_id, request.latest_start_ms, request.kept)
        else {
            return Err(invalid("request"));
        };
        return offer::give(state, give, Some(kept), id.as_str(), Some(limit)).await;
    }
    if request.submission_id.is_some()
        || request.latest_start_ms.is_some()
        || request.kept.is_some()
    {
        return Err(invalid("request"));
    }
    if let Some(entry) = request.end_kept {
        return end_kept(state, entry).await;
    }
    if let Some(target) = request.preview {
        let agent = AgentRef::new(target.agent_id.as_str()).map_err(|_| invalid("agent"))?;
        let mut reply = offer::preview(state, offer::Preview::Offer(target), false).await?;
        if reply["ready"] == true {
            reply["project"] = json!(project(state, &agent).await);
        }
        return Ok(reply);
    }
    if let Some(check) = request.check_offer {
        let (opened, home) = opened(state, None).await?;
        let agent = AgentRef::new(check.target.agent_id.as_str()).map_err(|_| invalid("agent"))?;
        let client = offer_id(check.submission_id.as_str())?;
        let seq = opened
            .offered_seq(home, agent, check.target.conversation, client)
            .await
            .map_err(personal_error)?;
        return Ok(json!({"schemaVersion":1, "seq":seq, "nowMs":secrets(state).0.now_ms()}));
    }
    if let Some(read) = request.offer {
        let mut reply = offer::read(state, read).await?;
        reply["nowMs"] = json!(secrets(state).0.now_ms());
        // Reserve half the fixed frame for the backend descriptor and
        // envelope. Only omit whole commands, oldest first.
        let offer = &mut reply["offer"];
        if let Some(uses) = offer.get_mut("uses").and_then(Value::as_array_mut) {
            let mut left = dure_backend_client::SERVER_FRAME / 2;
            let mut omitted = uses.len();
            for item in uses.iter().rev() {
                let length = serde_json::to_vec(item)
                    .map_err(|_| invalid("offer"))?
                    .len()
                    + 1;
                if length > left {
                    break;
                }
                left -= length;
                omitted -= 1;
            }
            uses.drain(..omitted);
            offer["earlier"] = json!(
                offer["earlier"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_add(omitted as u64)
            );
        }
        return Ok(reply);
    }
    let card = request.take_back.ok_or_else(|| invalid("request"))?;
    let receipt = {
        let (mut kept, now) = secrets(state).0.kept();
        kept.iter_mut()
            .find(|it| {
                it.is(&card.conversation, card.seq)
                    && matches!(it.purpose, Purpose::Offered)
                    && (it.active() || matches!(it.state, Holding::Ended(Ended::TakenBack, _)))
            })
            .ok_or_else(|| refused("not_a_card"))?
            .end(Ended::TakenBack, now)
    };
    state.phone_hub.personal_progress.invalidate();
    Ok(json!({"schemaVersion":1,"takenBack":receipt.saved().await?}))
}
