//! Input a conversation's journal holds under two IDs, shown once.
//!
//! Dure queues input again under a second ID
//! ([`crate::refused_steer_queue_id`]): a notice or a person's message whose
//! steer its provider refused, and a message whose provider ended before
//! reading it (#3633), with those steered into its turn. A notice of Dure's
//! own in such a turn is one of its messages. The journal keeps the first
//! row as well. The
//! desktop chat and `dure transcript` read the same rule (`showInputOnce` in
//! `cli/lib/contracts/agent-input-shown-once.mjs`), held with this one to
//! `testdata/input-shown-once-v1.json`.
//!
//! Where Dure could not tell whether the agent had begun on a cut turn's
//! messages, the copy is Dure's notice of the cut with them inside it
//! ([`crate::cut_notice_with_messages`]), under the second ID of the first
//! one it holds: the one that began the turn, unless its sender deleted that
//! one meanwhile. Where it holds more than one message it is the copy of
//! each message of the turn: one steered into the turn has none of its own. Its row says to a
//! person what [`crate::without_cut_notice`] reads.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    AgentTimelineItemBodyV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineRowV1, AgentTurnFailureReasonV1,
    cut_notice_message::cut_notice_messages, failed_turn_resend::input_given_again,
};
use crate::{AgentClientMessageIdV1, AgentQueuedTurnStateV1, refused_steer_original_id};

/// What a page holds under two IDs, by which it would show that input twice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputShownOnce {
    /// First IDs of all input that waits, or waited, again, less the
    /// messages of a cut turn whose copy left the queue unsent. With them
    /// the messages steered into a cut turn that Dure's notice of the cut
    /// gives again.
    copies: BTreeSet<String>,
    /// Of those, the messages of turns their runtime's replacement cut, the
    /// one that began each and those steered into it, whose copy, queued
    /// since, still waits or a turn took it.
    given: BTreeSet<String>,
    /// A person's messages whose steer their provider refused: each joined a
    /// turn it did not begin, and waits, or waited, under its second ID
    /// since. It stays out whatever became of that copy, for its agent never
    /// had it there. One that began its turn, as the turn's start row on the
    /// page says, is none, whatever an older backend queued under its second
    /// ID.
    refused: BTreeSet<String>,
    /// The failure rows of the turns their runtime's replacement cut, whose
    /// message Dure queued again since, where that copy still waits or a turn
    /// took it: the message that began the turn. The desktop draws each as
    /// one line that says so.
    ///
    /// A copy queued before the failure is an older backend's retry, which no
    /// reader gives, and one that left the queue unsent shows nowhere else:
    /// either leaves its turn as it was.
    pub queued_again: BTreeSet<AgentTimelineItemIdV1>,
}

impl InputShownOnce {
    /// Whether `row` shows what a later row or the queue shows: a notice or a
    /// person's message whose steer was refused, the start and the message
    /// of a turn of
    /// [`Self::queued_again`], and a message steered into a cut turn that
    /// Dure queued again. A notice of a cut turn comes back, like a message
    /// of one, once its copy left the queue unsent. So does the row by which a provider that
    /// came back says again that the turn ended, as stopped: nobody stopped
    /// it, and its failure row already says what became of it.
    #[must_use]
    pub fn leaves_out(&self, row: &AgentTimelineRowV1) -> bool {
        let Some(id) = row.item.client_message_id.as_ref() else {
            return false;
        };
        match &row.item.body {
            AgentTimelineItemBodyV1::Notice { notice, .. } => {
                self.copies.contains(id.as_str()) && notice.kind.given_again()
            }
            AgentTimelineItemBodyV1::Lifecycle {
                state:
                    AgentTimelineLifecycleStateV1::TurnStarted
                    | AgentTimelineLifecycleStateV1::TurnCanceled,
                ..
            } => self.given.contains(id.as_str()),
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } => self.given.contains(id.as_str()) || self.refused.contains(id.as_str()),
            _ => false,
        }
    }
}

/// The first ID of the first message that Dure's notice of a cut holds, where
/// `body`, under that message's second ID `id`, is such a notice with more
/// than one of the turn's messages inside it. The notice that holds one
/// message is that message's copy alone, as any input under a second ID is.
fn cut_told_by<'a>(
    body: &AgentTimelineItemBodyV1,
    id: &'a AgentClientMessageIdV1,
) -> Option<&'a str> {
    let first = refused_steer_original_id(id.as_str())?;
    let AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::User,
        markdown,
    } = body
    else {
        return None;
    };
    (cut_notice_messages(markdown).len() > 1).then_some(first)
}

/// What `rows` hold under two IDs. `queued` names the input that waits in the
/// conversation's queue, for a page that lacks that input's own row.
#[must_use]
pub fn input_shown_once<'a>(
    rows: impl IntoIterator<Item = &'a AgentTimelineRowV1>,
    queued: impl IntoIterator<Item = &'a AgentClientMessageIdV1>,
) -> InputShownOnce {
    let mut copies = BTreeSet::new();
    // The failure row of each turn its runtime's replacement cut, by the
    // message that began it and by each steered into it.
    let mut failed = BTreeMap::new();
    // Those failure rows, with the message that began the turn.
    let mut began = BTreeMap::new();
    // The messages of each turn that has not been cut so far.
    let mut messages: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    // Of those messages, the ones whose copy, queued since, still waits or
    // ran, as its newest queue row says.
    let mut given = BTreeSet::new();
    // The messages that began a turn, and a person's that joined one since.
    let mut started = BTreeSet::new();
    let mut steered = BTreeSet::new();
    // Of those steered, the ones whose provider refused the steer: a copy
    // was queued while no failure of the turn's was known.
    let mut refused = BTreeSet::new();
    for row in rows {
        let Some(id) = row.item.client_message_id.as_ref() else {
            continue;
        };
        match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            } => {
                started.insert(id.as_str());
            }
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(detail),
            } if matches!(
                AgentTurnFailureReasonV1::from_token(detail),
                Some(AgentTurnFailureReasonV1::RuntimeReplaced)
            ) =>
            {
                began.insert(&row.item.item_id, id.as_str());
                failed.insert(id.as_str(), &row.item.item_id);
                let turn = row.item.turn_id.as_ref();
                for message in turn
                    .and_then(|turn| messages.remove(turn.as_str()))
                    .into_iter()
                    .flatten()
                {
                    failed.insert(message, &row.item.item_id);
                }
            }
            body if input_given_again(body) => {
                // Dure's notice of a cut that holds more than one message is
                // the copy of each message of the turn it tells of.
                let told = cut_told_by(body, id).and_then(|first| failed.get(first).copied());
                if let Some(failure) = told {
                    for (message, _) in failed.iter().filter(|(_, of)| **of == failure) {
                        copies.insert((*message).to_string());
                        given.insert((*message).to_string());
                    }
                }
                if let Some(turn) = row.item.turn_id.as_ref() {
                    if matches!(body, AgentTimelineItemBodyV1::Message { .. })
                        && !started.contains(id.as_str())
                    {
                        steered.insert(id.as_str());
                    }
                    messages.entry(turn.as_str()).or_default().push(id.as_str());
                }
            }
            AgentTimelineItemBodyV1::QueuedInput { state } => {
                let Some(first) = refused_steer_original_id(id.as_str()) else {
                    continue;
                };
                copies.insert(first.to_string());
                // A refused steer waits by the refusal, not by a cut of its
                // turn: what becomes of its copy after one changes nothing.
                if refused.contains(first) {
                    continue;
                }
                if !failed.contains_key(first) {
                    if steered.contains(first) {
                        refused.insert(first.to_string());
                    }
                    continue;
                }
                if *state == AgentQueuedTurnStateV1::Canceled {
                    given.remove(first);
                    copies.remove(first);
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
        if refused.contains(first) {
            continue;
        }
        if failed.contains_key(first) {
            given.insert(first.to_string());
        } else if steered.contains(first) {
            refused.insert(first.to_string());
        }
    }
    InputShownOnce {
        // A turn is one line only where the message that began it is given.
        queued_again: given
            .iter()
            .filter_map(|message| failed.get(message.as_str()))
            .filter(|failure| {
                began
                    .get(*failure)
                    .is_some_and(|message| given.contains(*message))
            })
            .map(|failure| (*failure).clone())
            .collect(),
        copies,
        given,
        refused,
    }
}

/// [`input_shown_once`] for a reader that holds one page of a journal at a
/// time, as the phone hub does. A page of older rows may end before the row
/// that says what became of a copy, so a row that only says a cut turn's
/// message was queued proves nothing there: the queue, which every page
/// carries, says what waits. A refused steer needs no more than that row,
/// for it stays out whatever became of its copy.
#[must_use]
pub fn input_shown_once_on_page<'a>(
    rows: &'a [AgentTimelineRowV1],
    queued: impl IntoIterator<Item = &'a AgentClientMessageIdV1> + Clone,
) -> InputShownOnce {
    let says_more = |row: &&AgentTimelineRowV1| {
        !matches!(
            row.item.body,
            AgentTimelineItemBodyV1::QueuedInput {
                state: AgentQueuedTurnStateV1::Queued
            }
        )
    };
    InputShownOnce {
        refused: input_shown_once(rows, queued.clone()).refused,
        ..input_shown_once(rows.iter().filter(says_more), queued)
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
                    &*crate::without_cut_notice(markdown),
                    case.as_written
                        .get(&row.item.item_id)
                        .unwrap_or(markdown)
                        .as_str(),
                    "{}",
                    case.case
                );
            }
        }
    }
}
