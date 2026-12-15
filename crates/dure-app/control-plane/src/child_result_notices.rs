//! A Chat parent's notice of its children's outcomes (#1795).
//!
//! A Chat parent hears a child's outcome at its next step: a running turn
//! takes it at the provider's next tool step. While nothing can take it (no
//! turn runs and a question waits, the runtime is down or stopped, or the
//! provider takes nothing mid-turn) it waits in the parent's queue. What
//! waits there is one notice for every child, and each child is in it once.
//! A child's newer outcome replaces its older one, and a child that works
//! again leaves it. When a child's part changes, the notice that waits is
//! replaced by one that holds every part, which a running turn takes at its
//! next step when one can.
//!
//! What the parent heard and what waits are durable per child
//! ([`ChildResultNoticeV1`]), so a restarted control plane neither repeats
//! an outcome the parent heard nor forgets one that waits. A notice a person
//! withdrew from the queue counts as heard and is not sent again. A crash
//! between replacing a notice and recording it can leave the parent one
//! notice twice, but never loses one.

use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1, ChildResultNoticeV1,
    ChildResultPendingNoticeV1, OperationIdV1,
};
use sha2::{Digest, Sha256};

use crate::agent_conversation_api::{AgentConversationApiErrorV1, HeldInput, InputState};
use crate::agent_inbox::input_intent;
use crate::{BackendDispatchError, ServiceState, now_ms};

/// How much of a notice the children's sections may take. One child's
/// section is about a kilobyte; past this, the rest are only named.
const SECTIONS_BYTES: usize = 64 * 1024;
/// How many children the notice's first line names.
const NAMED_CHILDREN: usize = 32;
const SECTION_BREAK: &str = "\n---\n\n";

/// A change to one child's part in its parent's notice.
pub(crate) struct NoticeUpdate {
    pub(crate) operation_id: OperationIdV1,
    /// The child's newest outcome its parent hears about, or `None` when
    /// there is nothing to report now: it works again, or its policy reports
    /// nothing it did.
    pub(crate) outcome: Option<NoticeOutcome>,
}

/// What the notice says about one outcome.
pub(crate) struct NoticeOutcome {
    pub(crate) marker: String,
    pub(crate) name: String,
    /// What became of the child, in a few words: "finished", "needs input".
    pub(crate) brief: &'static str,
    pub(crate) markdown: String,
    /// The ID the outcome took alone, before notices were merged. An outcome
    /// delivered under it by an earlier backend counts as heard.
    pub(crate) earlier_input_id: String,
}

/// Where one child's outcomes stand with its parent.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ChildNoticeState {
    pub(crate) operation_id: OperationIdV1,
    pub(crate) heard: Option<String>,
    pub(crate) waiting: Option<String>,
}

/// Applies the changes to the children's parts in the notice of `binding`'s
/// conversation, after taking in what the queue did with the notice that
/// waited, and returns where each child with a part stands.
pub(crate) async fn update(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    updates: Vec<NoticeUpdate>,
) -> Result<Vec<ChildNoticeState>, BackendDispatchError> {
    let conversation = &binding.interaction_session_id;
    let recorded: BTreeMap<_, _> = state
        .store
        .child_result_notices(conversation)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))?
        .into_iter()
        .map(|part| (part.operation_id.clone(), part))
        .collect();
    let mut parts = recorded.clone();
    let waiting = settle(state, conversation, &mut parts).await?;
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    for update in updates {
        let part =
            parts
                .entry(update.operation_id.clone())
                .or_insert_with(|| ChildResultNoticeV1 {
                    schema_version: CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1,
                    operation_id: update.operation_id,
                    interaction_session_id: conversation.clone(),
                    heard: None,
                    pending: None,
                    updated_at_ms: now,
                });
        apply(state, conversation, part, update.outcome).await?;
    }
    let entries = entries(&parts);
    if !same_notice(&entries, &waiting)
        && let Some(held) = replace(state, binding, &entries, &waiting).await?
    {
        hold(&mut parts, &held)?;
    }
    record(state, &recorded, &mut parts, now).await?;
    Ok(parts
        .into_values()
        .map(|part| ChildNoticeState {
            operation_id: part.operation_id,
            heard: part.heard,
            waiting: part.pending.map(|pending| pending.marker),
        })
        .collect())
}

/// Takes in where the notice that holds every waiting part went.
fn hold(
    parts: &mut BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    held: &HeldInput,
) -> Result<(), BackendDispatchError> {
    for part in parts.values_mut() {
        let Some(pending) = &mut part.pending else {
            continue;
        };
        match held.state {
            InputState::Queued => pending.input_id = held.client_message_id.clone(),
            // Taken into a turn, or the same notice was withdrawn by a
            // person before.
            InputState::Taken | InputState::Canceled => {
                part.heard = part.pending.take().map(|pending| pending.marker);
            }
            InputState::Undelivered | InputState::SteerRefused => {
                return Err("child_result_notice_undelivered".into());
            }
        }
    }
    Ok(())
}

/// Records the parts that changed, all at once.
async fn record(
    state: &ServiceState,
    recorded: &BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    parts: &mut BTreeMap<OperationIdV1, ChildResultNoticeV1>,
    now: i64,
) -> Result<(), BackendDispatchError> {
    let mut changed = Vec::new();
    for part in parts.values_mut() {
        if recorded.get(&part.operation_id) != Some(part) {
            part.updated_at_ms = now;
            changed.push(part.clone());
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    state
        .store
        .put_child_result_notices(&changed)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_notice_store_failed"))
}

/// Takes in what became of the notices that waited: a turn took them, or a
/// person withdrew them, and their outcomes are heard. Returns the notices
/// still queued, with what each holds.
async fn settle(
    state: &ServiceState,
    conversation: &AgentInteractionSessionIdV1,
    parts: &mut BTreeMap<OperationIdV1, ChildResultNoticeV1>,
) -> Result<BTreeMap<AgentClientMessageIdV1, BTreeSet<(OperationIdV1, String)>>, BackendDispatchError>
{
    let mut queued = BTreeMap::new();
    let ids: BTreeSet<_> = parts
        .values()
        .filter_map(|part| {
            part.pending
                .as_ref()
                .map(|pending| pending.input_id.clone())
        })
        .collect();
    for id in ids {
        let input = state
            .agent_conversations
            .input_state(conversation, &id)
            .await
            .map_err(|error| BackendDispatchError::from(error.code()))?;
        let holding = parts
            .values_mut()
            .filter(|part| part.pending.as_ref().map(|pending| &pending.input_id) == Some(&id));
        match input {
            InputState::Queued => {
                let held = holding
                    .filter_map(|part| {
                        let pending = part.pending.as_ref()?;
                        Some((part.operation_id.clone(), pending.marker.clone()))
                    })
                    .collect();
                queued.insert(id, held);
            }
            InputState::Taken | InputState::Canceled => {
                for part in holding {
                    part.heard = part.pending.take().map(|pending| pending.marker);
                }
            }
            // The notice is not in the conversation: it is written again.
            InputState::Undelivered | InputState::SteerRefused => {
                for part in holding {
                    part.pending = None;
                }
            }
        }
    }
    Ok(queued)
}

async fn apply(
    state: &ServiceState,
    conversation: &AgentInteractionSessionIdV1,
    part: &mut ChildResultNoticeV1,
    outcome: Option<NoticeOutcome>,
) -> Result<(), BackendDispatchError> {
    part.interaction_session_id = conversation.clone();
    let Some(outcome) = outcome else {
        part.pending = None;
        return Ok(());
    };
    let unchanged = part.heard.as_deref() == Some(outcome.marker.as_str())
        || part.pending.as_ref().map(|pending| &pending.marker) == Some(&outcome.marker);
    if unchanged {
        return Ok(());
    }
    if part.heard.is_none() && delivered_alone(state, conversation, &outcome).await? {
        part.heard = Some(outcome.marker);
        part.pending = None;
        return Ok(());
    }
    part.pending = Some(ChildResultPendingNoticeV1 {
        marker: outcome.marker,
        // Set once the notice that holds it is delivered.
        input_id: AgentClientMessageIdV1::new(outcome.earlier_input_id)
            .map_err(|_| BackendDispatchError::from("child_result_notice_invalid"))?,
        name: outcome.name,
        brief: outcome.brief.into(),
        markdown: outcome.markdown,
    });
    Ok(())
}

/// Whether an earlier backend delivered the outcome on its own.
async fn delivered_alone(
    state: &ServiceState,
    conversation: &AgentInteractionSessionIdV1,
    outcome: &NoticeOutcome,
) -> Result<bool, BackendDispatchError> {
    let Ok(id) = AgentClientMessageIdV1::new(outcome.earlier_input_id.clone()) else {
        return Ok(false);
    };
    let input = state
        .agent_conversations
        .input_state(conversation, &id)
        .await
        .map_err(|error| BackendDispatchError::from(error.code()))?;
    Ok(input != InputState::Undelivered)
}

/// Every child's waiting part, in the order the notice lists them.
fn entries(
    parts: &BTreeMap<OperationIdV1, ChildResultNoticeV1>,
) -> Vec<(&OperationIdV1, &ChildResultPendingNoticeV1)> {
    let mut entries: Vec<_> = parts
        .values()
        .filter_map(|part| Some((&part.operation_id, part.pending.as_ref()?)))
        .collect();
    entries.sort_by(|(left_run, left), (right_run, right)| {
        (&left.name, left_run).cmp(&(&right.name, right_run))
    });
    entries
}

/// Whether the one notice that waits already holds exactly these parts.
fn same_notice(
    entries: &[(&OperationIdV1, &ChildResultPendingNoticeV1)],
    waiting: &BTreeMap<AgentClientMessageIdV1, BTreeSet<(OperationIdV1, String)>>,
) -> bool {
    let wanted: BTreeSet<_> = entries
        .iter()
        .map(|(run, pending)| ((*run).clone(), pending.marker.clone()))
        .collect();
    match waiting.values().collect::<Vec<_>>().as_slice() {
        [held] => **held == wanted,
        [] => wanted.is_empty(),
        _ => false,
    }
}

/// Delivers the notice that holds `entries`, if any, in place of those that
/// wait, and returns where it is.
async fn replace(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    entries: &[(&OperationIdV1, &ChildResultPendingNoticeV1)],
    waiting: &BTreeMap<AgentClientMessageIdV1, BTreeSet<(OperationIdV1, String)>>,
) -> Result<Option<HeldInput>, BackendDispatchError> {
    let failed = |error: AgentConversationApiErrorV1| BackendDispatchError::from(error.code());
    let held = if entries.is_empty() {
        None
    } else {
        let id = notice_input_id(
            &binding.interaction_session_id,
            entries
                .iter()
                .map(|(run, pending)| (*run, pending.marker.as_str())),
        );
        let intent = input_intent(binding, id, notice_text(entries))?;
        Some(
            state
                .agent_conversations
                .deliver_input(&intent)
                .await
                .map_err(failed)?,
        )
    };
    for id in waiting.keys() {
        if held.as_ref().map(|held| &held.client_message_id) == Some(id) {
            continue;
        }
        let withdrawn = state
            .agent_conversations
            .cancel_queued(&AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                client_message_id: id.clone(),
            })
            .await;
        match withdrawn {
            // A turn took it just now, so the parent hears those outcomes
            // twice; or it is gone already.
            Ok(())
            | Err(AgentConversationApiErrorV1::Conflict | AgentConversationApiErrorV1::NotFound) => {
            }
            Err(error) => return Err(failed(error)),
        }
    }
    Ok(held)
}

/// One notice per conversation and set of outcomes; the same set always
/// maps to the same ID, which is also its idempotency key.
pub(crate) fn notice_input_id<'a>(
    conversation: &AgentInteractionSessionIdV1,
    entries: impl IntoIterator<Item = (&'a OperationIdV1, &'a str)>,
) -> String {
    let mut hash = Sha256::new();
    let mut part = |value: &str| {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    };
    part(conversation.as_str());
    for (run, marker) in entries {
        part(run.as_str());
        part(marker);
    }
    let digest = hash.finalize();
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("child-results-{hex}")
}

/// What one notice says. A notice about one child says what that child's own
/// Message says. A notice about several first names them by what became of
/// each, then gives each one's section, as many as fit.
fn notice_text(entries: &[(&OperationIdV1, &ChildResultPendingNoticeV1)]) -> String {
    if let [(_, only)] = entries {
        return only.markdown.clone();
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (_, entry) in entries.iter().take(NAMED_CHILDREN) {
        match groups.iter_mut().find(|(brief, _)| *brief == entry.brief) {
            Some((_, names)) => names.push(&entry.name),
            None => groups.push((&entry.brief, vec![&entry.name])),
        }
    }
    let mut line: Vec<String> = groups
        .iter()
        .map(|(brief, names)| format!("{} {brief}", names.join(", ")))
        .collect();
    if entries.len() > NAMED_CHILDREN {
        line.push(format!("{} more", entries.len() - NAMED_CHILDREN));
    }
    let mut text = format!("{} runs need a look: {}\n", entries.len(), line.join(" · "));
    let mut left_out = 0;
    for (_, entry) in entries {
        if text.len() + SECTION_BREAK.len() + entry.markdown.len() > SECTIONS_BYTES {
            left_out += 1;
            continue;
        }
        text.push_str(SECTION_BREAK);
        text.push_str(&entry.markdown);
    }
    if left_out > 0 {
        text.push_str(SECTION_BREAK);
        text.push_str(&format!(
            "{left_out} more are left out for length. `dure wait --children any` says where each child stands.\n"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, brief: &str) -> (OperationIdV1, ChildResultPendingNoticeV1) {
        (
            OperationIdV1::new(format!("run-{name}")).unwrap(),
            ChildResultPendingNoticeV1 {
                marker: format!("marker-{name}"),
                input_id: AgentClientMessageIdV1::new("unused").unwrap(),
                name: name.into(),
                brief: brief.into(),
                markdown: format!("Your child Run **{name}** {brief}.\n"),
            },
        )
    }

    fn text(entries: &[(OperationIdV1, ChildResultPendingNoticeV1)]) -> String {
        notice_text(
            &entries
                .iter()
                .map(|(run, entry)| (run, entry))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn a_notice_about_one_child_says_what_its_own_message_says() {
        let only = entry("work-5", "finished");
        assert_eq!(
            text(std::slice::from_ref(&only)),
            "Your child Run **work-5** finished.\n"
        );
    }

    #[test]
    fn a_notice_about_several_children_names_them_by_what_became_of_each_first() {
        let entries = [
            entry("work-5", "finished"),
            entry("work-6", "finished"),
            entry("work-7", "needs input"),
        ];
        assert_eq!(
            text(&entries),
            "3 runs need a look: work-5, work-6 finished · work-7 needs input\n\
             \n---\n\nYour child Run **work-5** finished.\n\
             \n---\n\nYour child Run **work-6** finished.\n\
             \n---\n\nYour child Run **work-7** needs input.\n"
        );
    }

    #[test]
    fn a_long_notice_names_every_child_and_leaves_sections_out_past_its_budget() {
        let mut entries: Vec<_> = (0..40)
            .map(|index| entry(&format!("work-{index:02}"), "finished"))
            .collect();
        for (_, entry) in &mut entries {
            entry.markdown = format!("{}\n", "x".repeat(4 * 1024));
        }
        let text = text(&entries);
        let first = text.lines().next().unwrap();
        assert!(first.starts_with("40 runs need a look: work-00, work-01"));
        assert!(first.ends_with("work-31 finished · 8 more"));
        assert!(text.len() <= SECTIONS_BYTES + 512);
        let shown = text.matches(SECTION_BREAK).count() - 1;
        assert!(shown > 10 && shown < 40, "{shown}");
        assert!(text.ends_with(&format!(
            "{} more are left out for length. `dure wait --children any` says where each child stands.\n",
            40 - shown
        )));
    }

    #[test]
    fn a_notice_is_named_by_its_conversation_and_the_outcomes_it_holds() {
        let conversation = AgentInteractionSessionIdV1::new("conversation-1").unwrap();
        let (run, _) = entry("work-5", "finished");
        let id = notice_input_id(&conversation, [(&run, "turn_completed:1")]);
        assert!(id.starts_with("child-results-"));
        assert_eq!(id.len(), "child-results-".len() + 32);
        AgentClientMessageIdV1::new(id.clone()).unwrap();
        assert_eq!(
            id,
            notice_input_id(&conversation, [(&run, "turn_completed:1")])
        );
        assert_ne!(
            id,
            notice_input_id(&conversation, [(&run, "turn_completed:2")])
        );
        let other = AgentInteractionSessionIdV1::new("conversation-2").unwrap();
        assert_ne!(id, notice_input_id(&other, [(&run, "turn_completed:1")]));
    }
}
