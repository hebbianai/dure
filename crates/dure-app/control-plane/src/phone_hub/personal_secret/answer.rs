//! Reserve an asked card once. Only a committed answer can receive a value.
use super::*;
use crate::team::Opened;
use dure_team::id::HomeId;

pub(super) enum Answer {
    New(Slot),
    Known,
    Pending,
    Refused(SecretRefusal),
    Declined(Value),
}

pub(super) async fn give_value(
    state: &ServiceState,
    give: Give,
    request_id: &str,
) -> Result<Value, BackendDispatchError> {
    let text = give.value.text();
    if text.contains(['\n', '\r']) {
        return Err(invalid("value_lines"));
    }
    if !protocol::value_ok(text.as_bytes()) {
        return Err(invalid("value"));
    }
    let (opened, home) = opened(state, None).await?;
    let Give {
        conversation,
        seq,
        value,
    } = give;
    let client_id = given_client_id(&conversation, seq, request_id)?;
    Ok(
        match stage(
            state,
            &opened,
            &home,
            CardRef {
                conversation: conversation.clone(),
                seq,
            },
            None,
            client_id,
            protocol::Source::Computer {},
        )
        .await?
        {
            Answer::Pending => return Err(refused("given_already")),
            Answer::Known => {
                drop(value);
                let held = card_states(
                    state,
                    HeldIn {
                        conversation,
                        seq: Some(seq),
                    },
                )
                .await?;
                json!({ "schemaVersion": 1, "given": held.first() })
            }
            Answer::New(slot) => {
                let held = secrets(state).accept(slot, value);
                json!({ "schemaVersion": 1, "given": held })
            }
            Answer::Refused(reason) => offer::declined(reason),
            Answer::Declined(reply) => reply,
        },
    )
}

pub(super) async fn stage(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    CardRef { conversation, seq }: CardRef,
    expected: Option<&AgentRef>,
    client_id: ClientId,
    source: protocol::Source,
) -> Result<Answer, BackendDispatchError> {
    let read_card = async || {
        opened
            .secret_card(home, conversation.clone(), seq)
            .await
            .map_err(personal_error)?
            .filter(|card| expected.is_none_or(|agent| agent == &card.agent))
            .ok_or_else(|| refused("not_a_card"))
    };
    let card = read_card().await?;
    let secrets = secrets(state);
    if card.given_by.as_ref() == Some(&client_id) {
        return Ok(Answer::Known);
    }
    if !card.open && secrets.holds(&conversation, seq) {
        return Err(refused("given_already"));
    }
    if !card.open {
        return Err(refused("settled"));
    }
    // Its agent was removed while nothing withdrew the card yet.
    if expected.is_none() && !here(state, &card.agent).await? {
        if let Ok(agent) = AgentIdV1::new(card.agent.as_str()) {
            withdraw_removed(state, &agent).await?;
        }
        return Err(refused("settled"));
    }
    #[cfg(test)]
    secrets.pause_give().await;
    let given = Given {
        message: card.message,
        conversation: conversation.clone(),
        seq,
        agent: card.agent.clone(),
        label: card.label,
        source,
        purpose: Purpose::Asked {
            name: card.name,
            command: card.command,
            folder: card.folder,
        },
        given_at_ms: 0,
        deadline: None,
        record_end: None,
        state: Holding::Pending(client_id.clone()),
    };
    let slot = match secrets.reserve(given) {
        Ok(slot) => slot,
        Err(SecretRefusal::SettledCard) => {
            // A repeat can read the open question before the first answer commits.
            if secrets.0.kept().0.iter().any(|it| {
                it.is(&conversation, seq)
                    && matches!(&it.state, Holding::Pending(id) if id == &client_id)
            }) {
                return Ok(Answer::Pending);
            }
            // The other attempt may already have finished since the open read.
            if expected.is_some() && read_card().await?.given_by.as_ref() == Some(&client_id) {
                return Ok(Answer::Known);
            }
            return Err(refused("given_already"));
        }
        Err(reason) => return Ok(Answer::Refused(reason)),
    };
    let said = opened
        .say_given(home, conversation, seq, card.agent, client_id, None)
        .await
        .map_err(personal_error)?;
    Ok(match said {
        Decided::Done(_) => Answer::New(slot),
        Decided::Refused(refusal) => {
            Answer::Declined(json!({ "schemaVersion": 1, "refused": refusal }))
        }
        Decided::RefusedAtHome(refusal) => {
            Answer::Declined(json!({ "schemaVersion": 1, "refusedAtHome": refusal }))
        }
    })
}
