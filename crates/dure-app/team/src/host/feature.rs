//! What a host does for its members, by the contract's names (D0 10).
//!
//! Every command and every question belongs to a feature, and a host carries
//! out only those of the features it offers. So nobody brings in what a host
//! does not offer, also when they do not ask first.
//!
//! A host goes on offering what it once did. What was made with a feature would
//! otherwise stay: an agent that is seated could be spoken to, and nobody could
//! take it out.

use super::{Caller, Command, Host, Query, Refusal};
use crate::id::LimitKind;
use crate::names::limit;

macro_rules! features {
    ($($name:ident = $value:literal,)*) => {
        $(pub const $name: &str = $value;)*
        /// Every feature that a command or a question of this build belongs to.
        pub const EVERY: &[&str] = &[$($name),*];
    };
}

features! {
    CONVERSATIONS_READ = "conversations.read.v1",
    CONVERSATIONS_MANAGE = "conversations.manage.v1",
    CONVERSATIONS_MEMBERS = "conversations.members.v1",
    CONVERSATIONS_RECENT = "conversations.recent.v1",
    CONVERSATIONS_DIRECT_WITH = "conversations.direct_with.v1",
    MESSAGES_POST = "messages.post.v1",
    THREADS = "threads.v1",
    REACTIONS = "reactions.v1",
    MENTIONS_PEOPLE = "mentions.people.v1",
    READ_STATE = "read_state.v1",
    MEMBERS = "members.v1",
    JOIN = "join.v1",
    WATCH = "watch.v1",
    SIGNATURES = "signatures.v1",
    LIMITS = "limits.v1",
    MODERATION = "moderation.v1",
    AGENTS = "agents.v1",
    AUDIT = "audit.v1",
    FILES = "files.v1",
    NOTIFICATIONS = "notifications.v1",
    RETENTION = "retention.v1",
    SEARCH = "search.v1",
    MESSAGES_READ = "messages.read.v1",
    CONVERSATIONS_ASK = "conversations.ask.v1",
    CONVERSATIONS_DECISIONS = "conversations.decisions.v1",
    MESSAGES_REPLACE = "messages.replace.v1",
    MESSAGES_QUOTE = "messages.quote.v1",
}

/// What a host of this build offers a team. An app shows no control for what is
/// not here.
pub const FEATURES: &[&str] = &[
    CONVERSATIONS_READ,
    CONVERSATIONS_MANAGE,
    MESSAGES_POST,
    THREADS,
    REACTIONS,
    MENTIONS_PEOPLE,
    READ_STATE,
    MEMBERS,
    JOIN,
    WATCH,
    SIGNATURES,
    LIMITS,
    MODERATION,
    CONVERSATIONS_MEMBERS,
    MESSAGES_READ,
    MESSAGES_QUOTE,
];

/// What a host of this build offers a personal workspace (#2651): its person
/// talks with their own agents there. Nobody joins and nobody signs, so there
/// is no membership log, no invite and no signature; agents come nowhere
/// else yet, since in a team workspace another person's app would need to
/// tell an agent's message from one its host made up (#1486). Files go
/// between the person and their agents there, and nowhere else yet: no
/// store of a team workspace keeps their bytes.
pub const PERSONAL_FEATURES: &[&str] = &[
    CONVERSATIONS_READ,
    CONVERSATIONS_MANAGE,
    MESSAGES_POST,
    THREADS,
    REACTIONS,
    MENTIONS_PEOPLE,
    READ_STATE,
    WATCH,
    LIMITS,
    MODERATION,
    CONVERSATIONS_MEMBERS,
    MESSAGES_READ,
    AGENTS,
    CONVERSATIONS_RECENT,
    CONVERSATIONS_DIRECT_WITH,
    FILES,
    CONVERSATIONS_ASK,
    CONVERSATIONS_DECISIONS,
    SEARCH,
    MESSAGES_REPLACE,
    MESSAGES_QUOTE,
];

fn offered<'r>(
    offers: &[&str],
    requires: impl IntoIterator<Item = &'r str>,
) -> Result<(), Refusal> {
    let mut requires = requires.into_iter();
    let missing = requires.find(|feature| !offers.contains(feature));
    missing.map_or(Ok(()), |feature| {
        Err(Refusal::FeatureMissing {
            feature: feature.to_string(),
        })
    })
}

/// The feature whose use a limit counts. There is nothing to set a limit on where
/// it is not offered. None for what every organization has.
fn counted_by(kind: &LimitKind) -> Option<&'static str> {
    match kind.as_str() {
        limit::AGENT_POSTS
        | limit::AGENT_REACTIONS
        | limit::AGENT_INCOMING
        | limit::AGENT_QUEUED
        | limit::AGENT_RUN
        | limit::MEMBER_AGENT_WRITES
        | limit::MEMBER_MENTIONS
        | limit::MEMBER_RELAYS
        | limit::MEMBER_RELAY_ALERTS => Some(AGENTS),
        limit::MEMBER_ALERTS => Some(NOTIFICATIONS),
        limit::MEMBER_STORAGE => Some(FILES),
        _ => None,
    }
}

/// What a message's edit or deletion relies on.
fn posts(signed: bool) -> Vec<&'static str> {
    let signs = signed.then_some(SIGNATURES);
    std::iter::once(MESSAGES_POST).chain(signs).collect()
}

impl Command {
    /// The features it relies on. None for what founds an organization, before
    /// there is a member to offer anything to.
    pub fn requires(&self) -> Vec<&'static str> {
        match self {
            Self::CreateChannel { .. }
            | Self::OpenDm { .. }
            | Self::Join { .. }
            | Self::Leave { .. }
            | Self::AddMember { .. } => vec![CONVERSATIONS_MANAGE],
            Self::Post {
                thread,
                mentions,
                attachments,
                ask,
                answers,
                replaces,
                signed,
                ..
            } => {
                let more = [
                    (thread.is_some(), THREADS),
                    (!mentions.is_empty(), MENTIONS_PEOPLE),
                    (!attachments.is_empty(), FILES),
                    (ask.is_some() || answers.is_some(), CONVERSATIONS_ASK),
                    (replaces.is_some(), MESSAGES_REPLACE),
                    (signed.is_some(), SIGNATURES),
                ];
                let more = more.into_iter().filter(|(relies, _)| *relies);
                let posts = std::iter::once(MESSAGES_POST);
                posts.chain(more.map(|(_, feature)| feature)).collect()
            }
            // What is signed relies on a host that checks it (D0 8.2).
            Self::Edit { signed, .. } => posts(signed.is_some()),
            Self::Delete { signed, .. } => posts(signed.is_some()),
            Self::Upload { .. } => vec![FILES],
            Self::React { .. } => vec![REACTIONS],
            Self::MarkRead { .. } => vec![READ_STATE],
            Self::Moderate { .. } => vec![MODERATION],
            Self::SetAsk { .. } => vec![CONVERSATIONS_ASK],
            Self::KeepDecision { .. } | Self::RemoveDecision { .. } => {
                vec![CONVERSATIONS_DECISIONS]
            }
            Self::Quote { .. } => vec![MESSAGES_QUOTE],
            Self::SetLimit { limit, .. } => {
                let counts = counted_by(limit);
                std::iter::once(LIMITS).chain(counts).collect()
            }
            Self::SetRetention { .. } => vec![RETENTION],
            Self::SetNotifications { .. } | Self::MutePerson { .. } | Self::FollowThread { .. } => {
                vec![NOTIFICATIONS]
            }
            Self::Invite { .. }
            | Self::CancelInvite { .. }
            | Self::AnswerJoin { .. }
            | Self::RevealJoin { .. }
            | Self::ConfirmMember { .. }
            | Self::RefuseJoin { .. }
            | Self::RemoveMember { .. }
            | Self::LeaveOrganization { .. } => vec![JOIN],
            Self::ExtendLog { .. } | Self::KeepSuperseded { .. } => vec![MEMBERS],
            Self::RegisterAgent { .. }
            | Self::SetManagers { .. }
            | Self::SeatAgent { .. }
            | Self::UnseatAgent { .. }
            | Self::Settle { .. } => vec![AGENTS],
            Self::Seal { .. } | Self::Unfreeze { .. } | Self::Unsupported => Vec::new(),
        }
    }
}

impl Query {
    /// The feature it relies on. Saying hello needs none: that is how an app
    /// learns of the others.
    pub fn requires(&self) -> Option<&'static str> {
        match self {
            Self::Conversations { .. } | Self::Timeline { .. } | Self::Granted { .. } => {
                Some(CONVERSATIONS_READ)
            }
            Self::ChannelMembers { .. } => Some(CONVERSATIONS_MEMBERS),
            Self::Recent { .. } => Some(CONVERSATIONS_RECENT),
            Self::DirectWith { .. } => Some(CONVERSATIONS_DIRECT_WITH),
            Self::Thread { .. } => Some(THREADS),
            Self::Messages { .. } => Some(MESSAGES_READ),
            Self::Members { .. } => Some(MEMBERS),
            Self::PendingJoins { .. } => Some(JOIN),
            Self::Watch { .. } => Some(WATCH),
            Self::Attachment { .. } => Some(FILES),
            Self::Search { .. } => Some(SEARCH),
            Self::Notifications => Some(NOTIFICATIONS),
            Self::Audit { .. } => Some(AUDIT),
            Self::Decisions { .. } => Some(CONVERSATIONS_DECISIONS),
            Self::Quote { .. } => Some(MESSAGES_QUOTE),
            Self::Hello | Self::Unsupported => None,
        }
    }
}

impl Host<'_> {
    /// Refuses a request whose frame relies on what this host does not offer,
    /// naming the first such feature (D0 9.2). It is asked of the host, not
    /// of the build: a host may offer less than its build could. Whatever
    /// runs a host serves every frame a member sends through
    /// [`serve_framed_command`] or [`serve_framed_query`], which ask this
    /// where what the request itself relies on is asked: after where the
    /// caller stands, so that someone who is gone or waits is told that,
    /// and before anything is decided.
    ///
    /// [`serve_framed_command`]: super::serve_framed_command
    /// [`serve_framed_query`]: super::serve_framed_query
    pub fn speaks(&self, requires: &[String]) -> Result<(), Refusal> {
        offered(self.features, requires.iter().map(String::as_str))
    }

    /// Refuses `caller` what this host does not offer. Whatever an agent does
    /// relies on agents, besides what it is.
    pub(super) fn offers(
        &self,
        caller: &Caller,
        requires: impl IntoIterator<Item = &'static str>,
    ) -> Result<(), Refusal> {
        let agent = caller.acting.as_ref().map(|_| AGENTS);
        offered(self.features, agent.into_iter().chain(requires))
    }
}
