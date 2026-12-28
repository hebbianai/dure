//! The conversations a reader is in, newest message first (#2651): the list
//! a client shows before it opens one. A row says what the conversation is
//! and who else is in it, so that it reads the same with one other party or,
//! later, with many.

use serde::{Deserialize, Serialize};

use super::ask::MAX_OPEN_ASKS;
use super::page::page_limit;
use super::{Caller, Host};
use crate::conversation::{Conversation, ConversationKind, beginning, dm_parties};
use crate::id::{AgentRef, OrgId, PrincipalId, PrincipalKind, ResourceId};
use crate::policy::Actor;

/// The most characters of the newest message a row carries.
pub const RECENT_TEXT_CHARACTERS: usize = 280;

/// Where a page of the list starts: right after the conversation whose
/// newest message came at `at_ms`, in the order of the list.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentCursor {
    pub at_ms: i64,
    pub conversation: ResourceId,
}

/// A page of the list, newest first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentPage {
    pub organization_id: OrgId,
    /// The kinds of conversation listed, of those asked for: a client that
    /// asked for more learns which this host does not list yet.
    pub kinds: Vec<ConversationKind>,
    pub items: Vec<Recent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<RecentCursor>,
}

/// One conversation in the list.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recent {
    pub conversation: ResourceId,
    pub kind: ConversationKind,
    /// Who else is in it, never the reader.
    pub with: Vec<Party>,
    /// Its newest message, when it is still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<Newest>,
    /// The person took back or deleted all they wrote since the agent's last
    /// answer, and their backend knows of none still on its way to the
    /// agent. The preview stays as written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub messages_withdrawn: bool,
    /// The person's backend knows that the agent has all they wrote since
    /// its last answer, besides what they withdrew: nothing of theirs still
    /// waits for it, answered or not. What the agent has written after
    /// counts as settled, also where nobody knew whether it arrived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub messages_received: bool,
    /// The person's backend knows of something they wrote since the agent
    /// last wrote, and did not take back, that nobody knows whether the
    /// agent has (#4301): its hand-over ended without an answer, and Dure
    /// does not give it again by itself. The row then says neither of the
    /// two above, and waits for the person until the agent writes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub messages_unconfirmed: bool,
    /// How many messages came after the reader's read mark.
    pub unread: u64,
    /// How many questions there wait for an answer, at most
    /// [`MAX_OPEN_ASKS`]: the row waits until they are answered, not only
    /// until it is read.
    #[serde(default)]
    pub asking: usize,
    pub last_read_seq: u64,
}

/// Someone in a conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Party {
    pub principal: PrincipalId,
    pub kind: PrincipalKind,
    /// An agent's id on its home, when the host knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentRef>,
    /// The name its home last knew an agent by. The home fills it in: the
    /// core keeps no names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether an agent's home still runs it. The home fills it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<bool>,
    /// The provider an agent runs on, by its id, and the name of the project
    /// it works in (#3622). The home fills them in, also for an agent it
    /// removed, while it has its record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// The newest message of a conversation, as a row shows it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Newest {
    pub seq: u64,
    pub at_ms: i64,
    pub author: PrincipalId,
    /// Its beginning, cut at a word ([`RECENT_TEXT_CHARACTERS`]).
    pub text: String,
    /// How many files it carries.
    pub files: usize,
}

impl Host<'_> {
    /// The conversations of `kinds` that `reader` is in, newest message
    /// first, after `after` when it names one. Direct conversations are the
    /// one kind listed yet: those are their two parties' alone. A
    /// conversation shows once a message is in it.
    pub(super) fn recent(
        &self,
        reader: &PrincipalId,
        kinds: &[ConversationKind],
        after: Option<&RecentCursor>,
        limit: usize,
    ) -> RecentPage {
        let listed: Vec<ConversationKind> = kinds
            .contains(&ConversationKind::Dm)
            .then_some(ConversationKind::Dm)
            .into_iter()
            .collect();
        let limit = page_limit(limit);
        let found = if listed.is_empty() {
            Vec::new()
        } else {
            let before = after.map(|cursor| (cursor.at_ms, &cursor.conversation));
            self.facts.direct_newest(reader, before, limit + 1)
        };
        let next = (found.len() > limit)
            .then(|| found.get(limit - 1))
            .flatten()
            .map(|(conversation, at_ms)| RecentCursor {
                at_ms: *at_ms,
                conversation: conversation.id.clone(),
            });
        let items = found
            .into_iter()
            .take(limit)
            .map(|(conversation, _)| self.recent_row(reader, conversation))
            .collect();
        RecentPage {
            organization_id: self.organization.clone(),
            kinds: listed,
            items,
            next,
        }
    }

    /// Look up one existing DM by both parties. No request can choose
    /// either the person or the agent's home. Never open or seat anyone.
    pub(super) fn direct_with(
        &self,
        actor: &Actor,
        caller: &Caller,
        agent: &AgentRef,
    ) -> RecentPage {
        let reader = &actor.principal;
        let find = || {
            let home = caller.home.as_ref().filter(|_| caller.acting.is_none())?;
            let other = self.facts.agent_principal(home, agent)?;
            let parties = dm_parties(reader, &other);
            let id = self.facts.dm_between(&parties)?;
            super::query::read(self, actor, caller, &id).ok()?;
            let row = self.facts.conversation(&id)?;
            (row.kind == ConversationKind::Dm
                && row.parties.as_ref() == Some(&parties)
                && row.last_seq > 0)
                .then(|| self.recent_row(reader, row))
        };
        RecentPage {
            organization_id: self.organization.clone(),
            kinds: vec![ConversationKind::Dm],
            items: find().into_iter().collect(),
            next: None,
        }
    }

    fn recent_row(&self, reader: &PrincipalId, conversation: Conversation) -> Recent {
        let with = conversation
            .parties
            .iter()
            .flatten()
            .filter(|party| *party != reader)
            .filter_map(|party| self.party(party))
            .collect();
        let newest = self
            .facts
            .message(&conversation.id, conversation.last_seq)
            .map(|message| Newest {
                seq: message.seq,
                at_ms: message.created_at_ms,
                author: message.author,
                text: beginning(&message.body, RECENT_TEXT_CHARACTERS),
                files: message.attachments.len(),
            });
        let asking = self.facts.open_asks(&conversation.id, MAX_OPEN_ASKS).len();
        let listed = self.listed(reader, conversation);
        Recent {
            conversation: listed.conversation.id,
            kind: listed.conversation.kind,
            with,
            newest,
            messages_withdrawn: false,
            messages_received: false,
            messages_unconfirmed: false,
            unread: listed.unread,
            asking,
            last_read_seq: listed.last_read_seq,
        }
    }

    /// Someone in a conversation, as far as this host knows them.
    fn party(&self, principal: &PrincipalId) -> Option<Party> {
        let found = self.facts.principal(principal)?;
        let agent_id = found
            .kind
            .is(PrincipalKind::AGENT)
            .then(|| self.facts.agent_home(principal))
            .flatten()
            .map(|(_, agent)| agent);
        Some(Party {
            principal: principal.clone(),
            kind: found.kind,
            agent_id,
            name: None,
            here: None,
            provider: None,
            project: None,
        })
    }
}
