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
    kept: Option<Kept>,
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
        deadline_ms,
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
            client_id,
            From::Desktop(deadline_ms, kept),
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
                        until: deadline_ms.is_some(),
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

pub(super) enum From<'a> {
    Desktop(Option<i64>, Option<Kept>),
    Phone(&'a AgentRef, protocol::Source, Option<i64>),
    Server(server::Preview<'a>, Option<Kept>),
}

pub(super) async fn stage(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    CardRef { conversation, seq }: CardRef,
    client_id: ClientId,
    from: From<'_>,
) -> Result<Answer, BackendDispatchError> {
    let mut preview = None;
    let (expected, source, deadline_ms, kept) = match from {
        From::Server(shown, kept) => {
            preview = Some(shown);
            (
                Some(&shown.card.agent),
                protocol::Source::Computer {},
                None,
                kept,
            )
        }
        From::Desktop(at, kept) => (None, protocol::Source::Computer {}, at, kept),
        From::Phone(agent, source, at) => (Some(agent), source, at, None),
    };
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
        if expected.is_none() {
            let wait = opened
                .secret_wait(conversation, seq)
                .await
                .map_err(personal_error)?;
            if wait.map(|(w, _)| w.deadline_ms) != deadline_ms {
                return Err(refused("given_already"));
            }
        }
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
    secrets.pause(|test| test.pause_give.take()).await;
    let deadline = match deadline_ms
        .map(|at| waiting::Deadline::new(&secrets.0, at))
        .transpose()
    {
        Ok(deadline) => deadline,
        Err(reason) => return Ok(Answer::Refused(reason)),
    };
    let origin = match origin(
        state,
        &card.agent,
        kept,
        preview.and_then(|it| it.latest_start_ms),
    )
    .await
    {
        Ok(origin) => origin,
        Err(reason) => return Ok(Answer::Refused(reason)),
    };
    let wait = deadline_ms.map(|at| (card.message.clone(), at));
    let given = Given {
        message: card.message.clone(),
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
        deadline,
        record_end: deadline.map(|_| waiting::recorder(opened)(card.message.clone())),
        origin,
        state: Holding::Pending(client_id.clone()),
    };
    let slot = match secrets.reserve_for(given, preview) {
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
        .say_given(home, conversation, seq, card.agent, client_id, wait)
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
