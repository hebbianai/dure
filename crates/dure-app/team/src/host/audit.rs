//! What a host writes to its audit log, and reading it.
//!
//! - What changes who is where, an agent's place, or what the organization
//!   set is recorded each time it changes something.
//! - What is read and written in a conversation is recorded once per
//!   window for each reader or writer, and not at all for whoever may read
//!   the audit themselves: it is a record of what others did.
//! - What an agent reads or writes is recorded with the people it was
//!   working for, whoever owns it.
//! - Whoever speaks for an agent that is not theirs to speak for is recorded
//!   with that, whatever they asked for in its name.
//! - A denial is recorded once per window, whoever was denied, and only so
//!   many of them for one caller in one window: a person and every agent
//!   their backend speaks for, together.

use serde::{Deserialize, Serialize};

use super::page::{Filling, page_limit};
use super::search::searched;
use super::{Caller, Change, Command, Host, Query, Refusal};
use crate::admission::{LIMITS, LimitPlace};
use crate::audit::{AuditEntry, AuditRecord, Denial, GENESIS, MAX_DENIALS_RECORDED, seal, window};
use crate::id::{InviteId, PrincipalId};
use crate::identity;
use crate::names::action;
use crate::policy::{Actor, Context, DenyReason};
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kept {
    /// Each time it changes something. It can be done and undone for
    /// ever, so it is one of only so many changes its caller makes in a
    /// while ([`MEMBER_CHANGES`]), or of so many to manage the organization
    /// ([`MEMBER_MANAGING`]).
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
    /// `None` for what the audit does not record: a backend's own
    /// housekeeping, and lists that show no conversation's content.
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
                Command::Seal { .. } | Command::Unfreeze { .. } => {
                    (action::ORGANIZATION_MANAGE, organization(), Kept::Each)
                }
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
                Command::Edit { conversation, .. } | Command::SetAsk { conversation, .. } => (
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
                | Command::MutePerson { .. }
                | Command::RemoveDecision { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::Denied)
                }
                // What the person keeps is their own answer, read where
                // they were asked.
                Command::KeepDecision { conversation, .. } => (
                    action::CONVERSATION_READ,
                    within(conversation),
                    Kept::Denied,
                ),
                // Minting a quote exposes one message outside its conversation,
                // so record it on that conversation as a read by others.
                Command::Quote { conversation, .. } => (
                    action::CONVERSATION_READ,
                    within(conversation),
                    Kept::OthersOnce,
                ),
                // What a joiner shows the owner, and nothing of anyone here.
                Command::RevealJoin { .. } | Command::Settle { .. } | Command::Unsupported => {
                    return None;
                }
            },
            Request::Query(query) => match query {
                Query::Timeline { conversation, .. }
                | Query::Thread { conversation, .. }
                | Query::Messages { conversation, .. }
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
                // What happened in every conversation the asker reads, or a
                // single quote resolved by an authorized organization reader.
                Query::Watch { .. } | Query::Quote { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::OthersOnce)
                }
                // What was said in any conversation the asker reads. It
                // asks leave of each of those and of nothing else, so that
                // is what is recorded, of the organization's conversations
                // together.
                Query::Search {
                    conversation: None, ..
                }
                | Query::Recent { .. }
                | Query::DirectWith { .. } => {
                    (action::CONVERSATION_READ, organization(), Kept::OthersOnce)
                }
                // Reading the audit is recorded for everyone who does.
                Query::Audit { .. } => (action::AUDIT_READ, organization(), Kept::Once),
                Query::Notifications | Query::Hello | Query::Members { .. } => {
                    (action::ORGANIZATION_READ, organization(), Kept::Denied)
                }
                Query::PendingJoins { .. } => {
                    (action::MEMBER_CONFIRM, organization(), Kept::Denied)
                }
                // Who is in a conversation shows nothing said there.
                Query::ChannelMembers { conversation, .. } => (
                    action::CONVERSATION_READ,
                    within(conversation),
                    Kept::Denied,
                ),
                // What the person decided, which each of their agents reads.
                Query::Conversations { .. }
                | Query::Granted { .. }
                | Query::Decisions { .. }
                | Query::Unsupported => {
                    return None;
                }
            },
        })
    }

    /// Whether the audit is `actor`'s own to read, were they to ask for
    /// it and confirm it. Asked of the evaluator about them as they are in
    /// this request: on the device it came from, and only there, or on any
    /// device of theirs when it names none ([`Host::allows_anywhere`]). No
    /// agent may.
    fn reads_audit(&self, actor: &Actor, now_ms: i64) -> bool {
        let organization = self.organization_ref();
        let reads = action::AUDIT_READ;
        match actor.device {
            Some(_) => self.could(actor, reads, &organization, now_ms),
            None => self.allows_anywhere(actor, reads, &organization, now_ms),
        }
    }

    /// Whether a request is a search of everything that covers nothing: its
    /// asker reads no conversation. It is answered with nothing, not
    /// refused, so there is no read to record.
    fn reads_nothing(&self, actor: &Actor, caller: &Caller, request: Request<'_>) -> bool {
        let Request::Query(Query::Search {
            conversation: None,
            kinds,
            ..
        }) = request
        else {
            return false;
        };
        searched(self, actor, caller, kinds, None).is_ok_and(|(covered, _)| covered.is_empty())
    }

    /// What is recorded of a caller that speaks for an agent and is not
    /// answered as that agent: that they tried to.
    fn misrepresented(&self, caller: &Caller) -> Option<(&'static str, ResourceRef, Denial)> {
        let acting = caller.acting.as_ref()?;
        let denial = match self.asked(caller).err()? {
            Refusal::Denied(reason) => Denial::of(reason),
            Refusal::WrongHome => Denial::wrong_home(),
            Refusal::UnknownDelivery => Denial::unknown_delivery(),
            _ => return None,
        };
        Some((
            action::AGENT_REPRESENT,
            self.agent_ref(&acting.agent),
            denial,
        ))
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
        let limit = page_limit(limit);
        let found = self.facts.audit_after(after, limit + 1);
        let all = found.len();
        let entries = Filling::up_to(limit).fill(found)?;
        Ok(AuditPage {
            more: entries.len() < all,
            entries,
        })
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
    let (attempted, resource, kept, denied) = match host.misrepresented(caller) {
        Some((attempted, resource, denial)) => (attempted, resource, Kept::Denied, Some(denial)),
        None => {
            let Some((attempted, resource, kept)) = host.attempted(request) else {
                return Vec::new();
            };
            let denied = match refusal {
                None => None,
                Some(Refusal::Denied(reason)) => Some(Denial::of(*reason)),
                // A backend that speaks of an agent that runs on another.
                Some(Refusal::WrongHome) => Some(Denial::wrong_home()),
                // Someone who is gone was denied like anyone without
                // standing. They are only told more of it.
                Some(Refusal::Revoked { .. } | Refusal::JoinRefused) => {
                    Some(Denial::of(DenyReason::Standing))
                }
                // Who reached a limit, and which. An agent that is told to
                // gather what it has is only paced.
                Some(Refusal::Limited {
                    limit,
                    digest: false,
                    ..
                }) => Some(Denial::limited(limit)),
                // Refused for what it said, not for who asked: nothing to
                // audit.
                Some(_) => return Vec::new(),
            };
            (attempted, resource, kept, denied)
        }
    };
    // Whoever it was asked as. A caller that could not be resolved to one
    // is recorded as the person the transport proved.
    let actor = host
        .asked(caller)
        .map_or_else(|_| caller.person(), |asked| asked.actor);
    let unrecorded = match kept {
        Kept::Denied => true,
        Kept::OthersOnce => host.reads_audit(&actor, caller.context.now_ms),
        Kept::Change | Kept::Each | Kept::Once => false,
    };
    if denied.is_none() && unrecorded {
        return Vec::new();
    }
    // A denial is recorded once per window, whatever was denied.
    let once = !matches!(kept, Kept::Change | Kept::Each) || denied.is_some();
    let record = AuditRecord {
        at_ms: caller.context.now_ms,
        principal: actor.principal.clone(),
        caller: caller.principal.clone(),
        device: caller.device.clone(),
        home: caller.home.clone(),
        for_whom: actor.on_behalf_of.clone(),
        action: action::of(attempted),
        resource,
        denied,
        about: about(request),
    };
    let window = window(caller.context.now_ms);
    if once && host.facts.audited_in(&record, &window) {
        return Vec::new();
    }
    if record.denied.is_none() && host.reads_nothing(&actor, caller, request) {
        return Vec::new();
    }
    // Whoever is denied chooses what a denial names. Only so many are
    // written for one caller in one window, whichever of their agents
    // asked: registering more agents records no more. The one that
    // reaches the bound is written to say that more follow unrecorded,
    // so nobody uses the bound up to be denied unseen.
    // A limit someone reached is recorded once for each limit, and apart from
    // those, so neither keeps the other from being seen.
    let mut record = record;
    if let Some(denied) = &record.denied {
        let bound = MAX_DENIALS_RECORDED;
        let most = bound + 1 + LIMITS.len();
        let before = host.facts.denials_in(&record.caller, &window, most);
        if denied.is_limited() && before.contains(denied) {
            return Vec::new();
        }
        let others = before.iter().filter(|before| !before.is_limited());
        match others.count() {
            _ if denied.is_limited() => {}
            recorded if recorded < bound => {}
            recorded if recorded == bound => {
                record.denied = Some(Denial::more_not_recorded());
            }
            _ => return Vec::new(),
        }
    }
    vec![appended(host, record)]
}

/// `record`, after the newest entry of the audit.
fn appended(host: &Host<'_>, record: AuditRecord) -> Change {
    let (seq, previous) = host
        .facts
        .audit_tail()
        .map_or((0, GENESIS.to_string()), |tail| (tail.seq, tail.hash));
    Change::Audit(seal(seq + 1, &previous, record))
}

/// Whom a request is about, when that is someone besides who asked and the
/// resource it is recorded on does not name them.
fn about(request: Request<'_>) -> Option<PrincipalId> {
    let Request::Command(command) = request else {
        return None;
    };
    match command {
        Command::AddMember { person, .. } => Some(person.clone()),
        // Someone who waits under an invite is nobody to the owners who did
        // not make it (D0 11), and all owners read the audit: answering or
        // turning them away names nobody. Confirming them names a member of
        // the log.
        // Whom the entry lets in or takes out, also one given back to a host.
        Command::ConfirmMember { certificate: entry }
        | Command::RemoveMember { statement: entry }
        | Command::ExtendLog { entry, .. } => match &entry.statement.change {
            identity::Change::Member { member, .. } => Some(member.principal.clone()),
            identity::Change::Removal { departed, .. } | identity::Change::Leave { departed } => {
                Some(departed.principal.clone())
            }
            identity::Change::Unknown => None,
        },
        Command::Moderate { name, .. } => Some(name.principal.clone()),
        Command::SetLimit {
            place: LimitPlace::Principal { id },
            ..
        } => Some(id.clone()),
        Command::SeatAgent { agent, .. } => Some(agent.clone()),
        _ => None,
    }
}

/// What the audit records of a join that failed (D0 5.2): that whoever held
/// the invite asked to join, and why it was refused, each time. A join under
/// an invite this host does not have writes nothing: who holds no invite of
/// the organization writes nothing to its audit.
pub(super) fn join_failed(
    host: &Host<'_>,
    invite: &InviteId,
    now_ms: i64,
    refusal: &Refusal,
) -> Vec<Change> {
    if host.facts.invite(invite).is_none() {
        return Vec::new();
    }
    let holder = PrincipalId::of_invite(invite);
    let record = AuditRecord {
        at_ms: now_ms,
        principal: holder.clone(),
        caller: holder,
        device: None,
        home: None,
        for_whom: Vec::new(),
        action: action::of(action::ORGANIZATION_JOIN),
        resource: host.organization_ref(),
        denied: Some(why(refusal)),
        about: None,
    };
    vec![appended(host, record)]
}

/// A refusal as the audit names it: a denial by its reason, anything else by
/// its code.
fn why(refusal: &Refusal) -> Denial {
    if let Refusal::Denied(reason) = refusal {
        return Denial::of(*reason);
    }
    let written = serde_json::to_value(refusal).unwrap_or_default();
    let code = written["refused"].as_str().unwrap_or("unknown").to_string();
    Denial::try_from(code).unwrap_or_else(|_| Denial::of(DenyReason::Unknown))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::decide::Ceiling;
    use super::*;
    use crate::file::Received;
    use crate::id::{ClientId, OrgId, ResourceId};
    use crate::memory::MemoryHost;
    use crate::policy::Policy;
    use crate::principal::{OrganizationFacts, OrganizationKind};

    /// Every request, what is recorded of it, on what and how often. Each is
    /// written out, so that a request that stops being counted, or is recorded
    /// as something else, is seen here. So is a command that another ceiling
    /// holds, and a request that relies on another feature.
    #[test]
    fn each_request_is_recorded_and_held_as_written_here() {
        let organization = OrgId::new("org-harbor").expect("valid");
        let facts = OrganizationFacts {
            kind: OrganizationKind::Team,
            person: None,
        };
        let (policy, store) = (Policy::v1(), MemoryHost::new(organization.clone(), facts));
        let host = Host {
            policy: &policy,
            facts: &store,
            organization: &organization,
            keys: &crate::memory::NoKeys,
            cursors: &crate::memory::PlainCursors,
            route: store.route(),
            features: crate::host::feature::EVERY,
        };
        let check = |request: Request<'_>, name: &Value, expected: Option<(&str, &str, Kept)>| {
            let found = host.attempted(request);
            let found = found
                .as_ref()
                .map(|(action, on, kept)| (*action, on.id.as_str(), *kept));
            assert_eq!(found, expected, "{name}");
        };
        let held = |command: &Command, document: &Value| {
            let ceiling = match document["do"].as_str().expect("a name") {
                "seal" | "cancel_invite" | "answer_join" | "reveal_join" | "confirm_member"
                | "refuse_join" | "remove_member" | "leave_organization" | "extend_log"
                | "settle" | "something_newer" => Ceiling::None,
                "moderate" | "set_limit" | "set_retention" => Ceiling::Managing,
                "mark_read" | "set_notifications" | "mute_person" | "follow_thread"
                | "keep_decision" | "quote" => Ceiling::Marks,
                "leave" | "unseat_agent" | "delete" | "remove_decision" => Ceiling::Own,
                "create_channel" | "open_dm" | "join" | "add_member" | "invite"
                | "keep_superseded" | "register_agent" | "set_managers" | "seat_agent" | "post"
                | "upload" | "edit" | "react" | "set_ask" => Ceiling::Everyones,
                other => panic!("{other} is not written here"),
            };
            assert_eq!(Ceiling::of(command), ceiling, "{document}");
            let requires = match document["do"].as_str().expect("a name") {
                "create_channel" | "open_dm" | "join" | "leave" | "add_member" => {
                    vec!["conversations.manage.v1"]
                }
                "post" | "edit" | "delete" => {
                    let asks = document["ask"].is_object() || document["answers"].is_object();
                    let more = [
                        ("thread", "threads.v1", !document["thread"].is_null()),
                        (
                            "mentions",
                            "mentions.people.v1",
                            !document["mentions"].is_null(),
                        ),
                        ("ask", "conversations.ask.v1", asks),
                        (
                            "signature",
                            "signatures.v1",
                            !document["signature"].is_null(),
                        ),
                    ];
                    let more = more.iter().filter(|(_, _, used)| *used);
                    let posts = std::iter::once("messages.post.v1");
                    posts.chain(more.map(|(_, feature, _)| *feature)).collect()
                }
                "set_ask" => vec!["conversations.ask.v1"],
                "keep_decision" | "remove_decision" => vec!["conversations.decisions.v1"],
                "quote" => vec!["messages.quote.v1"],
                "react" => vec!["reactions.v1"],
                "mark_read" => vec!["read_state.v1"],
                "upload" => vec!["files.v1"],
                "moderate" => vec!["moderation.v1"],
                "set_limit" => vec!["limits.v1"],
                "set_retention" => vec!["retention.v1"],
                "set_notifications" | "mute_person" | "follow_thread" => {
                    vec!["notifications.v1"]
                }
                "register_agent" | "set_managers" | "seat_agent" | "unseat_agent" | "settle" => {
                    vec!["agents.v1"]
                }
                "extend_log" | "keep_superseded" => vec!["members.v1"],
                "seal" | "something_newer" => vec![],
                _ => vec!["join.v1"],
            };
            assert_eq!(command.requires(), requires, "{document}");
        };
        let relies = |query: &Query, document: &Value| {
            let requires = match document["read"].as_str().expect("a name") {
                "conversations" | "timeline" | "granted" => Some("conversations.read.v1"),
                "thread" => Some("threads.v1"),
                "messages" => Some("messages.read.v1"),
                "members" => Some("members.v1"),
                "pending_joins" => Some("join.v1"),
                "watch" => Some("watch.v1"),
                "attachment" => Some("files.v1"),
                "search" => Some("search.v1"),
                "notifications" => Some("notifications.v1"),
                "audit" => Some("audit.v1"),
                "decisions" => Some("conversations.decisions.v1"),
                "quote" => Some("messages.quote.v1"),
                "hello" | "something_newer" => None,
                other => panic!("{other} is not written here"),
            };
            assert_eq!(query.requires(), requires, "{document}");
        };
        let org = "org-harbor";
        let there = json!("plans");
        // What an app signs brings this besides what it says.
        let log = json!({"seq": 1, "hash": "00".repeat(32)});
        let signature = json!("00".repeat(64));
        let recorded = |action, on, kept| Some((action, on, kept));
        let commands = [
            (
                json!({"do": "create_channel", "id": "x", "name": "x", "visibility": "open", "clientId": "c"}),
                recorded("conversation.create", org, Kept::Change),
            ),
            (
                json!({"do": "open_dm", "id": "x", "with": "prn-theo", "via": there}),
                recorded("dm.open", org, Kept::Change),
            ),
            (
                json!({"do": "join", "conversation": there}),
                recorded("conversation.join", "plans", Kept::Change),
            ),
            (
                json!({"do": "leave", "conversation": there}),
                recorded("conversation.leave", "plans", Kept::Change),
            ),
            (
                json!({"do": "add_member", "conversation": there, "person": "prn-theo"}),
                recorded("conversation.member.add", "plans", Kept::Change),
            ),
            (
                json!({"do": "register_agent", "agent": "bot", "managers": []}),
                recorded("agent.register", org, Kept::Change),
            ),
            (
                json!({"do": "set_managers", "agent": "prn-bot", "managers": []}),
                recorded("agent.represent", "prn-bot", Kept::Change),
            ),
            (
                json!({"do": "seat_agent", "conversation": there, "agent": "prn-bot"}),
                recorded("agent.seat.add", "plans", Kept::Change),
            ),
            (
                json!({"do": "unseat_agent", "conversation": there, "agent": "prn-bot"}),
                recorded("agent.manage", "prn-bot", Kept::Change),
            ),
            (
                json!({"do": "set_limit", "limit": "member.changes", "place": {"for": "organization"}, "to": null}),
                recorded("organization.manage", org, Kept::Change),
            ),
            (
                json!({"do": "set_retention", "conversation": null, "to": null}),
                recorded("organization.manage", org, Kept::Change),
            ),
            (
                json!({"do": "moderate", "conversation": there, "seq": 1, "name": {"principal": "prn-theo", "clientId": "c"}}),
                recorded("message.moderate", "plans", Kept::Each),
            ),
            (
                json!({"do": "post", "conversation": there, "body": "x", "clientId": "c"}),
                recorded("message.post", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "post", "conversation": there, "thread": 1, "body": "x", "clientId": "c"}),
                recorded("thread.reply", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "post", "conversation": there, "body": "x", "mentions": ["prn-theo"], "clientId": "c"}),
                recorded("message.post", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "post", "conversation": there, "body": "x", "clientId": "c",
                       "sentAtMs": 1, "log": log, "signature": signature}),
                recorded("message.post", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "post", "conversation": there, "body": "x", "clientId": "c",
                       "ask": {"response": {"kind": "fields",
                                            "fields": [{"id": "f", "label": "When?"}]}}}),
                recorded("message.post", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "post", "conversation": there, "body": "", "clientId": "c",
                       "answers": {"seq": 1, "value": {"kind": "select", "optionIds": ["o"]}}}),
                recorded("message.post", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "set_ask", "conversation": there, "seq": 1,
                       "to": {"state": "answered", "by": 2}}),
                recorded("message.edit_own", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "edit", "conversation": there, "seq": 1, "body": "x"}),
                recorded("message.edit_own", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "edit", "conversation": there, "seq": 1, "body": "x", "revision": 2,
                       "editedAtMs": 1, "log": log, "signature": signature}),
                recorded("message.edit_own", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "delete", "conversation": there, "seq": 1}),
                recorded("message.delete_own", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "delete", "conversation": there, "seq": 1, "revision": 2,
                       "deletedAtMs": 1, "log": log, "signature": signature}),
                recorded("message.delete_own", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "react", "conversation": there, "seq": 1, "emoji": "x", "on": true}),
                recorded("reaction.add", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "mark_read", "conversation": there, "seq": 1}),
                recorded("conversation.read", "plans", Kept::Denied),
            ),
            (
                json!({"do": "follow_thread", "conversation": there, "seq": 1, "on": true}),
                recorded("conversation.read", "plans", Kept::Denied),
            ),
            (
                json!({"do": "set_notifications", "conversation": there, "to": null}),
                recorded("conversation.read", "plans", Kept::Denied),
            ),
            (
                json!({"do": "set_notifications", "conversation": null, "to": null}),
                recorded("organization.read", org, Kept::Denied),
            ),
            (
                json!({"do": "mute_person", "person": "prn-theo", "on": true}),
                recorded("organization.read", org, Kept::Denied),
            ),
            (
                json!({"do": "keep_decision", "conversation": there, "seq": 1}),
                recorded("conversation.read", "plans", Kept::Denied),
            ),
            (
                json!({"do": "remove_decision", "number": 1}),
                recorded("organization.read", org, Kept::Denied),
            ),
            (
                json!({"do": "quote", "conversation": there, "seq": 1}),
                recorded("conversation.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"do": "settle", "delivery": "dlv-1", "settlement": "taken"}),
                None,
            ),
            (json!({"do": "something_newer"}), None),
        ];
        for (document, expected) in commands {
            let command: Command = serde_json::from_value(document.clone())
                .unwrap_or_else(|error| panic!("{document}: {error}"));
            let newer = document["do"] == "something_newer";
            assert_eq!(command == Command::Unsupported, newer, "{document}");
            check(Request::Command(&command), &document, expected);
            held(&command, &document);
        }
        // No document says what was received.
        let upload = Command::Upload {
            conversation: ResourceId::new("plans").expect("valid"),
            name: "plan.txt".to_string(),
            received: Received {
                bytes: 1,
                sha256: "0".repeat(64),
                media_type: "text/plain".to_string(),
            },
            client_id: ClientId::new("c").expect("valid"),
        };
        check(
            Request::Command(&upload),
            &json!("upload"),
            recorded("file.upload", "plans", Kept::OthersOnce),
        );
        held(&upload, &json!({"do": "upload"}));

        let latest = json!("latest");
        let queries = [
            (
                json!({"read": "timeline", "conversation": there, "range": latest, "limit": 1}),
                recorded("conversation.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"read": "thread", "conversation": there, "root": 1, "range": latest, "limit": 1}),
                recorded("conversation.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"read": "messages", "conversation": there, "range": latest, "limit": 1}),
                recorded("conversation.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"read": "search", "text": "x", "conversation": there, "limit": 1}),
                recorded("conversation.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"read": "search", "text": "x", "limit": 1}),
                recorded("conversation.read", org, Kept::OthersOnce),
            ),
            (
                json!({"read": "attachment", "conversation": there, "seq": 1, "attachment": "att-1"}),
                recorded("file.read", "plans", Kept::OthersOnce),
            ),
            (
                json!({"read": "watch", "limit": 1}),
                recorded("organization.read", org, Kept::OthersOnce),
            ),
            (
                json!({"read": "audit", "after": 0, "limit": 1}),
                recorded("audit.read", org, Kept::Once),
            ),
            (
                json!({"read": "notifications"}),
                recorded("organization.read", org, Kept::Denied),
            ),
            (
                json!({"read": "decisions", "project": "/work/site/.git"}),
                None,
            ),
            (
                json!({"read": "quote", "id": "quo-1"}),
                recorded("organization.read", org, Kept::OthersOnce),
            ),
            (json!({"read": "conversations", "limit": 1}), None),
            (
                json!({"read": "granted", "resource": host.organization_ref()}),
                None,
            ),
            (json!({"read": "something_newer"}), None),
        ];
        for (document, expected) in queries {
            let query: Query = serde_json::from_value(document.clone())
                .unwrap_or_else(|error| panic!("{document}: {error}"));
            let newer = document["read"] == "something_newer";
            assert_eq!(query == Query::Unsupported, newer, "{document}");
            check(Request::Query(&query), &document, expected);
            relies(&query, &document);
        }

        // Who is in, as the contract writes each request.
        let membership = |name: &str| match name {
            "seal" => recorded("organization.manage", org, Kept::Each),
            "invite" => recorded("member.invite", org, Kept::Change),
            "cancel_invite" => recorded("member.invite", org, Kept::Each),
            "answer_join" => recorded("member.answer", org, Kept::Each),
            "confirm_member" | "refuse_join" => recorded("member.confirm", org, Kept::Each),
            "remove_member" => recorded("member.revoke", org, Kept::Each),
            "leave_organization" => recorded("organization.leave", org, Kept::Each),
            "extend_log" => recorded("membership.extend", org, Kept::Each),
            "keep_superseded" => recorded("membership.extend", org, Kept::Change),
            "hello" | "members" => recorded("organization.read", org, Kept::Denied),
            "pending_joins" => recorded("member.confirm", org, Kept::Denied),
            "reveal_join" => None,
            other => panic!("{other} is not written here"),
        };
        let written: Value = serde_json::from_str(include_str!("../../testdata/join-v1.json"))
            .expect("the documents parse");
        let mut seen = std::collections::BTreeSet::new();
        for entry in written["documents"].as_array().expect("a list") {
            let document = &entry["document"];
            let name = |tag: &str| document[tag].as_str().unwrap_or_default().to_string();
            if entry["kind"] == "command" {
                let command: Command = serde_json::from_value(document.clone()).expect("decodes");
                check(
                    Request::Command(&command),
                    &entry["name"],
                    membership(&name("do")),
                );
                held(&command, document);
                seen.insert(name("do"));
            } else if entry["kind"] == "query" {
                let query: Query = serde_json::from_value(document.clone()).expect("decodes");
                check(
                    Request::Query(&query),
                    &entry["name"],
                    membership(&name("read")),
                );
                relies(&query, document);
                seen.insert(name("read"));
            }
        }
        assert_eq!(seen.len(), 14);
    }
}
