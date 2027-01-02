//! The type this build reads each column of a team file that holds JSON or
//! a name with (#2774). Every older file's values, as this build opened the
//! file, are read with these: a type that can no longer read what an older
//! version stored, such as one with a new field it requires or a name it no
//! longer knows, fails there. A column holding a JSON object or array is
//! listed here, or that test names it; a name is listed with the type the
//! store reads it as. A change to that type changes it here too.

use dure_team::ask::{Answers, Ask};
use dure_team::conversation::{
    ConversationKind, DeliveryState, NotDelivered, PersonOrigin, Reaction, Replaces, Sender,
    SignedAs, Visibility,
};
use dure_team::home::{Held, Turn};
use dure_team::host::Happened;
use dure_team::id::{PrincipalId, ResourceId};
use dure_team::identity::{
    Commitment, DeviceCertificate, EntryHash, InviteStatement, JoinAnswer, JoinRequest, LogEntry,
    PublicKey, Random,
};
use dure_team::policy::Condition;
use dure_team::principal::{OrganizationKind, Standing};

use super::store_rows::{Read, StoredReads, read, read_name};

/// How this build reads a team file's JSON and names.
pub(super) const STORED: StoredReads = StoredReads {
    reads: READS,
    kept: &[],
    ending: None,
};

/// Each column, as `table.column`, with what this build reads it with.
const READS: &[(&str, Read)] = &[
    ("audit.for_whom", read::<Vec<PrincipalId>>),
    ("conversation.kind", read_name::<ConversationKind>),
    ("conversation.visibility", read_name::<Visibility>),
    (
        "delivery.message_update",
        read::<dure_team::conversation::DeliveryUpdate>,
    ),
    ("delivery.sender", read::<Sender>),
    ("delivery.state", read_name::<DeliveryState>),
    ("device.certificate", read::<DeviceCertificate>),
    ("device.key", read_name::<PublicKey>),
    ("device.standing", read_name::<Standing>),
    ("home_held.held", read::<Held>),
    ("home_turn.turn", read::<Turn>),
    ("invite.attempt_commitment", read_name::<Commitment>),
    ("invite.key", read_name::<PublicKey>),
    ("invite.statement", read::<InviteStatement>),
    ("log.happened", read::<Happened>),
    ("membership.entry", read::<LogEntry>),
    ("membership.hash", read_name::<EntryHash>),
    ("message.answers", read::<Answers>),
    ("message.ask", read::<Ask>),
    ("message.mentions", read::<Vec<PrincipalId>>),
    ("message.not_delivered", read::<Vec<NotDelivered>>),
    ("message.on_behalf_of", read::<Vec<PrincipalId>>),
    ("message.person_origin", read_name::<PersonOrigin>),
    ("message.reactions", read::<Vec<Reaction>>),
    ("message.replaces", read::<Replaces>),
    ("message.secret_offer", read::<crate::SecretOffer>),
    ("message.secret_wait", read::<crate::SecretWait>),
    ("message.sent_at_ms", read::<u64>),
    ("message.signed", read::<SignedAs>),
    ("organization.kind", read_name::<OrganizationKind>),
    ("person.join_answer", read::<JoinAnswer>),
    ("person.join_commitment", read_name::<Commitment>),
    ("person.join_left_out", read::<Vec<ResourceId>>),
    ("person.join_random", read_name::<Random>),
    ("person.join_request", read::<JoinRequest>),
    ("person.key", read_name::<PublicKey>),
    ("principal.standing", read_name::<Standing>),
    ("relation.condition", read::<Condition>),
    ("superseded.entry", read::<LogEntry>),
    ("superseded.hash", read_name::<EntryHash>),
];
