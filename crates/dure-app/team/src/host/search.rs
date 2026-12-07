//! Search: the messages an asker may read whose text matches.
//!
//! The conversations to search are the ones the rules list for the asker,
//! handed to the store as a plain set. The store matches text and knows
//! nothing of who may read what, and every hit it answers is held to that
//! set again.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{Caller, Host, Refusal};
use crate::conversation::{Message, check_line};
use crate::id::ResourceId;
use crate::names::action;
use crate::policy::{Actor, DenyReason, MAX_PAGE, PageRequest, authorized_objects};

/// The longest text to search for, in bytes.
pub const MAX_SEARCH_BYTES: usize = 256;
/// The most conversations one search covers. Whoever reads more is told
/// the search was not of all of them, and narrows it to one.
pub const MAX_SEARCHED: usize = 1_000;

/// Where a page of hits ended: the place of its last hit in the one order
/// hits come in, newest first by time, then by conversation and sequence
/// number.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCursor {
    pub at_ms: i64,
    pub conversation: ResourceId,
    pub seq: u64,
}

impl SearchCursor {
    /// The place of `message` in the order hits come in.
    pub fn of(message: &Message) -> Self {
        Self {
            at_ms: message.created_at_ms,
            conversation: message.conversation.clone(),
            seq: message.seq,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hits {
    /// The messages that match, newest first, as they are now.
    pub hits: Vec<Message>,
    /// Where to search on from, when more may match.
    pub next: Option<SearchCursor>,
    /// Whether every conversation the asker reads was searched. Not so
    /// when they read more than one search covers.
    pub complete: bool,
}

/// What one search asks for.
pub(super) struct Wanted<'a> {
    pub(super) text: &'a str,
    pub(super) conversation: Option<&'a ResourceId>,
    pub(super) before: Option<&'a SearchCursor>,
    pub(super) limit: usize,
}

/// Searches the conversations `actor` may read, or the one named if they
/// may read it.
pub(super) fn search(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    wanted: &Wanted<'_>,
) -> Result<Hits, Refusal> {
    check_line(wanted.text, MAX_SEARCH_BYTES).map_err(Refusal::InvalidSearch)?;
    let reads = action::of(action::CONVERSATION_READ);
    let mut readable = BTreeSet::new();
    let mut complete = true;
    match wanted.conversation {
        Some(conversation) => {
            host.allow(
                actor,
                reads,
                &host.conversation_ref(conversation),
                &caller.context,
            )?;
            readable.insert(conversation.clone());
        }
        None => {
            let mut after = None;
            for _ in 0..MAX_SEARCHED / MAX_PAGE {
                let page = authorized_objects(
                    host.policy,
                    host.facts,
                    actor,
                    &reads,
                    &host.scope(),
                    &caller.context,
                    PageRequest {
                        after,
                        limit: MAX_PAGE,
                    },
                )
                .map_err(|_| Refusal::Denied(DenyReason::UnknownAction))?;
                readable.extend(page.items.into_iter().map(|conversation| conversation.id));
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            complete = after.is_none();
        }
    }

    let limit = wanted.limit.clamp(1, MAX_PAGE);
    let searched: Vec<ResourceId> = readable.iter().cloned().collect();
    let mut found = host
        .facts
        .search(wanted.text, &searched, wanted.before, limit + 1);
    let more = found.len() > limit;
    found.truncate(limit);
    let next = found.last().filter(|_| more).map(SearchCursor::of);
    Ok(Hits {
        hits: held(found, &readable),
        next,
        complete,
    })
}

/// Holds what a store answered to what was asked of it: only messages of
/// the conversations searched, and none that is deleted. A store that
/// answers anything else is wrong, and what it answered wrongly goes no
/// further.
fn held(found: Vec<Message>, readable: &BTreeSet<ResourceId>) -> Vec<Message> {
    found
        .into_iter()
        .filter(|hit| readable.contains(&hit.conversation) && hit.deleted_at_ms.is_none())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{ClientId, PrincipalId};

    fn message(conversation: &str, seq: u64, deleted: bool) -> Message {
        Message {
            id: ResourceId::new(format!("msg-{conversation}-{seq}")).expect("valid"),
            conversation: ResourceId::new(conversation).expect("valid"),
            seq,
            thread_root: None,
            author: PrincipalId::new("prn-mina").expect("valid"),
            on_behalf_of: Vec::new(),
            body: "the plan".to_string(),
            mentions: Vec::new(),
            client_id: ClientId::new(format!("c-{seq}")).expect("valid"),
            created_at_ms: 1_000,
            edited_at_ms: None,
            deleted_at_ms: deleted.then_some(2_000),
            replies: 0,
            not_delivered: Vec::new(),
            reactions: Vec::new(),
            attachments: Vec::new(),
        }
    }

    #[test]
    fn what_a_store_answers_wrongly_goes_no_further() {
        let readable: BTreeSet<ResourceId> = ["general", "side"]
            .into_iter()
            .map(|id| ResourceId::new(id).expect("valid"))
            .collect();
        let answered = vec![
            message("general", 1, false),
            // A conversation that was not searched, and a deleted message.
            message("plans", 1, false),
            message("side", 2, true),
            message("side", 3, false),
        ];
        let kept: Vec<(String, u64)> = held(answered, &readable)
            .into_iter()
            .map(|hit| (hit.conversation.to_string(), hit.seq))
            .collect();
        assert_eq!(kept, [("general".to_string(), 1), ("side".to_string(), 3)]);
    }

    #[test]
    fn hits_have_one_order() {
        let place = |at_ms, conversation: &str, seq| SearchCursor {
            at_ms,
            conversation: ResourceId::new(conversation).expect("valid"),
            seq,
        };
        // By time, then by conversation, then by sequence number.
        assert!(place(2_000, "a", 1) > place(1_000, "z", 9));
        assert!(place(1_000, "b", 1) > place(1_000, "a", 9));
        assert!(place(1_000, "a", 2) > place(1_000, "a", 1));
        assert_eq!(
            SearchCursor::of(&message("general", 4, false)),
            place(1_000, "general", 4)
        );
    }
}
