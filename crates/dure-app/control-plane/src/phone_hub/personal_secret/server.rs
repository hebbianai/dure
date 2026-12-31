//! One desktop answer to a server's own Work request. The app sends the
//! statement it displayed, never a destination for this backend to dial.
use super::*;
use dure_team::ask::{ServerAction, ServerCard};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    generation: String,
    card: ServerCard,
    action: ServerAction<Secret>,
}

#[derive(Clone, Copy)]
pub(super) struct Preview<'a> {
    pub(super) card: &'a ServerCard,
    generation: &'a str,
    current: &'a str,
    latest_start_ms: Option<i64>,
}

impl Preview<'_> {
    /// Called under the holder lock, both on reservation and on take-back.
    pub(super) fn allows(self, now_ms: i64, given: &Given) -> bool {
        self.latest_start_ms.is_some_and(|limit| now_ms <= limit) && self.matches(given)
    }

    fn matches(self, given: &Given) -> bool {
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

pub(super) async fn dispatch(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let Request {
        schema_version,
        generation,
        card,
        action,
    } = Request::deserialize(body).map_err(|_| invalid("request"))?;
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
    let changed = || refused("preview_changed");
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
    let mut ready = false;
    match action {
        ServerAction::Inspect {} => {
            if actual.open {
                local().await?;
                ready = true;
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
                answer::From::Server(shown),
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
                            value.text()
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
        if ready && live.is_none() && !Secrets::room(&kept, &card.agent) {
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
    Ok(
        json!({ "schemaVersion": 1, "ready": ready && cards.is_empty(), "held": cards.first(), "nowMs":now_ms }),
    )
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
