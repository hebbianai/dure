//! The organization's log: what happened, in order.
//!
//! An entry names the record that changed and never what the record says.
//! Whoever reads the log reads the record as it is then, and only if they
//! may: so a text that was deleted is never sent, and nothing reaches
//! someone who has since lost their place.

use serde::{Deserialize, Serialize};

use super::Change;
use crate::id::{PrincipalId, ResourceId};
use crate::names::action;
use crate::policy::{Policy, RelationRow, Subject};

/// One thing that happened.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "what",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Happened {
    /// A conversation was created or changed.
    Conversation {
        conversation: ResourceId,
    },
    Posted {
        conversation: ResourceId,
        seq: u64,
    },
    Edited {
        conversation: ResourceId,
        seq: u64,
    },
    Deleted {
        conversation: ResourceId,
        seq: u64,
    },
    /// The reactions of a message changed.
    Reacted {
        conversation: ResourceId,
        seq: u64,
    },
    /// Retention removed every message of the conversation up to this
    /// sequence number.
    Purged {
        conversation: ResourceId,
        through: u64,
    },
    /// A principal came to hold a row of its own that lets it read the
    /// conversation: it joined, was added, or was seated.
    Entered {
        conversation: ResourceId,
        principal: PrincipalId,
    },
    /// Such a row was taken away.
    Left {
        conversation: ResourceId,
        principal: PrincipalId,
    },
    /// The membership log, or what is kept beside it, has more. It names
    /// nobody: who came, went or holds another role is said by the entries
    /// themselves, which whoever watches reads and checks.
    Members,
    /// Something this build does not know. It is passed over.
    #[serde(other)]
    Unknown,
}

impl Happened {
    /// The conversation it happened in.
    pub fn conversation(&self) -> Option<&ResourceId> {
        match self {
            Self::Conversation { conversation }
            | Self::Posted { conversation, .. }
            | Self::Edited { conversation, .. }
            | Self::Deleted { conversation, .. }
            | Self::Reacted { conversation, .. }
            | Self::Purged { conversation, .. }
            | Self::Entered { conversation, .. }
            | Self::Left { conversation, .. } => Some(conversation),
            Self::Members | Self::Unknown => None,
        }
    }
}

/// One entry of the log. `seq` counts every entry of the organization, in
/// the order they were written.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub seq: u64,
    pub at_ms: i64,
    pub happened: Happened,
}

/// How many entries of the log `changes` make that count against what
/// everyone together may write. Those of the membership log are not among
/// them: who may write it, and how much may be kept beside it, holds them
/// already, and nothing others write may keep anyone from what says who is a
/// member.
pub(super) fn entries_of(policy: &Policy, changes: &[Change]) -> u32 {
    let logged = changes.iter().filter_map(|change| logged(policy, change));
    let counted = logged.filter(|happened| *happened != Happened::Members);
    u32::try_from(counted.count()).unwrap_or(u32::MAX)
}

/// `changes`, and after them a log entry for each one that people may see.
pub(super) fn with_log(policy: &Policy, mut changes: Vec<Change>, now_ms: i64) -> Vec<Change> {
    let entries: Vec<Change> = changes
        .iter()
        .filter_map(|change| logged(policy, change))
        .map(|happened| Change::Log {
            at_ms: now_ms,
            happened,
        })
        .collect();
    changes.extend(entries);
    changes
}

/// What a change makes visible to the people who may see it, if anything.
/// This is the one place that says what is logged: a transition logs
/// nothing by hand.
fn logged(policy: &Policy, change: &Change) -> Option<Happened> {
    match change {
        Change::PutConversation(conversation) => Some(Happened::Conversation {
            conversation: conversation.id.clone(),
        }),
        Change::AppendMessage(message) => Some(Happened::Posted {
            conversation: message.conversation.clone(),
            seq: message.seq,
        }),
        // Whoever shows the message reads again where its question stands,
        // and whether it is still the newest version.
        Change::EditMessage {
            conversation, seq, ..
        }
        | Change::SetReplacedBy {
            conversation, seq, ..
        }
        | Change::SetAsk {
            conversation, seq, ..
        } => Some(Happened::Edited {
            conversation: conversation.clone(),
            seq: *seq,
        }),
        Change::DeleteMessage {
            conversation, seq, ..
        } => Some(Happened::Deleted {
            conversation: conversation.clone(),
            seq: *seq,
        }),
        Change::SetReaction {
            conversation, seq, ..
        } => Some(Happened::Reacted {
            conversation: conversation.clone(),
            seq: *seq,
        }),
        Change::Purge {
            conversation,
            through,
            ..
        } => Some(Happened::Purged {
            conversation: conversation.clone(),
            through: *through,
        }),
        Change::AddRelation(row) => {
            place_of(policy, row).map(|(conversation, principal)| Happened::Entered {
                conversation,
                principal,
            })
        }
        Change::RevokeRelation(row) => {
            place_of(policy, row).map(|(conversation, principal)| Happened::Left {
                conversation,
                principal,
            })
        }
        Change::Record { .. } | Change::Supersede { .. } => Some(Happened::Members),
        // Nothing a reader of a conversation sees, or that the membership log
        // does not say: the organization, its people, their devices and their
        // invites as the host keeps them, an agent's registration and chain, a
        // file no message carries, what the person decided for a project,
        // deliveries, what one person chose to be alerted by and their alerts,
        // what is set for retention, limits and counts, read marks, the log.
        Change::Found(_)
        | Change::Freeze { .. }
        | Change::Unfreeze
        | Change::AddPerson { .. }
        | Change::AddDevice(_)
        | Change::CertifyDevice(_)
        | Change::UseDevice { .. }
        | Change::AddInvite { .. }
        | Change::PutInvite(_)
        | Change::SetJoin { .. }
        | Change::TurnAway(_)
        | Change::Forget(_)
        | Change::AddAgent { .. }
        | Change::Requested { .. }
        | Change::PutUpload(_)
        | Change::DropUpload { .. }
        | Change::PutDecision(_)
        | Change::DropDecision { .. }
        | Change::PutQuote(_)
        | Change::SetMessageOrigin { .. }
        | Change::SetRetention { .. }
        | Change::SetNotifications { .. }
        | Change::Mute { .. }
        | Change::Follow { .. }
        | Change::Alert(_)
        | Change::SetManagers { .. }
        | Change::AddDelivery(_)
        | Change::ReviseDelivery(_)
        | Change::SettleDelivery { .. }
        | Change::SetLimit { .. }
        | Change::Count { .. }
        | Change::MarkRead { .. }
        | Change::Audit(_)
        | Change::Log { .. } => None,
    }
}

/// The conversation and the principal of a row that puts one principal in
/// one conversation: a row of its own whose role lets it read there. What a
/// role gives is asked of the vocabulary, so a new role that lets someone
/// read is logged without a change here. Such a role is given on a
/// conversation, and a row is held to its role's kind when it is written,
/// so the row's object is the conversation.
fn place_of(policy: &Policy, row: &RelationRow) -> Option<(ResourceId, PrincipalId)> {
    let Subject::Principal { id } = &row.subject else {
        return None;
    };
    let reads = action::of(action::CONVERSATION_READ);
    policy
        .role(&row.role)
        .is_some_and(|role| role.actions.contains(&reads))
        .then(|| (row.object.id.clone(), id.clone()))
}
