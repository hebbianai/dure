//! One advisory input to the affected agent or, for time alone, its manager.
use super::*;

// Manager advisories predate transfers. In the absence of a transfer keep
// using the listing, including an older client's choice.
async fn manager(
    state: &ServiceState,
    id: &AgentIdV1,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    let routes = crate::run_links::NoticeParents::read(&state.store).await?;
    if let Some(to) = routes.moved(id) {
        return Ok(Some(to.clone()));
    }
    crate::agent_manager::manager_of(&state.store, id).await
}

pub(super) fn duration(seconds: i64) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => format!("{seconds} sec"),
        (0, m) if seconds % 60 != 0 => format!("{m} min {} sec", seconds % 60),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub(super) fn agent_notice(r: &Reading, senders: &str, count: usize, commands: usize) -> String {
    use dure_provider_profile::transcript::compaction::ADVICE_OPENING;
    let mut facts = Vec::new();
    if r.count > 0 {
        let times = if r.count == 1 { "time" } else { "times" };
        let mut compacted = format!("you compacted {} {times}", r.count);
        if r.held_ms >= 1000 {
            compacted.push_str(&format!(
                ", {} of it holding you up",
                duration(r.held_ms / 1000)
            ));
        }
        facts.push(compacted);
    }
    if count > 0 {
        let unit = if count == 1 { "message" } else { "messages" };
        let mut got = format!("you got {count} {unit}");
        if !senders.is_empty() {
            got.push_str(": ");
            got.push_str(senders);
        }
        if r.often_until.is_some() {
            facts.push(got);
        } else {
            facts.insert(0, got);
        }
    }
    if commands > 0 {
        let unit = if commands == 1 { "command" } else { "commands" };
        facts.push(format!("and you ran {commands} {unit} yourself"));
    }
    format!(
        "{ADVICE_OPENING}{}. Every step makes you read your whole conversation again. Decide before your next step: can another agent take over a part of your work, including what will still come in for it? If so, hand it off now, for example with `dure run --hand-off \"Review the tests in crates/x for #4890 and tell me what fails\"`. If not, say why in one sentence and carry on. Dure won't tell you again in this episode.",
        facts.join("; ")
    )
}

pub(super) fn notice_prefix(id: &AgentIdV1, conversation: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "compaction-{:x}-",
        Sha256::digest(format!("{}:{conversation}", id.as_str()))
    )
}

pub(super) struct Prior {
    pub at: i64,
    pub hand_off: bool,
    pub started: i64,
    pub agent: bool,
    pub number: u8,
    pub outcome: Advice,
}

/// Consult both journals even when a different rule leads today. The
/// crossing itself can have left the window, so only the prefix is stable.
pub(super) async fn previous(
    state: &ServiceState,
    id: &AgentIdV1,
    conversation: &str,
    chat: Option<&dure_app::AgentInteractionBindingV1>,
) -> Result<Vec<Prior>, ()> {
    let prefix = notice_prefix(id, conversation);
    // A terminal may have received the advice in its former Chat.
    let former = if chat.is_none() {
        state
            .agent_conversations
            .service()
            .binding_for_agent(id)
            .await
            .map_err(|_| ())?
    } else {
        None
    };
    let chat = chat.or(former.as_ref());
    let managing = if let Some(manager) = manager(state, id).await.map_err(|_| ())? {
        state
            .agent_conversations
            .service()
            .binding_for_agent(&manager)
            .await
            .map_err(|_| ())?
    } else {
        None
    };
    let mut latest = Vec::new();
    if let Some((started, at)) = state
        .store
        .hand_off_episode(id, &prefix)
        .await
        .map_err(|_| ())?
    {
        // Restore the original crossing even without a notice receipt. This
        // is not evidence that the agent was told.
        latest.push(Prior {
            started,
            at,
            hand_off: true,
            agent: false,
            number: 0,
            outcome: Advice::Wait,
        });
    }
    let key = format!("message.{prefix}");
    if let Some((started, at, text)) = state.store.last_notice(&key).await.map_err(|_| ())? {
        latest.push(Prior {
            at,
            hand_off: false,
            started,
            number: 1,
            outcome: Advice::Accepted,
            agent: text.starts_with(dure_provider_profile::transcript::compaction::ADVICE_OPENING),
        });
    }
    for (binding, agent) in [(chat, true), (managing.as_ref(), false)] {
        let Some(binding) = binding else { continue };
        let session = &binding.interaction_session_id;
        for key in state
            .store
            .latest_inputs_with_prefix(session, &prefix)
            .await
            .map_err(|_| ())?
        {
            // A steer returned to the queue keeps the attempt number. Use
            // its full journal key for the lookup, including the queue suffix.
            let Some(suffix) = key.strip_prefix(&prefix) else {
                continue;
            };
            let suffix = suffix.strip_suffix("-queued").unwrap_or(suffix);
            let (start, number) = suffix.split_once('-').unwrap_or((suffix, "1"));
            let (Ok(started), Ok(number @ 1..=3)) = (start.parse(), number.parse()) else {
                continue;
            };
            let Ok(input) = dure_app::AgentClientMessageIdV1::new(key) else {
                continue;
            };
            let Some(dure_app::AgentInputReceiptV1::Turn { receipt }) = state
                .agent_conversations
                .kept(session, &input)
                .await
                .map_err(|_| ())?
            else {
                continue;
            };
            let at = receipt.updated_at_ms;
            latest.push(Prior {
                at,
                hand_off: false,
                started,
                number,
                agent,
                outcome: Advice::from_receipt(&receipt),
            });
        }
    }
    Ok(latest)
}

pub(super) struct Delivery {
    pub ids: InboxMessageIds,
    pub markdown: String,
    pub agent: bool,
    pub refused: Option<dure_app::AgentTurnIdV1>,
}

impl Delivery {
    pub async fn send(self, state: &ServiceState, id: &AgentIdV1) -> Advice {
        let _serial = if self.agent {
            None
        } else {
            let Ok(guard) = state.agent_manager_lock.try_read() else {
                return Advice::Wait;
            };
            Some(guard)
        };
        let recipient = if self.agent {
            id.clone()
        } else {
            let Ok(Some(_)) = crate::agent_manager::run_parent(&state.store, id).await else {
                return Advice::Wait;
            };
            let Ok(Some(manager)) = manager(state, id).await else {
                return Advice::Wait;
            };
            manager
        };
        state.compactions.pending.load.wait_for(id, &recipient);
        if state
            .compactions
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&recipient)
            .is_some_and(|t| !t.ready)
        {
            return Advice::WaitForChange;
        }
        let target = ChildParent::Agent {
            agent_id: recipient,
            session: None,
        };
        let Ok(Some(inbox)) = AgentInbox::of(state, &target).await else {
            return Advice::WaitForChange;
        };
        let message = InboxMessage {
            ids: self.ids,
            title: format!("Dure · {}", id.as_str()),
            markdown: self.markdown,
            from: None,
            hearing: Hearing::NextStep,
            chat_notice: None,
        };
        inbox.advise(state, message, self.refused.as_ref()).await
    }
}

pub(super) fn manager_notice(id: &AgentIdV1, seconds: i64) -> String {
    format!(
        "This agent spent {} of the last 3 hours compacting its conversation instead of working.\n\nTo start fresh with a handover, run `dure runs handover {id}` or use `dure runs compact {id}` for a short summary. Both wait for the current turn to end.",
        duration(seconds)
    )
}

#[cfg(test)]
mod notice_tests {
    use super::*;
    #[test]
    fn notice_starts_with_the_leading_rule_and_uses_only_numbers_it_knows() {
        let senders: Vec<_> = [18, 11, 3, 2, 2, 2, 2, 2]
            .into_iter()
            .enumerate()
            .map(|(i, count)| messages::Sender {
                kind: if i == 1 {
                    messages::SenderKind::Person
                } else {
                    messages::SenderKind::Agent
                },
                name: match i {
                    0 => Some("roadmap-2662".into()),
                    1 => None,
                    _ => Some(format!("agent-{i}")),
                },
                count,
            })
            .collect();
        let r = Reading {
            count: 7,
            held_ms: 5_400_000,
            often_until: Some(1),
            ..Reading::default()
        };
        assert_eq!(
            agent_notice(&r, &messages::description(&senders, 42), 42, 210),
            r#"Dure: you may have too much to do. In the last 3 hours you compacted 7 times, 1 h 30 min of it holding you up; you got 42 messages: 18 from roadmap-2662, 11 from the person and 13 from 6 other agents; and you ran 210 commands yourself. Every step makes you read your whole conversation again. Decide before your next step: can another agent take over a part of your work, including what will still come in for it? If so, hand it off now, for example with `dure run --hand-off "Review the tests in crates/x for #4890 and tell me what fails"`. If not, say why in one sentence and carry on. Dure won't tell you again in this episode."#
        );
        let fast = Reading { held_ms: 0, ..r };
        assert!(agent_notice(&fast, "", 0, 0).contains("you compacted 7 times. Every step"));
    }
}
