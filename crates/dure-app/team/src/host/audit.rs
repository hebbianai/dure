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
use crate::audit::{AuditEntry, AuditRecord, Denial, GENESIS, MAX_DENIALS_RECORDED, seal, window};
use crate::names::action;
use crate::policy::{Actor, Attested, Context, DenyReason, MAX_PAGE};
use crate::resource::ResourceRef;

/// What was asked of a host.
#[derive(Clone, Copy, Debug)]
pub(super) enum Request<'a> {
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
    /// Each time it changes something. It can be done and undone for
    /// ever, so it is one of only so many changes its caller makes in a
    /// while ([`MEMBER_CHANGES`]).
    Change,
    /// Each time it changes something. Bounded by what it acts on: a
    /// message is removed once.
    Each,
    /// Once per window for each one who asks.
    Once,
    /// Once per window for each one who asks, and not at all for whoever
    /// may read the audit themselves: what others read and wrote.
    OthersOnce,
    /// Not when it is allowed: what a person says of themselves. A denial
    /// of it is recorded as any denial is.
    Denied,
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
                    (action::CONVERSATION_CREATE, organization(), Kept::Change)
                }
                Command::OpenDm { .. } => (action::DM_OPEN, organization(), Kept::Change),
                Command::Join { conversation } => (
                    action::CONVERSATION_JOIN,
                    within(conversation),
                    Kept::Change,
                ),
                Command::Leave { conversation } => (
                    action::CONVERSATION_LEAVE,
                    within(conversation),
                    Kept::Change,
                ),
                Command::AddMember { conversation, .. } => (
                    action::CONVERSATION_MEMBER_ADD,
                    within(conversation),
                    Kept::Change,
                ),
                Command::Seal { .. } => (action::ORGANIZATION_MANAGE, organization(), Kept::Each),
                Command::Invite { .. } => (action::MEMBER_INVITE, organization(), Kept::Change),
                // An invite is taken back once, and nothing may keep an owner
                // from it.
                Command::CancelInvite { .. } => (action::MEMBER_INVITE, organization(), Kept::Each),
                Command::AnswerJoin { .. } => (action::MEMBER_ANSWER, organization(), Kept::Each),
                Command::ConfirmMember { .. } | Command::RefuseJoin { .. } => {
                    (action::MEMBER_CONFIRM, organization(), Kept::Each)
                }
                Command::RemoveMember { .. } => (action::MEMBER_REVOKE, organization(), Kept::Each),
                Command::LeaveOrganization { .. } => {
                    (action::ORGANIZATION_LEAVE, organization(), Kept::Each)
                }
                Command::ExtendLog { .. } => {
                    (action::MEMBERSHIP_EXTEND, organization(), Kept::Each)
                }
                Command::KeepSuperseded { .. } => {
                    (action::MEMBERSHIP_EXTEND, organization(), Kept::Change)
                }
                Command::RegisterAgent { .. } => {
                    (action::AGENT_REGISTER, organization(), Kept::Change)
                }
                Command::SetManagers { agent, .. } => {
                    (action::AGENT_REPRESENT, self.agent_ref(agent), Kept::Change)
                }
                Command::SeatAgent { conversation, .. } => {
                    (action::AGENT_SEAT_ADD, within(conversation), Kept::Change)
                }
                // Taking an agent out asks whose agent it is, not leave in
                // the conversation: that is what is recorded.
                Command::UnseatAgent { agent, .. } => {
                    (action::AGENT_MANAGE, self.agent_ref(agent), Kept::Change)
                }
                Command::Moderate { conversation, .. } => {
                    (action::MESSAGE_MODERATE, within(conversation), Kept::Each)
                }
                Command::SetLimit { .. } | Command::SetRetention { .. } => {
                    (action::ORGANIZATION_MANAGE, organization(), Kept::Change)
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
                // What a person says of themselves is theirs. Being denied
                // it is someone asking after a place that is not theirs.
                Command::MarkRead { conversation, .. }
                | Command::FollowThread { conversation, .. }
                | Command::SetNotifications {
                    conversation: Some(conversation),
                    ..
                } => (
                    action::CONVERSATION_READ,
                    within(conversation),
                    Kept::Denied,
                ),
                Command::SetNotifications {
                    conversation: None, ..
                }
                | Command::MutePerson { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::Denied)
                }
                // What a joiner shows the owner, and nothing of anyone here.
                Command::RevealJoin { .. } | Command::Settle { .. } | Command::Unsupported => {
                    return None;
                }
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
                // What happened in every conversation the asker reads.
                Query::Watch { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::OthersOnce)
                }
                // What was said in any conversation the asker reads. It
                // asks leave of each of those and of nothing else, so that
                // is what is recorded, of the organization's conversations
                // together.
                Query::Search {
                    conversation: None, ..
                } => (action::CONVERSATION_READ, organization(), Kept::OthersOnce),
                // Reading the audit is recorded for everyone who does.
                Query::Audit { .. } => (action::AUDIT_READ, organization(), Kept::Once),
                Query::Notifications | Query::Hello | Query::Members { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::Denied)
                }
                Query::PendingJoins { .. } => {
                    (action::MEMBER_CONFIRM, organization(), Kept::Denied)
                }
                Query::Conversations { .. } | Query::Granted { .. } | Query::Unsupported => {
                    return None;
                }
            },
        })
    }

    /// Whether the audit is `actor`'s own to read, were they to ask for
    /// it and confirm it. Asked of the evaluator about them as they are in
    /// this request: on the device it came from, or on any device of
    /// theirs when it names none ([`Host::allows_anywhere`]). No agent
    /// may.
    fn reads_audit(&self, actor: &Actor, now_ms: i64) -> bool {
        let confirmed = Context {
            now_ms,
            attested: Attested::Present,
        };
        let organization = self.organization_ref();
        self.allows_anywhere(actor, action::AUDIT_READ, &organization, &confirmed)
    }

    /// Whether a search of everything shows `actor` nothing because they
    /// have no place in the organization: a person it does not know, or
    /// one it removed. It is answered with nothing, not refused, so there
    /// is no read to record.
    fn reads_nothing(&self, actor: &Actor, request: Request<'_>) -> bool {
        let everywhere = matches!(
            request,
            Request::Query(Query::Search {
                conversation: None,
                ..
            })
        );
        let agent = self.owner_of(&actor.principal).is_some();
        let context = Context {
            now_ms: 0,
            attested: Attested::Present,
        };
        everywhere
            && !agent
            && !self.allows_anywhere(
                actor,
                action::ORGANIZATION_READ,
                &self.organization_ref(),
                &context,
            )
    }

    /// Whether carrying out `command` is one of the changes its caller
    /// makes only so many of in a while ([`MEMBER_CHANGES`]).
    pub(super) fn counts_as_change(&self, command: &Command) -> bool {
        matches!(
            self.attempted(Request::Command(command)),
            Some((_, _, Kept::Change))
        )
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
/// the entry is written with what the command changed.
/// [`serve_command`](super::serve_command) calls it for a command that was
/// refused, and [`serve_query`](super::serve_query) for every query.
pub(super) fn witnessed(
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
        Some(Refusal::Revoked { .. } | Refusal::JoinRefused) => {
            Some(Denial::of(DenyReason::Standing))
        }
        // Refused for what it said, not for who asked: nothing to audit.
        Some(_) => return Vec::new(),
    };
    // Whoever it was asked as. A caller that could not be resolved to one
    // is recorded as the person the transport proved.
    let actor = host
        .asked(caller)
        .map_or_else(|_| caller.person(), |asked| asked.actor);
    let now_ms = caller.context.now_ms;
    let unrecorded = match kept {
        Kept::Denied => true,
        Kept::OthersOnce => host.reads_audit(&actor, now_ms) || host.reads_nothing(&actor, request),
        Kept::Change | Kept::Each | Kept::Once => false,
    };
    if denied.is_none() && unrecorded {
        return Vec::new();
    }
    // A denial is recorded once per window, whatever was denied.
    let once = !matches!(kept, Kept::Change | Kept::Each) || denied.is_some();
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
    let window = window(caller.context.now_ms);
    if once && host.facts.audited_in(&record, &window) {
        return Vec::new();
    }
    // Whoever is denied chooses what a denial names. Only so many are
    // written for one caller in one window, whichever of their agents
    // asked: registering more agents records no more. The one that
    // reaches the bound is written to say that more follow unrecorded,
    // so nobody uses the bound up to be denied unseen.
    let mut record = record;
    if record.denied.is_some() {
        let bound = MAX_DENIALS_RECORDED;
        match host.facts.denials_in(&record.caller, &window, bound + 1) {
            recorded if recorded < bound => {}
            recorded if recorded == bound => {
                record.denied = Some(Denial::more_not_recorded());
            }
            _ => return Vec::new(),
        }
    }
    let (seq, previous) = host
        .facts
        .audit_tail()
        .map_or((0, GENESIS.to_string()), |tail| (tail.seq, tail.hash));
    vec![Change::Audit(seal(seq + 1, &previous, record))]
}
