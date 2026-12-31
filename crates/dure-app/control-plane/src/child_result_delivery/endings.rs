//! Gathers nearby child endings into one Message for a terminal parent (#4626).
//!
//! A Chat parent's waiting notice already groups all its children. A terminal
//! parent receives one durable Message per delivery, so when several children
//! end close together (exited, stopped, or ended session), we briefly hold a
//! terminal parent's ending while other unfinished siblings exist, then flush
//! them together in one Message and one wake once either [`ENDING_COALESCE`]
//! elapses or no other active sibling remains.

use std::collections::BTreeMap;

use dure_app::{AgentIdV1, ChildOutcomeV1, ChildResultSummaryPart, OperationIdV1};
use sha2::{Digest, Sha256};
use tokio::time::{Duration, Instant};

use super::{
    ChildParent, LinkedChild, LinkedParent, ObservedOutcome, interaction_id, send_message,
    short_hex,
};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::{BackendDispatchError, ServiceState};

/// How long a terminal parent's first ending waits for siblings that end close
/// together before flushing into one Message (#4626).
pub(super) const ENDING_COALESCE: Duration = Duration::from_secs(3);

#[cfg(test)]
tokio::task_local! {
    pub(crate) static FAIL_BATCH_DELIVERY: ();
    pub(crate) static STOP_AFTER_BATCH_OPEN: ();
}

/// Outcomes that report a child ending (eligible to coalesce for a terminal
/// parent). Open requests and finished turns are never delayed here.
pub(super) fn is_ending(outcome: ChildOutcomeV1) -> bool {
    matches!(
        outcome,
        ChildOutcomeV1::Exited | ChildOutcomeV1::Stopped | ChildOutcomeV1::SessionEnded
    )
}

/// Canonical identity of a terminal parent for grouping its children's endings.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum TerminalParentKey {
    Agent(AgentIdV1),
    Session {
        session_id: String,
        workspace_id: String,
    },
}

impl TerminalParentKey {
    pub(super) fn of(recipient: &ChildParent) -> Self {
        match recipient {
            ChildParent::Agent { agent_id, .. } => Self::Agent(agent_id.clone()),
            ChildParent::Session(session) => Self::Session {
                session_id: session.session_id.clone(),
                workspace_id: session.workspace_id.clone(),
            },
        }
    }
}

/// One child's ending ready for a terminal parent in this pass.
pub(super) struct TerminalEnding {
    pub(super) key: TerminalParentKey,
    pub(super) recipient: ChildParent,
    pub(super) recorded_parent: ChildParent,
    pub(super) inbox: AgentInbox,
    pub(super) observed: ObservedOutcome,
    pub(super) name: String,
    pub(super) title: String,
    pub(super) markdown: String,
}

/// All endings observed for one terminal parent in a single pass.
pub(super) struct TerminalEndingBatch {
    recipient: ChildParent,
    inbox: AgentInbox,
    entries: BTreeMap<OperationIdV1, TerminalEndingEntry>,
}

struct TerminalEndingEntry {
    recorded_parent: ChildParent,
    observed: ObservedOutcome,
    name: String,
    title: String,
    markdown: String,
}

impl TerminalEndingBatch {
    pub(super) fn add(
        batches: &mut BTreeMap<TerminalParentKey, Self>,
        operation_id: OperationIdV1,
        ending: TerminalEnding,
    ) {
        let entry = TerminalEndingEntry {
            recorded_parent: ending.recorded_parent,
            observed: ending.observed,
            name: ending.name,
            title: ending.title,
            markdown: ending.markdown,
        };
        match batches.get_mut(&ending.key) {
            Some(batch) => {
                batch.recipient = ending.recipient;
                batch.inbox = ending.inbox;
                batch.entries.insert(operation_id, entry);
            }
            None => {
                let mut entries = BTreeMap::new();
                entries.insert(operation_id, entry);
                batches.insert(
                    ending.key,
                    Self {
                        recipient: ending.recipient,
                        inbox: ending.inbox,
                        entries,
                    },
                );
            }
        }
    }
}

/// Per-parent coalesce deadlines kept in memory across passes.
pub(super) struct EndingWindows {
    coalesce: Duration,
    windows: BTreeMap<TerminalParentKey, Instant>,
}

impl Default for EndingWindows {
    fn default() -> Self {
        Self {
            coalesce: ENDING_COALESCE,
            windows: BTreeMap::new(),
        }
    }
}

impl EndingWindows {
    /// Earliest deadline at which a held ending batch should flush.
    pub(super) fn next_flush(&self) -> Option<Instant> {
        self.windows.values().copied().min()
    }

    /// Drops all pending deadlines (for example when mutation authority is lost
    /// or a pass fails, so `run_loop` waits for the next tick instead of
    /// spinning on an expired deadline).
    pub(super) fn clear(&mut self) {
        self.windows.clear();
    }

    /// Drops deadlines for parents that no longer have a pending ending in this
    /// pass (for example, a child resumed, changed policy, or its lead moved to
    /// Chat or went away).
    pub(super) fn retain_active(
        &mut self,
        active: &BTreeMap<TerminalParentKey, TerminalEndingBatch>,
    ) {
        self.windows.retain(|key, _| active.contains_key(key));
    }

    /// Returns whether `key`'s batch should flush now. When no other active
    /// sibling remains, flushes immediately; otherwise holds until
    /// `self.coalesce` after the first ending in the batch.
    pub(super) fn is_due(
        &mut self,
        key: &TerminalParentKey,
        has_other_active_sibling: bool,
    ) -> bool {
        if !has_other_active_sibling {
            self.windows.remove(key);
            return true;
        }
        let now = Instant::now();
        let flush_at = *self
            .windows
            .entry(key.clone())
            .or_insert_with(|| now + self.coalesce);
        if now >= flush_at {
            self.windows.remove(key);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(super) fn set_coalesce(&mut self, window: Duration) {
        self.coalesce = window;
    }

    #[cfg(test)]
    pub(super) fn shift_back(&mut self, passed: Duration) {
        let now = Instant::now();
        for flush_at in self.windows.values_mut() {
            *flush_at = flush_at.checked_sub(passed).unwrap_or(now);
        }
    }

    #[cfg(test)]
    pub(super) fn flush_now(&mut self) {
        let now = Instant::now();
        for flush_at in self.windows.values_mut() {
            *flush_at = now;
        }
    }
}

/// Whether this outcome was already opened in the parent's inbox before a
/// restart, either on its own or inside a coalesced batch Message.
pub(super) async fn already_delivered(
    state: &ServiceState,
    inbox: &AgentInbox,
    operation_id: &OperationIdV1,
    recorded_parent: &ChildParent,
    marker: &str,
) -> Result<bool, BackendDispatchError> {
    if !matches!(inbox, AgentInbox::Session(_) | AgentInbox::Resting(_)) {
        return Ok(false);
    }
    let id = interaction_id(operation_id, recorded_parent, marker);
    state
        .store
        .terminal_child_outcome_delivered(&id)
        .await
        .map_err(|_| BackendDispatchError::from("child_result_message_unavailable"))
}

/// Whether the parent has another unfinished child outside `batch` that could
/// still end within the coalescing window.
pub(super) fn has_other_active_sibling(
    children: &BTreeMap<OperationIdV1, LinkedChild>,
    batch: &TerminalEndingBatch,
) -> bool {
    let lead_agent = match &batch.recipient {
        ChildParent::Agent { agent_id, .. } => Some(agent_id),
        ChildParent::Session(_) => None,
    };
    let inbox_session = match &batch.inbox {
        AgentInbox::Session(session) | AgentInbox::Terminal(session) => {
            Some((session.session_id.as_str(), session.workspace_id.as_str()))
        }
        AgentInbox::Conversation(_) | AgentInbox::Resting(_) => None,
    };
    let recipient_session = match &batch.recipient {
        ChildParent::Session(session)
        | ChildParent::Agent {
            session: Some(session),
            ..
        } => Some((session.session_id.as_str(), session.workspace_id.as_str())),
        ChildParent::Agent { session: None, .. } => None,
    };
    children.iter().any(|(operation_id, sibling)| {
        if batch.entries.contains_key(operation_id)
            || sibling.finished
            || sibling.held_stop.is_some()
            || sibling.retry_at_ms == i64::MAX
            || sibling
                .delivered
                .as_deref()
                .is_some_and(|marker| marker.starts_with("exited:"))
            || (sibling.settled
                && sibling.delivered.is_none()
                && sibling.terminal.is_none()
                && sibling.conversation.is_none())
        {
            return false;
        }
        let LinkedParent::Here(sibling_parent) = &sibling.parent else {
            return false;
        };
        if let Some(lead) = lead_agent
            && (sibling.lead.as_ref() == Some(lead)
                || matches!(
                    sibling_parent,
                    ChildParent::Agent { agent_id, .. } if agent_id == lead
                ))
        {
            return true;
        }
        let sibling_session = match sibling_parent {
            ChildParent::Session(session)
            | ChildParent::Agent {
                session: Some(session),
                ..
            } => Some((session.session_id.as_str(), session.workspace_id.as_str())),
            ChildParent::Agent { session: None, .. } => None,
        };
        let Some(sibling_session) = sibling_session else {
            return false;
        };
        inbox_session == Some(sibling_session)
            || recipient_session == Some(sibling_session)
            || batch.entries.values().any(|entry| {
                matches!(
                    &entry.recorded_parent,
                    ChildParent::Session(session)
                        | ChildParent::Agent {
                            session: Some(session),
                            ..
                        }
                        if (session.session_id.as_str(), session.workspace_id.as_str())
                            == sibling_session
                )
            })
    })
}

/// Delivers a flushed batch: one child goes through the exact single-child
/// `send_message` path; several children go in one combined Message and wake.
pub(super) async fn deliver_batch(
    state: &ServiceState,
    key: &TerminalParentKey,
    batch: TerminalEndingBatch,
    children: &mut BTreeMap<OperationIdV1, LinkedChild>,
    now: i64,
) {
    let _delivery = state.agent_manager_lock.read().await;
    let Ok(routes) = crate::run_links::NoticeParents::read(&state.store).await else {
        return;
    };
    let TerminalEndingBatch {
        inbox, mut entries, ..
    } = batch;
    entries.retain(|id, _| {
        children
            .get(id)
            .is_some_and(|child| child.still_reports_to(&routes))
    });
    if entries.is_empty() {
        return;
    }
    if entries.len() == 1 {
        let (operation_id, entry) = entries.into_iter().next().unwrap();
        let Some(child) = children.get_mut(&operation_id) else {
            return;
        };
        let sent = send_message(
            state,
            inbox,
            &operation_id,
            &entry.recorded_parent,
            &entry.observed,
            child,
            (entry.title, entry.markdown),
        )
        .await;
        match sent {
            Ok(()) => {
                child.sent(&entry.observed);
                child.failures = 0;
            }
            Err(_) => child.back_off(now),
        }
        return;
    }

    let mut ordered: Vec<(OperationIdV1, TerminalEndingEntry)> = entries.into_iter().collect();
    ordered.sort_by(|(left_id, left), (right_id, right)| {
        (&left.name, left_id).cmp(&(&right.name, right_id))
    });
    let digest = batch_digest(
        key,
        &ordered
            .iter()
            .map(|(op, entry)| (op.as_str(), entry.observed.marker.as_str()))
            .collect::<Vec<_>>(),
    );
    let parts: Vec<_> = ordered
        .iter()
        .map(|(_, entry)| ChildResultSummaryPart {
            name: &entry.name,
            outcome: entry.observed.outcome,
            markdown: &entry.markdown,
        })
        .collect();
    let (title, markdown) = dure_app::child_results_summary(
        &parts,
        agent_orchestration::domain::MAX_TITLE_BYTES,
        agent_orchestration::domain::MAX_MARKDOWN_BYTES,
    );
    let batch_message_id = format!("message.child-results.{digest}");
    let durable_inbox = matches!(inbox, AgentInbox::Session(_) | AgentInbox::Resting(_));
    // Record per-outcome links before opening the batch Message so a crash
    // right after open cannot leave the Message unlinked. A link to a Message
    // that was never opened still counts as undelivered in
    // `terminal_child_outcome_delivered`.
    if durable_inbox {
        let links = ordered
            .iter()
            .map(|(run, entry)| dure_app_sqlite::TerminalPart {
                run: run.clone(),
                outcome_id: interaction_id(run, &entry.recorded_parent, &entry.observed.marker),
                marker: entry.observed.marker.clone(),
                outcome: Some(entry.observed.outcome),
                name: entry.name.clone(),
                title: entry.title.clone(),
                markdown: entry.markdown.clone(),
            })
            .collect::<Vec<_>>();
        if state
            .store
            .link_child_message(&links, &batch_message_id)
            .await
            .is_err()
        {
            for (operation_id, _) in ordered {
                if let Some(child) = children.get_mut(&operation_id) {
                    child.back_off(now);
                }
            }
            return;
        }
    }
    let message = InboxMessage {
        ids: InboxMessageIds {
            interaction_id: batch_message_id,
            input_id: format!("child-results-{digest}"),
        },
        title,
        markdown,
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: None,
    };
    let delivered = deliver_batch_message(state, inbox, message).await;
    #[cfg(test)]
    if delivered.is_ok() && STOP_AFTER_BATCH_OPEN.try_with(|_| ()).is_ok() {
        return;
    }
    match delivered {
        Ok(()) => {
            for (operation_id, entry) in ordered {
                if let Some(child) = children.get_mut(&operation_id) {
                    child.sent(&entry.observed);
                    child.failures = 0;
                }
            }
        }
        Err(_) => {
            for (operation_id, _) in ordered {
                if let Some(child) = children.get_mut(&operation_id) {
                    child.back_off(now);
                }
            }
        }
    }
}

async fn deliver_batch_message(
    state: &ServiceState,
    inbox: AgentInbox,
    message: InboxMessage,
) -> Result<(), BackendDispatchError> {
    #[cfg(test)]
    if FAIL_BATCH_DELIVERY.try_with(|_| ()).is_ok() {
        return Err(BackendDispatchError::from("batch_delivery_failed_in_test"));
    }
    inbox.deliver(state, message).await
}

fn batch_digest(parent: &TerminalParentKey, entries: &[(&str, &str)]) -> String {
    let mut hash = Sha256::new();
    let mut part = |value: &str| {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    };
    match parent {
        TerminalParentKey::Agent(agent_id) => {
            part("agent");
            part(agent_id.as_str());
        }
        TerminalParentKey::Session {
            session_id,
            workspace_id,
        } => {
            part("session");
            part(session_id);
            part(workspace_id);
        }
    }
    for (operation_id, marker) in entries {
        part(operation_id);
        part(marker);
    }
    short_hex(&hash.finalize())
}
