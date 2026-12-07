//! What can be read from a host. Reading changes nothing.

use serde::{Deserialize, Serialize};

use super::{Caller, Host, Refusal};
use crate::conversation::{Conversation, Message, Range};
use crate::id::{Action, ResourceId};
use crate::names::action;
use crate::policy::{Actor, DenyReason, MAX_PAGE, PageRequest, authorized_objects};
use crate::resource::ResourceRef;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "read",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Query {
    /// The conversations the caller may read, in id order.
    Conversations {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<ResourceId>,
        limit: usize,
    },
    /// A conversation's top-level messages.
    Timeline {
        conversation: ResourceId,
        range: Range,
        limit: usize,
    },
    /// The replies to one top-level message.
    Thread {
        conversation: ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    },
    /// What the caller may do on one resource. A client shows the controls
    /// this lists and no others.
    Granted { resource: ResourceRef },
    /// A query this build does not know.
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    Conversations {
        items: Vec<Conversation>,
        next: Option<ResourceId>,
        /// Until when the list holds if no relation or standing changes.
        valid_until_ms: Option<i64>,
    },
    Messages(MessagePage),
    Granted(Vec<Action>),
}

/// Messages in sequence order, oldest first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    /// Whether more messages lie beyond this page, in the direction asked.
    pub more: bool,
}

/// Answers one query, or says why not.
pub fn answer(host: &Host<'_>, caller: &Caller, query: &Query) -> Result<Answer, Refusal> {
    // A read is answered as whoever a write would be carried out as: an
    // agent with its requesters, its managers and its own seats.
    let actor = host.asked(caller)?.actor;
    match query {
        Query::Conversations { after, limit } => {
            let page = authorized_objects(
                host.policy,
                host.facts,
                &actor,
                &action::of(action::CONVERSATION_READ),
                &host.scope(),
                &caller.context,
                PageRequest {
                    after: after.clone(),
                    limit: *limit,
                },
            )
            .map_err(|_| Refusal::Denied(DenyReason::UnknownAction))?;
            let items = page
                .items
                .iter()
                .filter_map(|conversation| host.facts.conversation(&conversation.id))
                .collect();
            Ok(Answer::Conversations {
                items,
                next: page.next,
                valid_until_ms: page.valid_until_ms,
            })
        }
        Query::Timeline {
            conversation,
            range,
            limit,
        } => {
            read(host, &actor, caller, conversation)?;
            let limit = (*limit).clamp(1, MAX_PAGE);
            Ok(page(
                host.facts.timeline(conversation, *range, limit + 1),
                *range,
                limit,
            ))
        }
        Query::Thread {
            conversation,
            root,
            range,
            limit,
        } => {
            read(host, &actor, caller, conversation)?;
            let limit = (*limit).clamp(1, MAX_PAGE);
            Ok(page(
                host.facts.replies(conversation, *root, *range, limit + 1),
                *range,
                limit,
            ))
        }
        Query::Granted { resource } => {
            let granted = host
                .policy
                .actions()
                .filter(|(_, spec)| spec.on == resource.kind)
                .filter(|(action, _)| {
                    host.allows(&actor, (*action).clone(), resource, &caller.context)
                })
                .map(|(action, _)| action.clone())
                .collect();
            Ok(Answer::Granted(granted))
        }
        Query::Unsupported => Err(Refusal::Unsupported),
    }
}

fn read(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    conversation: &ResourceId,
) -> Result<(), Refusal> {
    let place = host.conversation_ref(conversation);
    host.allow(
        actor,
        action::of(action::CONVERSATION_READ),
        &place,
        &caller.context,
    )
    .map(|_| ())
}

/// One page out of `limit + 1` messages read in sequence order: the extra
/// one only says that more exist, on the side the range reads away from.
fn page(mut messages: Vec<Message>, range: Range, limit: usize) -> Answer {
    let more = messages.len() > limit;
    if more {
        match range {
            // The newest, or the ones before a point: the extra is the oldest.
            Range::Latest | Range::Before(_) => {
                messages.remove(0);
            }
            Range::After(_) => messages.truncate(limit),
        }
    }
    Answer::Messages(MessagePage { messages, more })
}
