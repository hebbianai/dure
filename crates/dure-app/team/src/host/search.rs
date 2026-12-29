//! Search: the messages an asker may read whose text matches.
//!
//! The conversations to search are the ones the rules list for the asker,
//! handed to the store as a plain set. The store matches text and knows
//! nothing of who may read what, and every hit it answers is held to that
//! set again.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::page::{Filling, page_limit};
use super::{Caller, Host, Refusal};
use crate::conversation::{ConversationKind, Message, check_line};
use crate::id::ResourceId;
use crate::names::action;
use crate::policy::{Actor, DenyReason, MAX_PAGE, PageRequest, pass_over};

/// The longest text to search for, in bytes.
pub const MAX_SEARCH_BYTES: usize = 256;
/// The most conversations one search covers. Whoever reads more is told
/// the search was not of all of them, and narrows it to one.
pub const MAX_SEARCHED: usize = 1_000;
/// The most conversations one search looks at to find the ones its asker
/// reads. An agent that works for someone passes over every seat of its own
/// where they have no place.
const MAX_SEARCH_LOOKED: usize = 4 * MAX_SEARCHED;

/// What one search looks for: a text matches that holds every word of it, in
/// any case and anywhere. Every store asks this, so all find the same.
pub struct Sought(Vec<String>);

impl Sought {
    pub fn new(text: &str) -> Self {
        Self(text.split_whitespace().map(lowercase).collect())
    }

    pub fn is_in(&self, body: &str) -> bool {
        let body = lowercase(body);
        self.0.iter().all(|word| body.contains(word))
    }
}

/// `str::to_lowercase`, which slows down several times over from the first
/// character that is not ASCII. A search may read every message there is, so
/// this one copies what has no case, or only ASCII's, in one go.
fn lowercase(text: &str) -> String {
    let mut low = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = simple_case(rest);
        let from = low.len();
        low.push_str(&rest[..end]);
        low[from..].make_ascii_lowercase();
        rest = &rest[end..];
        if let Some(cased) = rest.chars().next() {
            // Its lowercase depends on what stands around it.
            if cased == 'Σ' {
                return text.to_lowercase();
            }
            low.extend(cased.to_lowercase());
            rest = &rest[cased.len_utf8()..];
        }
    }
    low
}

/// How many bytes of `text`, from its start, are ASCII, or characters of three
/// bytes that have no case: punctuation, and the Chinese, Japanese and Korean
/// scripts. Their first bytes tell, which is faster than reading characters.
fn simple_case(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut end = 0;
    while let Some(first) = bytes.get(end) {
        end += match first {
            0x00..=0x7F => 1,
            // U+3000 to U+9FFF, and U+B000 to U+CFFF.
            0xE3..=0xE9 | 0xEB | 0xEC => 3,
            // U+2000 to U+207F, U+AC00 to U+AFFF, and U+D000 to U+D77F.
            0xE2 if bytes[end + 1] <= 0x81 => 3,
            0xEA if bytes[end + 1] >= 0xB0 => 3,
            0xED if bytes[end + 1] <= 0x9D => 3,
            _ => return end,
        };
    }
    end
}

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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hits {
    /// The messages that match, newest first, as they are now.
    pub hits: Vec<Message>,
    /// Where to search on from, when more may match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<SearchCursor>,
    /// Whether every conversation the asker reads was searched. Not so
    /// when they read more than one search covers.
    pub complete: bool,
}

/// What one search asks for.
pub(super) struct Wanted<'a> {
    pub(super) text: &'a str,
    pub(super) kinds: &'a [ConversationKind],
    pub(super) conversation: Option<&'a ResourceId>,
    pub(super) before: Option<&'a SearchCursor>,
    pub(super) limit: usize,
}

/// Searches the conversations `actor` may read, of the kinds asked for, or
/// the one named if they may read it.
pub(super) fn search(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    wanted: &Wanted<'_>,
) -> Result<Hits, Refusal> {
    check_line(wanted.text, MAX_SEARCH_BYTES).map_err(|why| Refusal::InvalidSearch(why.into()))?;
    let (readable, complete) = searched(host, actor, caller, wanted.kinds, wanted.conversation)?;
    let limit = page_limit(wanted.limit);
    let asked: Vec<ResourceId> = readable.iter().cloned().collect();
    // One more than the page holds: it only says that more match.
    let found = host
        .facts
        .search(wanted.text, &asked, wanted.before, limit + 1);
    page(found, &readable, limit, complete)
}

/// The conversations one search covers, and whether those are all the
/// actor reads: the one named, if they may read it, or else the ones the
/// rules list for them, up to [`MAX_SEARCHED`]. Of `kinds` alone when it names
/// any: the messages of the others take no place in a page.
pub(super) fn searched(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    kinds: &[ConversationKind],
    conversation: Option<&ResourceId>,
) -> Result<(BTreeSet<ResourceId>, bool), Refusal> {
    let reads = action::of(action::CONVERSATION_READ);
    let mut readable = BTreeSet::new();
    if let Some(conversation) = conversation {
        host.allow(
            actor,
            reads,
            &host.conversation_ref(conversation),
            &caller.context,
        )?;
        readable.insert(conversation.clone());
        return Ok((readable, true));
    }
    let wanted = |id: &ResourceId| {
        let kind = || host.facts.conversation(id).map(|found| found.kind);
        kinds.is_empty() || kind().is_some_and(|kind| kinds.contains(&kind))
    };
    let mut after = None;
    let mut looked = 0;
    let complete = loop {
        let found = pass_over(
            host.policy,
            host.facts,
            actor,
            &reads,
            &host.scope(),
            &caller.context,
            PageRequest {
                after,
                // One more than a search covers: it only says that there are
                // more.
                limit: MAX_PAGE.min(MAX_SEARCHED + 1 - readable.len()),
            },
        )
        .map_err(|_| Refusal::Denied(DenyReason::UnknownAction))?;
        let ids = found.items.into_iter().map(|conversation| conversation.id);
        readable.extend(ids.filter(wanted));
        looked += found.looked;
        // They come in the order of their ids, so the last is the one more.
        if readable.len() > MAX_SEARCHED {
            readable.pop_last();
            break false;
        }
        match found.stopped {
            None => break true,
            Some(_) if looked >= MAX_SEARCH_LOOKED => break false,
            stopped => after = stopped,
        }
    };
    Ok((readable, complete))
}

/// One page of hits out of what a store answered when asked for one more
/// than the page holds. What the store answered is held to what was asked
/// of it: only messages of the conversations searched, and none that is
/// deleted. A store that answers anything else is wrong, and what it
/// answered wrongly goes no further.
fn page(
    found: Vec<Message>,
    readable: &BTreeSet<ResourceId>,
    limit: usize,
    complete: bool,
) -> Result<Hits, Refusal> {
    let all = found.len();
    let mut found = Filling::up_to(limit).fill(found)?;
    let more = found.len() < all;
    // Before anything is said of a hit, where to search on from included.
    found.retain(|hit| readable.contains(&hit.conversation));
    let next = found.last().filter(|_| more).map(SearchCursor::of);
    let hits = found
        .into_iter()
        .filter(|hit| hit.deleted_at_ms.is_none())
        .collect();
    Ok(Hits {
        hits,
        next,
        complete,
    })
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
            ask: None,
            answers: None,
            replaces: None,
            choices: Vec::new(),
            replaced_by: None,
            device: None,
            sent_at_ms: None,
            signed: None,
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
        let page = page(answered, &readable, 10, true).expect("fits");
        let kept: Vec<(String, u64)> = page
            .hits
            .into_iter()
            .map(|hit| (hit.conversation.to_string(), hit.seq))
            .collect();
        assert_eq!(kept, [("general".to_string(), 1), ("side".to_string(), 3)]);
        assert_eq!((page.next, page.complete), (None, true));

        // Nor is it where to search on from. A page that ends with a hit
        // of a conversation that was not searched goes on from the last
        // one that was, a deleted one included: its place is its reader's
        // to know.
        let answered = vec![
            message("general", 9, false),
            message("side", 8, true),
            message("plans", 7, false),
            message("general", 6, false),
        ];
        let ended = super::page(answered, &readable, 3, true).expect("fits");
        let kept: Vec<u64> = ended.hits.iter().map(|hit| hit.seq).collect();
        assert_eq!(kept, [9]);
        assert_eq!(
            ended.next,
            Some(SearchCursor::of(&message("side", 8, true)))
        );
    }

    #[test]
    fn a_page_holds_what_was_asked_for_and_says_where_to_go_on() {
        let readable: BTreeSet<ResourceId> = [ResourceId::new("general").expect("valid")]
            .into_iter()
            .collect();
        let answered = |count: u64| -> Vec<Message> {
            (1..=count)
                .rev()
                .map(|seq| message("general", seq, false))
                .collect()
        };
        // One more than the page holds was answered: the page is full, and
        // goes on from its own last hit.
        let full = page(answered(3), &readable, 2, false).expect("fits");
        let seqs: Vec<u64> = full.hits.iter().map(|hit| hit.seq).collect();
        assert_eq!(seqs, [3, 2]);
        assert_eq!(
            full.next,
            Some(SearchCursor::of(&message("general", 2, false)))
        );
        assert!(!full.complete);
        // Exactly what the page holds, or fewer: nothing follows.
        for count in [2, 1, 0] {
            let last = page(answered(count), &readable, 2, true).expect("fits");
            assert_eq!((last.hits.len() as u64, last.next), (count, None));
        }
    }

    #[test]
    fn lowercase_is_the_standard_one() {
        for each in char::MIN..=char::MAX {
            let text = format!("Aé{each}B {each}");
            assert_eq!(lowercase(&text), text.to_lowercase(), "{each:?}");
        }
        for text in ["", "ΟΔΟΣ ΟΔΟΣ", "연결 풀 Pool", "İstanbul", "接続 Pool"] {
            assert_eq!(lowercase(text), text.to_lowercase());
        }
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
