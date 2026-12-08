//! What a host writes to its audit log, and reading it.
//!
//! - What changes who is where, an agent's place, or what the organization
//!   set is recorded each time it changes something.
//! - What is read and written in a conversation is recorded once per
//!   window for each reader or writer, and not at all for whoever may read
//!   the audit themselves: it is a record of what others did.
//! - What an agent reads or writes is recorded with the people it was
//!   working for, whoever owns it.
//! - A denial is recorded once per window, whoever was denied, and only so
//!   many of them for one caller in one window: a person and every agent
//!   their backend speaks for, together.

use serde::{Deserialize, Serialize};

use super::{Caller, Change, Command, Host, Query, Refusal};
use crate::audit::{
    AuditEntry, AuditRecord, Denial, GENESIS, MAX_DENIALS_RECORDED, seal, window_start,
};
use crate::names::action;
use crate::policy::{Actor, Context, DenyReason, MAX_PAGE};
use crate::resource::ResourceRef;

/// What was asked of a host.
#[derive(Clone, Copy, Debug)]
pub enum Request<'a> {
    Command(&'a Command),
    Query(&'a Query),
}

/// A page of the audit log, oldest first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    /// Whether more entries follow the last one of this page.
    pub more: bool,
}

/// How often what was asked is recorded.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Kept {
    /// Each time it changes something.
    Each,
    /// Once per window for each one who asks.
    Once,
    /// Once per window for each one who asks, and not at all for whoever
    /// may read the audit themselves: what others read and wrote.
    OthersOnce,
}

impl Host<'_> {
    /// What a request attempts, on what, and how often that is recorded.
    /// `None` for what the audit does not record: what a person says of
    /// themselves, a backend's own housekeeping, and lists that show no
    /// conversation's content.
    fn attempted(&self, request: Request<'_>) -> Option<(&'static str, ResourceRef, Kept)> {
        let organization = || self.organization_ref();
        let within = |id| self.conversation_ref(id);
        Some(match request {
            Request::Command(command) => match command {
                Command::CreateChannel { .. } => {
                    (action::CONVERSATION_CREATE, organization(), Kept::Each)
                }
                Command::OpenDm { .. } => (action::DM_OPEN, organization(), Kept::Each),
                Command::Join { conversation } => {
                    (action::CONVERSATION_JOIN, within(conversation), Kept::Each)
                }
                Command::Leave { conversation } => {
                    (action::CONVERSATION_LEAVE, within(conversation), Kept::Each)
                }
                Command::AddMember { conversation, .. } => (
                    action::CONVERSATION_MEMBER_ADD,
                    within(conversation),
                    Kept::Each,
                ),
                Command::Seal { .. } => (action::ORGANIZATION_MANAGE, organization(), Kept::Each),
                Command::Invite { .. } => (action::MEMBER_INVITE, organization(), Kept::Each),
                Command::ConfirmMember { .. } => {
                    (action::MEMBER_CONFIRM, organization(), Kept::Each)
                }
                Command::RemoveMember { .. } => (action::MEMBER_REVOKE, organization(), Kept::Each),
                Command::LeaveOrganization { .. } => {
                    (action::ORGANIZATION_LEAVE, organization(), Kept::Each)
                }
                Command::RegisterAgent { .. } => {
                    (action::AGENT_REGISTER, organization(), Kept::Each)
                }
                Command::SetManagers { agent, .. } => {
                    (action::AGENT_REPRESENT, self.agent_ref(agent), Kept::Each)
                }
                Command::SeatAgent { conversation, .. }
                | Command::UnseatAgent { conversation, .. } => {
                    (action::AGENT_SEAT_ADD, within(conversation), Kept::Each)
                }
                Command::Moderate { conversation, .. } => {
                    (action::MESSAGE_MODERATE, within(conversation), Kept::Each)
                }
                Command::SetLimit { .. } | Command::SetRetention { .. } => {
                    (action::ORGANIZATION_MANAGE, organization(), Kept::Each)
                }
                Command::Post {
                    conversation,
                    thread,
                    ..
                } => {
                    let posts = if thread.is_some() {
                        action::THREAD_REPLY
                    } else {
                        action::MESSAGE_POST
                    };
                    (posts, within(conversation), Kept::OthersOnce)
                }
                Command::Edit { conversation, .. } => (
                    action::MESSAGE_EDIT_OWN,
                    within(conversation),
                    Kept::OthersOnce,
                ),
                Command::Delete { conversation, .. } => (
                    action::MESSAGE_DELETE_OWN,
                    within(conversation),
                    Kept::OthersOnce,
                ),
                Command::React { conversation, .. } => {
                    (action::REACTION_ADD, within(conversation), Kept::OthersOnce)
                }
                Command::Upload { conversation, .. } => {
                    (action::FILE_UPLOAD, within(conversation), Kept::OthersOnce)
                }
                Command::Settle { .. }
                | Command::MarkRead { .. }
                | Command::SetNotifications { .. }
                | Command::MutePerson { .. }
                | Command::FollowThread { .. }
                | Command::Unsupported => return None,
            },
            Request::Query(query) => match query {
                Query::Timeline { conversation, .. }
                | Query::Thread { conversation, .. }
                | Query::Search {
                    conversation: Some(conversation),
                    ..
                } => (
                    action::CONVERSATION_READ,
                    within(conversation),
                    Kept::OthersOnce,
                ),
                Query::Attachment { conversation, .. } => {
                    (action::FILE_READ, within(conversation), Kept::OthersOnce)
                }
                // What happened in every conversation the asker reads, and
                // what was said in any of them.
                Query::Watch { .. }
                | Query::Search {
                    conversation: None, ..
                } => (action::ORGANIZATION_READ, organization(), Kept::OthersOnce),
                // Reading the audit is recorded for everyone who does.
                Query::Audit { .. } => (action::AUDIT_READ, organization(), Kept::Once),
                Query::Conversations { .. }
                | Query::Members { .. }
                | Query::PendingJoins { .. }
                | Query::Granted { .. }
                | Query::Notifications
                | Query::Unsupported => return None,
            },
        })
    }

    /// Whether `actor` may read the audit themselves, were they to ask
    /// for it and confirm it ([`Host::may`]). No agent may.
    fn reads_audit(&self, actor: &Actor, now_ms: i64) -> bool {
        let reads = action::of(action::AUDIT_READ);
        self.may(&actor.principal, reads, &self.organization_ref(), now_ms)
    }

    /// A page of the audit log after entry `after`, for whoever may read
    /// it.
    pub(super) fn audit_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: u64,
        limit: usize,
    ) -> Result<AuditPage, Refusal> {
        self.allow(
            actor,
            action::of(action::AUDIT_READ),
            &self.organization_ref(),
            context,
        )?;
        let limit = limit.clamp(1, MAX_PAGE);
        let mut entries = self.facts.audit_after(after, limit + 1);
        let more = entries.len() > limit;
        entries.truncate(limit);
        Ok(AuditPage { entries, more })
    }
}

/// What the audit records of one request, given how it was answered: the
/// entry to append, or nothing.
///
/// [`decide`](super::decide) calls this for a command it carried out, so
/// the entry is written with what the command changed. Whatever runs a
/// host calls it for a command that was refused and for every query, and
/// applies what it returns.
pub fn witnessed(
    host: &Host<'_>,
    caller: &Caller,
    request: Request<'_>,
    refusal: Option<&Refusal>,
) -> Vec<Change> {
    let Some((attempted, resource, kept)) = host.attempted(request) else {
        return Vec::new();
    };
    let denied = match refusal {
        None => None,
        Some(Refusal::Denied(reason)) => Some(Denial::of(*reason)),
        // Someone who is gone was denied like anyone without standing. They
        // are only told more of it.
        Some(Refusal::Revoked { .. }) => Some(Denial::of(DenyReason::Standing)),
        // Refused for what it said, not for who asked: nothing to audit.
        Some(_) => return Vec::new(),
    };
    // Whoever it was asked as. A caller that could not be resolved to one
    // is recorded as the person the transport proved.
    let actor = host
        .asked(caller)
        .map_or_else(|_| caller.person(), |asked| asked.actor);
    let now_ms = caller.context.now_ms;
    if denied.is_none() && kept == Kept::OthersOnce && host.reads_audit(&actor, now_ms) {
        return Vec::new();
    }
    // A denial is recorded once per window, whatever was denied.
    let once = kept != Kept::Each || denied.is_some();
    let record = AuditRecord {
        at_ms: caller.context.now_ms,
        principal: actor.principal,
        caller: caller.principal.clone(),
        device: actor.device,
        home: caller.home.clone(),
        for_whom: actor.on_behalf_of,
        action: action::of(attempted),
        resource,
        denied,
    };
    let since = window_start(caller.context.now_ms);
    if once && host.facts.audited_since(&record, since) {
        return Vec::new();
    }
    // Whoever is denied chooses what a denial names. Only so many are
    // written for one caller in one window, whichever of their agents
    // asked: registering more agents records no more.
    let denials = MAX_DENIALS_RECORDED;
    if record.denied.is_some()
        && host.facts.denials_since(&record.caller, since, denials) >= denials
    {
        return Vec::new();
    }
    let (seq, previous) = host
        .facts
        .audit_tail()
        .map_or((0, GENESIS.to_string()), |tail| (tail.seq, tail.hash));
    vec![Change::Audit(seal(seq + 1, &previous, record))]
}
