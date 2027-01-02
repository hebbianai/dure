//! What can be read from a host. Reading changes nothing.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::audit::AuditPage;
use super::channel_members::ChannelMembersPage;
use super::directory::Place;
use super::entries::MembersPage;
use super::files::fetch;
use super::hello::Hello;
use super::join::PendingJoinsPage;
use super::notify::Chosen;
use super::page::{Filling, page_limit};
use super::read::Listed;
use super::recent::{RecentCursor, RecentPage};
use super::search::{Hits, SearchCursor, Wanted, search};
use super::watch::{Event, Watched, watch};
use super::{Among, Caller, Host, Refusal};
use crate::conversation::{ConversationKind, DeliveryState, Message, Range, Visibility};
use crate::decision::{Decision, MAX_DECISIONS, check_project};
use crate::file::Attachment;
use crate::frame::Cursor;
use crate::id::{Action, AgentRef, AttachmentId, PrincipalId, QuoteId, ResourceId};
use crate::names::action;
use crate::policy::{Actor, Attested, Context, DenyReason, PageRequest, authorized_objects};
use crate::quote::ResolvedQuote;
use crate::resource::ResourceRef;
use crate::wire::or_bare;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "read",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Query {
    /// The conversations the caller may read, in id order, each with what
    /// the caller has not read there yet.
    Conversations {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<ResourceId>,
        limit: usize,
    },
    /// What the host says of the organization, of itself and of the caller.
    Hello,
    /// The membership log after entry `after`: who is in the organization
    /// and who was, for the caller to check. Behind its newest entry come
    /// those kept beside it, in the order this host got them, without the
    /// first `superseded_after`. A host that went back has others there, and
    /// is asked for all of them again.
    Members {
        after: u64,
        #[serde(default)]
        superseded_after: u64,
        limit: usize,
    },
    /// Who asked to join with an invite of the caller's own, and waits.
    PendingJoins {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<PrincipalId>,
        limit: usize,
    },
    /// Who is in a conversation: those with a row of their own there who
    /// may still read it, in principal id order after `after`. Asked only by
    /// whoever may read it.
    ChannelMembers {
        conversation: ResourceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<PrincipalId>,
        limit: usize,
    },
    /// The conversations of `kinds` the caller is in, newest message first,
    /// each with who else is in it ([`RecentPage`]). `after` is the `next`
    /// of the page before.
    Recent {
        kinds: Vec<ConversationKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<RecentCursor>,
        limit: usize,
    },
    /// The person's own saved DM with an agent on their authenticated home.
    /// The same recent page is empty for absent and unreadable conversations.
    DirectWith { agent_id: AgentRef },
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
    /// A conversation's messages, top-level ones and replies alike, in
    /// sequence order: what came anywhere in it, threads too.
    Messages {
        conversation: ResourceId,
        range: Range,
        limit: usize,
    },
    /// One file of one message, for the caller to fetch its bytes. A file
    /// is reached only through a message that carries it.
    Attachment {
        conversation: ResourceId,
        seq: u64,
        attachment: AttachmentId,
    },
    /// The messages the caller may read whose text matches, newest first:
    /// in one conversation, or in all they read, of `kinds` alone when it
    /// names any. `before` is the `next` of the page before.
    Search {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kinds: Vec<ConversationKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<ResourceId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<SearchCursor>,
        limit: usize,
    },
    /// What the caller chose that holds everywhere: what alerts them where
    /// they chose nothing else, and whom they muted.
    Notifications,
    /// What the caller may do on one resource. A client shows the controls
    /// this lists and no others.
    Granted { resource: ResourceRef },
    /// What happened since `cursor` that the caller may see now: at most
    /// `limit` events, and no more than fit in a page. A watcher starts
    /// without a cursor and goes on from the one it is given. Only who may
    /// read the organization watches it.
    Watch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<Cursor>,
        limit: usize,
    },
    /// The audit log after entry `after`, oldest first: at most `limit`
    /// entries at a time.
    Audit { after: u64, limit: usize },
    /// What the person decided for `project`, oldest first (#2846): read by
    /// the person and by their agents, before an agent asks.
    Decisions { project: String },
    /// Resolves one verifiable quote reference to its live person-authored
    /// message (and any question it directly settled), without access to the
    /// rest of the source conversation (#5695).
    Quote { id: QuoteId },
    /// A query this build does not know.
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    remote = "Self",
    tag = "answer",
    content = "with",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Answer {
    Conversations {
        items: Vec<Listed>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<ResourceId>,
        /// Until when the list holds if no relation or standing changes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        valid_until_ms: Option<i64>,
    },
    Hello(Box<Hello>),
    Members(MembersPage),
    PendingJoins(PendingJoinsPage),
    ChannelMembers(ChannelMembersPage),
    Recent(RecentPage),
    Messages(MessagePage),
    Granted(Vec<Action>),
    Watched(Watched),
    Notifications(Chosen),
    Found(Hits),
    Audit(AuditPage),
    /// The file, as the message carries it. The store hands its bytes to
    /// whoever was answered this.
    Attachment(Attachment),
    Decisions(Vec<Decision>),
    Quote(Box<ResolvedQuote>),
    /// An answer a newer host gave that this build does not know.
    #[serde(other)]
    Unknown,
}

impl Answer {
    /// Every message it carries, whole.
    pub fn messages_mut(&mut self) -> Vec<&mut Message> {
        match self {
            Self::Messages(page) => page.messages.iter_mut().collect(),
            Self::Found(found) => found.hits.iter_mut().collect(),
            Self::Watched(watched) => watched
                .events
                .iter_mut()
                .filter_map(|event| match event {
                    Event::Posted(message) | Event::Edited(message) | Event::Deleted(message) => {
                        Some(message)
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Answer::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Answer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        or_bare(deserializer, "answer", |document| {
            Answer::deserialize(document)
        })
    }
}

/// Author-only delivery facts. A missing row makes no promise of routing.
/// A retraction is present only after a version reached an agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDelivery {
    pub seq: u64,
    pub previously_taken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retraction_taken: Option<bool>,
}

/// Messages in sequence order, oldest first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagePage {
    pub messages: Vec<Message>,
    /// Personal message progress, projected from existing delivery records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receipts: Vec<MessageReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_deliveries: Vec<AgentDelivery>,
    /// Quiet interim progress for an unanswered direct conversation, projected
    /// from explicit progress updates and verified active-turn activity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ConversationProgress>,
    /// Whether more messages lie beyond this page, in the direction asked.
    pub more: bool,
    /// For the replies to a message: whether the caller follows that
    /// thread. `None` for a conversation's top-level messages, and for an
    /// agent, which follows nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<bool>,
}

/// Quiet interim progress projected for an unanswered direct conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationProgress {
    /// Only summaries deliberately sent to Work carry this flag. Older
    /// hosts also included excerpts from the agent's conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// When that finding was recorded (Unix milliseconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
    /// When the agent's active turn last recorded verified activity for this
    /// request (Unix milliseconds), used as a quiet age fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MessageReceipt {
    pub seq: u64,
    pub status: MessageStatus,
    /// The active Chat turn accepted this input. Older clients keep showing
    /// the underlying Sent receipt until stronger evidence arrives.
    #[serde(
        default,
        rename = "inSession",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub in_session: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Read,
    Answered,
    #[serde(other)]
    Sent,
}

/// The caller of a question, as if their device had confirmed it. A question
/// is never confirmed, and what it asks about would be: so a device is told
/// and shown what it could confirm, which what guards its keys still bounds.
/// On no device there is nothing to confirm with, and this gives nothing.
fn confirmable(caller: &Caller) -> Caller {
    Caller {
        context: Context {
            attested: Attested::Present,
            ..caller.context.clone()
        },
        ..caller.clone()
    }
}

/// Answers one query, or says why not.
pub fn answer(host: &Host<'_>, caller: &Caller, query: &Query) -> Result<Answer, Refusal> {
    answer_framed(host, caller, query, &[])
}

/// Answers one query a member's frame carried, which relies on `frame`
/// besides what the query is. That is asked where what the query relies on
/// is: once where the caller stands is settled.
pub(super) fn answer_framed(
    host: &Host<'_>,
    caller: &Caller,
    query: &Query,
    frame: &[String],
) -> Result<Answer, Refusal> {
    let place = host
        .place(caller)
        .map_err(|refusal| match (refusal, query) {
            // All that someone who is gone may still read.
            (Refusal::Revoked { proof, .. }, Query::Members { after, limit, .. })
                if caller.acting.is_none() =>
            {
                let entries = host.log_until(&proof, *after, *limit);
                Refusal::Revoked { proof, entries }
            }
            (refusal, _) => refusal,
        })?;
    if place == Place::Waits && query != &Query::Hello {
        return Err(DenyReason::Standing.into());
    }
    host.offers(caller, query.requires())?;
    host.speaks(frame)?;
    let caller = &confirmable(caller);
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
                    limit: page_limit(*limit),
                },
            )
            .map_err(|_| Refusal::Denied(DenyReason::UnknownAction))?;
            let items = page
                .items
                .iter()
                .filter_map(|conversation| host.facts.conversation(&conversation.id))
                .map(|conversation| host.listed(&actor.principal, conversation))
                .collect();
            Ok(Answer::Conversations {
                items,
                next: page.next,
                valid_until_ms: page.valid_until_ms,
            })
        }
        Query::Hello => host
            .hello(place, &actor, caller)
            .map(|hello| Answer::Hello(Box::new(hello))),
        Query::Members {
            after,
            superseded_after,
            limit,
        } => host
            .members_page(&actor, &caller.context, *after, *superseded_after, *limit)
            .map(Answer::Members),
        Query::PendingJoins { after, limit } => host
            .pending_joins_page(&actor, &caller.context, after.as_ref(), *limit)
            .map(Answer::PendingJoins),
        Query::ChannelMembers {
            conversation,
            after,
            limit,
        } => {
            // Before anything of the conversation is looked up: whoever may
            // not read it is told the same whether or not it exists.
            read(host, &actor, caller, conversation)?;
            let now_ms = caller.context.now_ms;
            host.channel_members(conversation, after.as_ref(), *limit, now_ms)
                .map(Answer::ChannelMembers)
        }
        Query::Recent {
            kinds,
            after,
            limit,
        } => Ok(Answer::Recent(host.recent(
            &actor.principal,
            kinds,
            after.as_ref(),
            *limit,
        ))),
        Query::DirectWith { agent_id } => {
            Ok(Answer::Recent(host.direct_with(&actor, caller, agent_id)))
        }
        Query::Timeline {
            conversation,
            range,
            limit,
        } => {
            let among = Among::TopLevel;
            messages(host, &actor, caller, conversation, among, *range, *limit)
                .map(Answer::Messages)
        }
        Query::Thread {
            conversation,
            root,
            range,
            limit,
        } => {
            let among = Among::Replies(*root);
            let page = messages(host, &actor, caller, conversation, among, *range, *limit)?;
            let follows = || {
                let thread = host.thread_of(conversation, *root);
                thread.is_ok_and(|root| host.following(&actor.principal, &root))
            };
            Ok(Answer::Messages(MessagePage {
                following: caller.acting.is_none().then(follows),
                ..page
            }))
        }
        Query::Messages {
            conversation,
            range,
            limit,
        } => {
            let among = Among::All;
            messages(host, &actor, caller, conversation, among, *range, *limit)
                .map(Answer::Messages)
        }
        Query::Attachment {
            conversation,
            seq,
            attachment,
        } => fetch(host, &actor, caller, conversation, *seq, attachment).map(Answer::Attachment),
        Query::Search {
            text,
            kinds,
            conversation,
            before,
            limit,
        } => {
            let wanted = Wanted {
                text,
                kinds,
                conversation: conversation.as_ref(),
                before: before.as_ref(),
                limit: *limit,
            };
            search(host, &actor, caller, &wanted).map(Answer::Found)
        }
        Query::Notifications => {
            // A person's own choices, read by that person: an agent has
            // none, and is not told its owner's.
            if caller.acting.is_some() {
                return Err(Refusal::PersonOnly);
            }
            host.chosen(&actor, &caller.context)
                .map(Answer::Notifications)
        }
        Query::Granted { resource } => {
            let granted = host
                .policy
                .actions()
                .filter(|(_, spec)| spec.on == resource.kind)
                .filter(|(action, _)| {
                    host.allows(&actor, (*action).clone(), resource, &caller.context)
                })
                .filter(|(action, _)| match action.as_str() {
                    action::CONVERSATION_CREATE => {
                        host.channel_available(&actor, Visibility::Private)
                    }
                    action::MEMBER_INVITE => host.can_invite(&actor),
                    _ => true,
                })
                .map(|(action, _)| action.clone())
                .collect();
            Ok(Answer::Granted(granted))
        }
        Query::Watch { cursor, limit } => {
            // The log is the organization's: whoever has no place in it
            // learns nothing from it, not even how much happened.
            host.allow(
                &actor,
                action::of(action::ORGANIZATION_READ),
                &host.organization_ref(),
                &caller.context,
            )?;
            watch(host, &actor, caller, cursor.as_ref(), *limit).map(Answer::Watched)
        }
        Query::Audit { after, limit } => host
            .audit_page(&actor, &caller.context, *after, *limit)
            .map(Answer::Audit),
        // Offered only in a person's own workspace, and read by the person:
        // an agent learns what was decided for its own project when its
        // question waits, from the backend that names that project, and
        // never what was decided for another.
        Query::Decisions { project } => {
            if caller.acting.is_some() {
                return Err(Refusal::PersonOnly);
            }
            check_project(project).map_err(|why| Refusal::InvalidDecision(why.into()))?;
            let decisions = host.facts.decisions(project, MAX_DECISIONS);
            Ok(Answer::Decisions(decisions))
        }
        Query::Quote { id } => host
            .resolve_quote(&actor, caller, id)
            .map(|quote| Answer::Quote(Box::new(quote))),
        Query::Unsupported => Err(Refusal::Unsupported),
    }
}

pub(super) fn read(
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

/// A page of the messages `among` a conversation's places in `range`, for
/// whoever may read the conversation.
fn messages(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    conversation: &ResourceId,
    among: Among,
    range: Range,
    limit: usize,
) -> Result<MessagePage, Refusal> {
    read(host, actor, caller, conversation)?;
    if range == Range::Unknown {
        return Err(Refusal::Unsupported);
    }
    let limit = page_limit(limit);
    let found = host.facts.messages(conversation, among, range, limit + 1);
    let mut page = page(found, range, limit)?;
    for message in &page.messages {
        if message.author != actor.principal || caller.acting.is_some() {
            continue;
        }
        let mut projection = None;
        for delivery in host.facts.message_deliveries(conversation, message.seq) {
            if !matches!(
                delivery.state,
                DeliveryState::Pending | DeliveryState::Held | DeliveryState::Taken
            ) || delivery.retracted() != message.deleted_at_ms.is_some()
            {
                continue;
            }
            let row = projection.get_or_insert(AgentDelivery {
                seq: message.seq,
                previously_taken: false,
                retraction_taken: None,
            });
            row.previously_taken |= delivery
                .update
                .as_ref()
                .is_some_and(|u| u.previous.is_some());
            if delivery.retracted() {
                *row.retraction_taken.get_or_insert(true) &= delivery.state == DeliveryState::Taken
                    && delivery.update.as_ref().is_some_and(|update| update.read);
            }
        }
        page.agent_deliveries.extend(projection);
    }
    Ok(page)
}

/// One page out of `limit + 1` messages read in sequence order: the extra
/// one only says that more exist, on the side the range reads away from.
/// A page of `messages`, oldest first, as many as fit: the newest of them, or
/// those before a point, from the newest back; those after a point from the
/// oldest on.
fn page(messages: Vec<Message>, range: Range, limit: usize) -> Result<MessagePage, Refusal> {
    let found = messages.len();
    let mut filling = Filling::up_to(limit);
    let messages = match range {
        Range::Latest | Range::Before(_) => {
            let mut newest = filling.fill(messages.into_iter().rev())?;
            newest.reverse();
            newest
        }
        Range::After(_) | Range::Unknown => filling.fill(messages)?,
    };
    Ok(MessagePage {
        more: messages.len() < found,
        messages,
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: None,
        following: None,
    })
}
