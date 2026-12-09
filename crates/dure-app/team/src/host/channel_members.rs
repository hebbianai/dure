//! Who is in a conversation (D0 10, `conversations.members.v1`): a channel's
//! or a direct conversation's members, for whoever may read it.
//!
//! Someone is in a conversation by a row of their own on it, and while they
//! may still read it. A row for a set lists nobody: an open channel lets the
//! whole organization read it, and its members are those who joined or were
//! added. Who is in a channel is the host's word, signed by nobody (D0 12).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Host;
use super::Refusal;
use super::page::{Filling, page_limit};
use crate::id::{PrincipalId, ResourceId, RoleName};
use crate::names::action;
use crate::policy::Subject;

/// One who is in a conversation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChannelMember {
    pub principal: PrincipalId,
    /// The roles of their own rows on the conversation, in name order:
    /// `conversation.member`, `conversation.viewer` or `agent.seat`, and
    /// whatever else such a row gives.
    pub roles: Vec<RoleName>,
}

/// A page of who is in a conversation, in principal id order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChannelMembersPage {
    pub members: Vec<ChannelMember>,
    /// Where the next page goes on from, when more may follow. It is the
    /// last one looked at, who may be someone with a row there who can no
    /// longer read it and so is not listed: only a caller who reads the
    /// conversation is ever told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<PrincipalId>,
}

impl Host<'_> {
    /// Who is in `conversation` after `after`: at most `limit` of those with
    /// a row of their own there, each kept if they may read it now
    /// ([`Host::may`]: as themselves, under the agents that manage them, on
    /// behalf of nobody, on no device and then on each of theirs in use).
    /// Whoever asks was let read it first, so this tells them nothing of a
    /// conversation they may not read. It reads only that conversation's
    /// rows, and the rows and standing of those it looks at.
    pub(super) fn channel_members(
        &self,
        conversation: &ResourceId,
        after: Option<&PrincipalId>,
        limit: usize,
        now_ms: i64,
    ) -> Result<ChannelMembersPage, Refusal> {
        let place = self.conversation_ref(conversation);
        let limit = page_limit(limit);
        // One more than is looked at says whether there is more.
        let mut candidates = self.facts.holders(&place, None, after, limit + 1);
        let more = candidates.len() > limit;
        candidates.truncate(limit);
        let mut filling = Filling::up_to(limit);
        let mut members: Vec<ChannelMember> = Vec::new();
        for principal in &candidates {
            if !self.may(principal, action::CONVERSATION_READ, &place, now_ms) {
                continue;
            }
            let roles: BTreeSet<RoleName> = self
                .facts
                .own_rows(principal, &place)
                .into_iter()
                .filter(|row| matches!(&row.subject, Subject::Principal { id } if id == principal))
                .map(|row| row.role)
                .collect();
            let member = ChannelMember {
                principal: principal.clone(),
                roles: roles.into_iter().collect(),
            };
            if !filling.takes(&member)? {
                // Full: the next page goes on after the last on this one.
                let next = members.last().map(|member| member.principal.clone());
                return Ok(ChannelMembersPage { members, next });
            }
            members.push(member);
        }
        Ok(ChannelMembersPage {
            members,
            next: candidates.last().filter(|_| more).cloned(),
        })
    }
}
