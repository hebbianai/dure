//! The team space's own vocabulary, version 1: its actions, kinds and roles.
//!
//! Changing a row changes who may do what, so each change shows in
//! `testdata/policy-matrix-v1.json`.

use crate::id::ResourceKind;
use crate::policy::vocabulary::{ActionSpec, Policy, PolicyError};
use crate::resource::ScopeKind;

const ORGANIZATION: &str = "organization";
const CONVERSATION: &str = "conversation";
const AGENT: &str = "agent";

/// One action row: name, the kind it is asked on, and its attributes.
struct Row {
    action: &'static str,
    on: &'static str,
    reserved: bool,
    requester_must_hold: bool,
    needs_attestation: bool,
    team_only: bool,
}

const fn row(action: &'static str, on: &'static str) -> Row {
    Row {
        action,
        on,
        reserved: false,
        requester_must_hold: false,
        needs_attestation: false,
        team_only: false,
    }
}

impl Row {
    const fn reserved(mut self) -> Self {
        self.reserved = true;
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
    const fn team_only(mut self) -> Self {
        self.team_only = true;
        self
    }
}

const ACTIONS: &[Row] = &[
    // Reading and posting in a conversation. None inherits: only rows on
    // the conversation itself grant them.
    row("conversation.read", CONVERSATION).requester(),
    row("file.read", CONVERSATION).requester(),
    row("milestone.read", CONVERSATION),
    row("agent.presence.read", CONVERSATION),
    row("message.post", CONVERSATION),
    row("thread.reply", CONVERSATION),
    row("reaction.add", CONVERSATION),
    row("message.edit_own", CONVERSATION),
    row("message.delete_own", CONVERSATION),
    row("mention.person", CONVERSATION),
    row("mention.agent", CONVERSATION),
    row("question.ask", CONVERSATION),
    // More than reading and posting: a person in a team organization
    // does these on a device that holds the organization's key.
    row("file.upload", CONVERSATION).attested(),
    row("conversation.join", CONVERSATION).attested(),
    row("agent.seat.add", CONVERSATION).attested(),
    row("message.moderate", CONVERSATION).attested(),
    // Specified, and in no role yet: nobody can export until a role
    // carries it.
    row("conversation.export", CONVERSATION)
        .attested()
        .team_only(),
    // On the organization.
    row("organization.read", ORGANIZATION),
    row("conversation.create", ORGANIZATION).attested(),
    row("dm.open", ORGANIZATION).attested(),
    row("audit.read", ORGANIZATION).attested(),
    row("organization.manage", ORGANIZATION).attested(),
    row("relation.write", ORGANIZATION).attested().team_only(),
    row("member.invite", ORGANIZATION).attested().team_only(),
    row("member.confirm", ORGANIZATION).attested().team_only(),
    row("member.revoke", ORGANIZATION).attested().team_only(),
    row("organization.join", ORGANIZATION).team_only(),
    // On an agent seated in the organization.
    row("question.answer", AGENT).attested(),
    row("agent.conversation.read", AGENT).requester(),
    row("agent.manage", AGENT).reserved().attested(),
];

const ROLES: &[(&str, &[&str])] = &[
    (
        "organization.owner",
        &[
            "organization.read",
            "conversation.create",
            "dm.open",
            "audit.read",
            "organization.manage",
            "relation.write",
            "member.invite",
            "member.confirm",
            "member.revoke",
        ],
    ),
    (
        "organization.member",
        &["organization.read", "conversation.create", "dm.open"],
    ),
    ("organization.viewer", &["organization.read"]),
    ("invite.join", &["organization.join"]),
    (
        "conversation.member",
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "message.post",
            "thread.reply",
            "reaction.add",
            "message.edit_own",
            "message.delete_own",
            "mention.person",
            "mention.agent",
            "question.ask",
            "file.upload",
            "agent.seat.add",
        ],
    ),
    (
        "conversation.viewer",
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
        ],
    ),
    // An organization owner who is in the conversation.
    ("conversation.moderator", &["message.moderate"]),
    // What an open channel gives the organization's members and viewers.
    (
        "conversation.open",
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "conversation.join",
        ],
    ),
    (
        "conversation.open_read",
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
        ],
    ),
    // An agent seated in a conversation. Uploads are a separate role its
    // owner adds.
    (
        "agent.seat",
        &[
            "conversation.read",
            "file.read",
            "milestone.read",
            "agent.presence.read",
            "message.post",
            "thread.reply",
            "reaction.add",
            "message.edit_own",
            "message.delete_own",
            "mention.person",
            "mention.agent",
            "question.ask",
        ],
    ),
    ("agent.uploader", &["file.upload"]),
    // On an agent: its owner, and whoever the owner widens these to.
    (
        "agent.owner",
        &["question.answer", "agent.conversation.read"],
    ),
    ("agent.answerer", &["question.answer"]),
    ("agent.transcript_reader", &["agent.conversation.read"]),
];

pub(super) fn policy() -> Result<Policy, PolicyError> {
    let mut policy = Policy::empty()
        .with_kind(ORGANIZATION, ScopeKind::Organization, None)?
        .with_kind(CONVERSATION, ScopeKind::Organization, Some(ORGANIZATION))?
        .with_kind(AGENT, ScopeKind::Organization, Some(ORGANIZATION))?;
    for row in ACTIONS {
        policy = policy.with_action(
            row.action,
            ActionSpec {
                on: ResourceKind::new(row.on)?,
                reserved: row.reserved,
                inherits: false,
                requester_must_hold: row.requester_must_hold,
                needs_attestation: row.needs_attestation,
                team_only: row.team_only,
            },
        )?;
    }
    for (role, actions) in ROLES {
        policy = policy.with_role(role, actions)?;
    }
    Ok(policy)
}
