//! The names of the built-in vocabulary that the roles in this crate ask
//! about. `policy::v1` defines what each one means; a test holds every name
//! here to a row there.

use crate::id::{Action, LimitKind, ResourceKind, RoleName};

macro_rules! names {
    ($(#[$doc:meta])* $module:ident, $token:ident, [$($name:ident = $value:literal),+ $(,)?]) => {
        $(#[$doc])*
        pub mod $module {
            use super::$token;

            $(pub const $name: &str = $value;)+

            /// Every name in this module.
            pub const ALL: &[&str] = &[$($name),+];

            /// The token for one of this module's names.
            pub fn of(name: &'static str) -> $token {
                $token::known(name)
            }
        }
    };
}

names!(
    /// Actions.
    action,
    Action,
    [
        CONVERSATION_READ = "conversation.read",
        FILE_READ = "file.read",
        FILE_UPLOAD = "file.upload",
        CONVERSATION_CREATE = "conversation.create",
        CONVERSATION_MODERATE = "conversation.moderate",
        CONVERSATION_JOIN = "conversation.join",
        CONVERSATION_LEAVE = "conversation.leave",
        CONVERSATION_MEMBER_ADD = "conversation.member.add",
        DM_OPEN = "dm.open",
        MESSAGE_POST = "message.post",
        THREAD_REPLY = "thread.reply",
        REACTION_ADD = "reaction.add",
        MENTION_PERSON = "mention.person",
        MENTION_AGENT = "mention.agent",
        MESSAGE_EDIT_OWN = "message.edit_own",
        MESSAGE_DELETE_OWN = "message.delete_own",
        MESSAGE_MODERATE = "message.moderate",
        AGENT_REGISTER = "agent.register",
        AGENT_SEAT_ADD = "agent.seat.add",
        AGENT_MANAGE = "agent.manage",
        AGENT_REPRESENT = "agent.represent",
        ORGANIZATION_MANAGE = "organization.manage",
        ORGANIZATION_READ = "organization.read",
        ORGANIZATION_LEAVE = "organization.leave",
        MEMBERSHIP_EXTEND = "membership.extend",
        ORGANIZATION_JOIN = "organization.join",
        MEMBER_INVITE = "member.invite",
        MEMBER_ANSWER = "member.answer",
        MEMBER_CONFIRM = "member.confirm",
        MEMBER_REVOKE = "member.revoke",
        AUDIT_READ = "audit.read",
    ]
);

names!(
    /// Roles.
    role,
    RoleName,
    [
        ORGANIZATION_OWNER = "organization.owner",
        ORGANIZATION_MEMBER = "organization.member",
        ORGANIZATION_VIEWER = "organization.viewer",
        INVITE_JOIN = "invite.join",
        CONVERSATION_MEMBER = "conversation.member",
        CONVERSATION_VIEWER = "conversation.viewer",
        CONVERSATION_MODERATOR = "conversation.moderator",
        CONVERSATION_OPEN = "conversation.open",
        CONVERSATION_OPEN_READ = "conversation.open_read",
        AGENT_SEAT = "agent.seat",
        AGENT_UPLOADER = "agent.uploader",
        AGENT_OWNER = "agent.owner",
    ]
);

names!(
    /// Resource kinds.
    kind,
    ResourceKind,
    [
        ORGANIZATION = "organization",
        CONVERSATION = "conversation",
        MESSAGE = "message",
        AGENT = "agent",
    ]
);

names!(
    /// Limits: what admission counts. `admission::LIMITS` says how much of
    /// each, and what happens above it.
    limit,
    LimitKind,
    [
        AGENT_POSTS = "agent.posts",
        AGENT_REACTIONS = "agent.reactions",
        MEMBER_MENTIONS = "member.mentions",
        MEMBER_RELAYS = "member.relays",
        MEMBER_CHANGES = "member.changes",
        MEMBER_WRITES = "member.writes",
        MEMBER_AGENT_WRITES = "member.agent_writes",
        MEMBER_MARKS = "member.marks",
        MEMBER_MANAGING = "member.managing",
        MEMBER_CHANNELS = "member.channels",
        MEMBER_ALERTS = "member.alerts",
        MEMBER_RELAY_ALERTS = "member.relay_alerts",
        AGENT_INCOMING = "agent.incoming",
        AGENT_QUEUED = "agent.queued",
        MEMBER_STORAGE = "member.storage",
        MEMBER_SUPERSEDED = "member.superseded",
        AGENT_RUN = "conversation.agent_run",
        ORGANIZATION_INVITES = "organization.invites",
        ORGANIZATION_EVENTS = "organization.events",
    ]
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission;
    use crate::policy::Policy;

    #[test]
    fn every_name_is_a_row_of_the_built_in_vocabulary() {
        let policy = Policy::v1();
        for name in action::ALL {
            let token = Action::new(*name).expect("a valid action name");
            assert!(policy.action(&token).is_some(), "unknown action {name}");
        }
        for name in role::ALL {
            let token = RoleName::new(*name).expect("a valid role name");
            assert!(policy.role(&token).is_some(), "unknown role {name}");
        }
        for name in kind::ALL {
            let token = ResourceKind::new(*name).expect("a valid kind name");
            assert!(policy.kind(&token).is_some(), "unknown kind {name}");
        }
        for name in limit::ALL {
            let token = LimitKind::new(*name).expect("a valid limit name");
            assert!(admission::spec_of(&token).is_some(), "unknown limit {name}");
        }
        // And the other way: no limit is specified that nothing asks.
        assert_eq!(admission::LIMITS.len(), limit::ALL.len());
    }
}
