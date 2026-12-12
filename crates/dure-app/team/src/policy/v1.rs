//! The team space's own vocabulary, version 1: its actions, kinds and roles.
//!
//! Changing a row changes who may do what, so each change shows in
//! `testdata/policy-matrix-v1.json`.

use crate::id::{KeystoreClass, PrincipalKind, ResourceKind};
use crate::policy::vocabulary::{ActionSpec, Policy, PolicyError, RoleDef};
use crate::resource::ScopeKind;

const ORGANIZATION: &str = "organization";
const CONVERSATION: &str = "conversation";
const MESSAGE: &str = "message";
const AGENT: &str = "agent";

/// One action row: name, the kind it is asked on, and its attributes.
struct Row {
    action: &'static str,
    on: &'static str,
    reserved: bool,
    inherits: bool,
    author_only: bool,
    requester_must_hold: bool,
    needs_attestation: bool,
    needs_presence: bool,
    team_only: bool,
}

const fn row(action: &'static str, on: &'static str) -> Row {
    Row {
        action,
        on,
        reserved: false,
        inherits: false,
        author_only: false,
        requester_must_hold: false,
        needs_attestation: false,
        needs_presence: false,
        team_only: false,
    }
}

impl Row {
    const fn reserved(mut self) -> Self {
        self.reserved = true;
        self
    }
    const fn inherits(mut self) -> Self {
        self.inherits = true;
        self
    }
    const fn author_only(mut self) -> Self {
        self.author_only = true;
        self
    }
    const fn requester(mut self) -> Self {
        self.requester_must_hold = true;
        self
    }
    const fn attested(mut self) -> Self {
        self.needs_attestation = true;
        self
    }
    /// Attested, with the person there: what decides who is in an
    /// organization and what it is set to.
    const fn present(mut self) -> Self {
        self.needs_presence = true;
        self.attested()
    }
    const fn team_only(mut self) -> Self {
        self.team_only = true;
        self
    }
}

const ACTIONS: &[Row] = &[
    // Reading in a conversation. Nothing asked on a conversation inherits:
    // only rows on the conversation itself grant it.
    row("conversation.read", CONVERSATION).requester(),
    row("file.read", CONVERSATION).requester(),
    row("milestone.read", CONVERSATION),
    row("agent.presence.read", CONVERSATION),
    // Writing in a conversation. An agent writes only where the person it is
    // working for could write, so someone outside a conversation cannot make
    // a seated agent post there.
    row("message.post", CONVERSATION).requester(),
    row("thread.reply", CONVERSATION).requester(),
    row("reaction.add", CONVERSATION).requester(),
    row("mention.person", CONVERSATION).requester(),
    row("mention.agent", CONVERSATION).requester(),
    row("question.ask", CONVERSATION).requester(),
    row("conversation.leave", CONVERSATION),
    // More than reading and posting: a person in a team organization
    // does these on a device that holds the organization's key.
    row("file.upload", CONVERSATION).requester().attested(),
    row("conversation.join", CONVERSATION).attested(),
    row("agent.seat.add", CONVERSATION).attested(),
    // Putting another person in a conversation one is a member of.
    row("conversation.member.add", CONVERSATION).attested(),
    // Specified, and in no role yet: nobody can export until a role
    // carries it.
    row("conversation.export", CONVERSATION)
        .attested()
        .team_only(),
    // On one message. A row on its conversation grants these; its author
    // alone may edit or delete it.
    row("message.edit_own", MESSAGE)
        .inherits()
        .author_only()
        .requester(),
    row("message.delete_own", MESSAGE)
        .inherits()
        .author_only()
        .requester(),
    // Taking someone else's words down, with the person there: a key that was
    // copied, or an app left open, takes nothing down.
    row("message.moderate", MESSAGE).inherits().present(),
    // On the organization.
    row("organization.read", ORGANIZATION),
    row("conversation.create", ORGANIZATION).attested(),
    // Whoever holds this moderates the conversations they are a member of.
    row("conversation.moderate", ORGANIZATION),
    row("dm.open", ORGANIZATION).attested(),
    row("agent.register", ORGANIZATION).attested(),
    row("audit.read", ORGANIZATION).attested(),
    row("organization.manage", ORGANIZATION).present(),
    row("relation.write", ORGANIZATION).attested().team_only(),
    row("member.invite", ORGANIZATION).present().team_only(),
    row("member.confirm", ORGANIZATION).present().team_only(),
    row("member.revoke", ORGANIZATION).present().team_only(),
    row("organization.join", ORGANIZATION).team_only(),
    // It only takes away, so a device that attests nothing does it too.
    row("organization.leave", ORGANIZATION).team_only(),
    // Giving the host an entry of the membership log that it lost. The entry
    // proves itself, so any member does it.
    row("membership.extend", ORGANIZATION).team_only(),
    // Answering someone who joins. It admits nobody.
    row("member.answer", ORGANIZATION).attested().team_only(),
    // On an agent seated in the organization.
    row("question.answer", AGENT).attested(),
    row("agent.conversation.read", AGENT).requester(),
    row("agent.manage", AGENT).reserved().attested(),
    // What an agent's own backend does for it: post as it and settle what
    // is delivered to it. The backend proves its person, not a key.
    row("agent.represent", AGENT).reserved(),
];

const PERSON: &[&str] = &[PrincipalKind::PERSON];
const AGENTS: &[&str] = &[PrincipalKind::AGENT];
const INVITE: &[&str] = &[PrincipalKind::INVITE];

const fn role(
    name: &'static str,
    on: &'static str,
    holders: &'static [&'static str],
    actions: &'static [&'static str],
) -> RoleDef<'static> {
    RoleDef {
        name,
        on,
        actions,
        holders,
        requires: None,
    }
}

const ROLES: &[RoleDef<'static>] = &[
    role(
        "organization.owner",
        ORGANIZATION,
        PERSON,
        &[
            "organization.read",
            "conversation.create",
            "conversation.moderate",
            "dm.open",
            "agent.register",
            "audit.read",
            "organization.manage",
            "relation.write",
            "member.invite",
            "member.answer",
            "member.confirm",
            "member.revoke",
        ],
    ),
    role(
        "organization.member",
        ORGANIZATION,
        PERSON,
        &[
            "organization.read",
            "organization.leave",
            "membership.extend",
            "conversation.create",
            "dm.open",
            "agent.register",
        ],
    ),
    role(
        "organization.viewer",
        ORGANIZATION,
        PERSON,
        &[
            "organization.read",
            "organization.leave",
            "membership.extend",
        ],
    ),
    role("invite.join", ORGANIZATION, INVITE, &["organization.join"]),
    role(
        "conversation.member",
        CONVERSATION,
        PERSON,
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "message.post",
            "thread.reply",
            "reaction.add",
            "mention.person",
            "mention.agent",
            "question.ask",
            "conversation.leave",
            "file.upload",
            "agent.seat.add",
            "conversation.member.add",
            "message.edit_own",
            "message.delete_own",
        ],
    ),
    role(
        "conversation.viewer",
        CONVERSATION,
        PERSON,
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            // Put there by someone else, they are not kept there.
            "conversation.leave",
        ],
    ),
    // An organization owner who is in the conversation: the role counts only
    // beside a member row of the same person.
    RoleDef {
        requires: Some("conversation.member"),
        ..role(
            "conversation.moderator",
            CONVERSATION,
            PERSON,
            &["message.moderate"],
        )
    },
    // What an open channel gives the organization's members and viewers.
    role(
        "conversation.open",
        CONVERSATION,
        PERSON,
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "conversation.join",
        ],
    ),
    role(
        "conversation.open_read",
        CONVERSATION,
        PERSON,
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
        ],
    ),
    // An agent seated in a conversation. Uploads are a separate role its
    // owner adds.
    role(
        "agent.seat",
        CONVERSATION,
        AGENTS,
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "message.post",
            "thread.reply",
            "reaction.add",
            "mention.person",
            "mention.agent",
            "question.ask",
            "message.edit_own",
            "message.delete_own",
        ],
    ),
    role("agent.uploader", CONVERSATION, AGENTS, &["file.upload"]),
    // On an agent: its owner, and whoever the owner widens these to.
    role(
        "agent.owner",
        AGENT,
        PERSON,
        &["question.answer", "agent.conversation.read"],
    ),
    role("agent.answerer", AGENT, PERSON, &["question.answer"]),
    role(
        "agent.transcript_reader",
        AGENT,
        PERSON,
        &["agent.conversation.read"],
    ),
];

pub(super) fn policy() -> Result<Policy, PolicyError> {
    let mut policy = Policy::empty()
        .with_kind(ORGANIZATION, ScopeKind::Organization, None)?
        // Nothing above a conversation reaches into it.
        .with_boundary_kind(CONVERSATION, ScopeKind::Organization, Some(ORGANIZATION))?
        .with_kind(MESSAGE, ScopeKind::Organization, Some(CONVERSATION))?
        .with_kind(AGENT, ScopeKind::Organization, Some(ORGANIZATION))?
        .with_bound_keystore(KeystoreClass::OS_BOUND)?;
    for row in ACTIONS {
        policy = policy.with_action(
            row.action,
            ActionSpec {
                on: ResourceKind::new(row.on)?,
                reserved: row.reserved,
                inherits: row.inherits,
                author_only: row.author_only,
                requester_must_hold: row.requester_must_hold,
                needs_attestation: row.needs_attestation,
                needs_presence: row.needs_presence,
                team_only: row.team_only,
            },
        )?;
    }
    for role in ROLES {
        policy = policy.with_role(*role)?;
    }
    Ok(policy)
}
