//! The type this build reads each JSON column of a team file with (#2774).
//! Every older file's JSON, as this build opened the file, is read with
//! these: a type that can no longer read what an older version stored, such
//! as one with a new field it requires, fails there. A column holding a JSON
//! object or array is listed here, or that test names it.

use dure_team::conversation::{NotDelivered, Reaction, Sender, SignedAs};
use dure_team::home::{Held, Turn};
use dure_team::host::Happened;
use dure_team::id::{PrincipalId, ResourceId};
use dure_team::identity::{DeviceCertificate, InviteStatement, JoinAnswer, JoinRequest, LogEntry};
use dure_team::policy::Condition;

use super::store_rows::{Read, read};

/// Each JSON column, as `table.column`, with what this build reads it with.
pub(super) const READS: &[(&str, Read)] = &[
    ("audit.for_whom", read::<Vec<PrincipalId>>),
    ("delivery.sender", read::<Sender>),
    ("device.certificate", read::<DeviceCertificate>),
    ("home_held.held", read::<Held>),
    ("home_turn.turn", read::<Turn>),
    ("invite.statement", read::<InviteStatement>),
    ("log.happened", read::<Happened>),
    ("membership.entry", read::<LogEntry>),
    ("message.mentions", read::<Vec<PrincipalId>>),
    ("message.not_delivered", read::<Vec<NotDelivered>>),
    ("message.on_behalf_of", read::<Vec<PrincipalId>>),
    ("message.reactions", read::<Vec<Reaction>>),
    ("message.sent_at_ms", read::<u64>),
    ("message.signed", read::<SignedAs>),
    ("person.join_answer", read::<JoinAnswer>),
    ("person.join_left_out", read::<Vec<ResourceId>>),
    ("person.join_request", read::<JoinRequest>),
    ("relation.condition", read::<Condition>),
    ("superseded.entry", read::<LogEntry>),
];
