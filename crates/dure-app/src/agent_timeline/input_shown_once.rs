//! Input a conversation's journal holds under two IDs, shown once.
//!
//! Dure queues input again under a second ID
//! ([`crate::refused_steer_queue_id`]): a notice whose steer its provider
//! refused, and a message whose provider ended before reading it (#3633).
//! The journal keeps the first row as well. The desktop chat reads the same
//! rule (`showInputOnce` in `src/lib/agents/chat/showInputOnce.ts`), held with
//! this one to `testdata/input-shown-once-v1.json`.
//!
//! Where Dure could not tell whether the agent had begun on a cut turn's
//! message, the copy is Dure's notice of the cut with the message inside it
//! ([`crate::cut_notice_with_message`]). It is a copy like any other here;
//! its row says to a person what [`crate::without_cut_notice`] reads.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    AgentTimelineItemBodyV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineRowV1, AgentTurnFailureReasonV1,
};
use crate::{
    AgentClientMessageIdV1, AgentNoticeKindV1, AgentQueuedTurnStateV1, refused_steer_original_id,
};

/// What a page holds under two IDs, by which it would show that input twice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputShownOnce {
    /// First IDs of all input that waits, or waited, again.
    copies: BTreeSet<String>,
    /// Of those, the messages of the turns of [`Self::queued_again`].
    given: BTreeSet<String>,
    /// The failure rows of the turns their runtime's replacement cut, whose
    /// message Dure queued again since, where that copy still waits or a turn
    /// took it. The desktop draws each as one line that says so.
    ///
    /// A copy queued before the failure is an older backend's retry, which no
    /// reader gives, and one that left the queue unsent shows nowhere else:
    /// either leaves its turn as it was.
    pub queued_again: BTreeSet<AgentTimelineItemIdV1>,
}

impl InputShownOnce {
    /// Whether `row` shows what a later row or the queue shows: a notice whose
    /// steer was refused, and the start and the message of a turn of
    /// [`Self::queued_again`]. So does the row by which a provider that
    /// came back says again that the turn ended, as stopped: nobody stopped
    /// it, and its failure row already says what became of it.
    #[must_use]
    pub fn leaves_out(&self, row: &AgentTimelineRowV1) -> bool {
        let Some(id) = row.item.client_message_id.as_ref() else {
            return false;
        };
        match &row.item.body {
            AgentTimelineItemBodyV1::Notice { notice, .. } => {
                self.copies.contains(id.as_str())
                    && matches!(
                        notice.kind,
                        AgentNoticeKindV1::RemoteMessage
                            | AgentNoticeKindV1::ChildResults
                            | AgentNoticeKindV1::AccountMove
                    )
            }
            AgentTimelineItemBodyV1::Lifecycle {
                state:
                    AgentTimelineLifecycleStateV1::TurnStarted
                    | AgentTimelineLifecycleStateV1::TurnCanceled,
                ..
            }
            | AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } => self.given.contains(id.as_str()),
            _ => false,
        }
    }
}

/// What `rows` hold under two IDs. `queued` names the input that waits in the
/// conversation's queue, for a page that lacks that input's own row.
#[must_use]
pub fn input_shown_once<'a>(
    rows: impl IntoIterator<Item = &'a AgentTimelineRowV1>,
    queued: impl IntoIterator<Item = &'a AgentClientMessageIdV1>,
) -> InputShownOnce {
    let mut copies = BTreeSet::new();
    // The failure row of each turn its runtime's replacement cut, by message.
    let mut failed = BTreeMap::new();
    // Of those messages, the ones whose copy, queued since, still waits or
    // ran, as its newest queue row says.
    let mut given = BTreeSet::new();
    for row in rows {
        let Some(id) = row.item.client_message_id.as_ref() else {
            continue;
        };
        match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(detail),
            } if matches!(
                AgentTurnFailureReasonV1::from_token(detail),
                Some(AgentTurnFailureReasonV1::RuntimeReplaced)
            ) =>
            {
                failed.insert(id.as_str(), &row.item.item_id);
            }
            AgentTimelineItemBodyV1::QueuedInput { state } => {
                let Some(first) = refused_steer_original_id(id.as_str()) else {
                    continue;
                };
                copies.insert(first.to_string());
                if !failed.contains_key(first) {
                    continue;
                }
                if *state == AgentQueuedTurnStateV1::Canceled {
                    given.remove(first);
                } else {
                    given.insert(first.to_string());
                }
            }
            _ => {}
        }
    }
    // The queue holds only what a reader gives.
    for first in queued
        .into_iter()
        .filter_map(|id| refused_steer_original_id(id.as_str()))
    {
        copies.insert(first.to_string());
        if failed.contains_key(first) {
            given.insert(first.to_string());
        }
    }
    InputShownOnce {
        queued_again: given
            .iter()
            .filter_map(|message| failed.get(message.as_str()))
            .map(|failure| (*failure).clone())
            .collect(),
        copies,
        given,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    /// The table, read past its `about` line.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        schema_version: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        case: String,
        rows: Vec<AgentTimelineRowV1>,
        queued: Vec<AgentClientMessageIdV1>,
        left_out: Vec<AgentTimelineItemIdV1>,
        queued_again: BTreeSet<AgentTimelineItemIdV1>,
        /// What a person's message says to them where that is not all its
        /// row holds ([`crate::without_cut_notice`]).
        #[serde(default)]
        as_written: BTreeMap<AgentTimelineItemIdV1, String>,
    }

    #[test]
    fn input_under_two_ids_shows_once_as_the_shared_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/input-shown-once-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in vectors.cases {
            let once = input_shown_once(&case.rows, &case.queued);
            let left_out: Vec<_> = case
                .rows
                .iter()
                .filter(|row| once.leaves_out(row))
                .map(|row| row.item.item_id.clone())
                .collect();
            assert_eq!(left_out, case.left_out, "{}", case.case);
            assert_eq!(once.queued_again, case.queued_again, "{}", case.case);
            for row in &case.rows {
                let AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown,
                } = &row.item.body
                else {
                    continue;
                };
                assert_eq!(
                    crate::without_cut_notice(markdown),
                    case.as_written.get(&row.item.item_id).unwrap_or(markdown),
                    "{}",
                    case.case
                );
            }
        }
    }
}
