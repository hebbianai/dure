//! One advisory input to the affected agent or, for time alone, its manager.
use super::*;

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

pub(super) fn agent_notice(r: &Reading, senders: &[messages::Sender], commands: usize) -> String {
    let count: usize = senders.iter().map(|s| s.count).sum();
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
        let got = format!("you got {count} {unit}: {}", messages::description(senders));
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
        "Dure: you may have too much to do. In the last 3 hours {}. If part of your work can go on without you, hand it to another agent: `dure skills get dure`, \"When you have too much to do\". Dure won't tell you again in this episode.",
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recipient {
    Agent,
    Manager,
}

/// Recover a previous long-only delivery before switching recipients.
/// The ordinary input journal is authoritative, even after a restart.
pub(super) async fn notify(
    state: &ServiceState,
    id: &AgentIdV1,
    episode: &Episode,
    agent: bool,
    markdown: String,
) -> Option<Recipient> {
    let prefix = notice_prefix(id, &episode.conversation);
    let start = episode.started;
    let ids = InboxMessageIds {
        interaction_id: format!("message.{prefix}{start}"),
        input_id: format!("{prefix}{start}"),
    };
    let manager = crate::agent_manager::manager_of(&state.store, id)
        .await
        .ok()?;
    if let Some(manager) = &manager
        && let Some(chat) = state
            .agent_conversations
            .service()
            .binding_for_agent(manager)
            .await
            .ok()?
        && let Ok(input) = dure_app::AgentClientMessageIdV1::new(ids.input_id.clone())
        && let Some(dure_app::AgentInputReceiptV1::Turn { receipt }) = state
            .agent_conversations
            .kept(&chat.interaction_session_id, &input)
            .await
            .ok()?
        && receipt.state == dure_app::AgentTurnEffectStateV1::Accepted
    {
        return Some(Recipient::Manager);
    }
    let recipient = if agent {
        id.clone()
    } else {
        crate::agent_manager::run_parent(&state.store, id)
            .await
            .ok()??;
        let manager = manager?;
        if !matches!(
            crate::run_links::child_runtime(state, &manager).await,
            Ok(crate::run_links::ChildRuntime::Chat(_)
                | crate::run_links::ChildRuntime::Terminal(..))
        ) {
            return None;
        }
        manager
    };
    let target = ChildParent::Agent {
        agent_id: recipient,
        session: None,
    };
    let inbox = AgentInbox::of(state, &target).await.ok()??;
    inbox
        .advise(
            state,
            InboxMessage {
                ids,
                title: format!("Dure · {}", id.as_str()),
                markdown,
                from: None,
                hearing: Hearing::NextStep,
                chat_notice: None,
            },
        )
        .await
        .then_some(if agent {
            Recipient::Agent
        } else {
            Recipient::Manager
        })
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
            agent_notice(&r, &senders, 210),
            r#"Dure: you may have too much to do. In the last 3 hours you compacted 7 times, 1 h 30 min of it holding you up; you got 42 messages: 18 from roadmap-2662, 11 from the person and 13 from 6 other agents; and you ran 210 commands yourself. If part of your work can go on without you, hand it to another agent: `dure skills get dure`, "When you have too much to do". Dure won't tell you again in this episode."#
        );
        let fast = Reading { held_ms: 0, ..r };
        assert!(agent_notice(&fast, &[], 0).contains("you compacted 7 times. If part"));
    }
}
