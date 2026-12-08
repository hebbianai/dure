//! What an author signs: a message, each edit of it, and its deletion.
//!
//! A message is named by what its author signed: who they are, the device
//! that posted it and its client id. The host assigns device ids, so one alone
//! names nobody. It assigns sequence numbers too, and no signature covers one.

use serde::{Deserialize, Serialize};

use super::input::{Purpose, sha256};
use super::log::LogHead;
use super::statement::{NotSigned, sign};
use super::{IdentityKeys, PublicKey, Signature, SigningInput};
use crate::conversation::{Conversation, ConversationKind, Message, Visibility};
use crate::id::{ClientId, DeviceId, OrgId, PrincipalId, ResourceId};

/// A message, by the part of it that its author signed.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageName {
    /// The author.
    pub principal: PrincipalId,
    /// The device that posted it.
    pub device: DeviceId,
    pub client_id: ClientId,
}

impl MessageName {
    /// The name of a message. `None` for one that nobody signs.
    pub fn of(message: &Message) -> Option<Self> {
        Some(Self {
            principal: message.author.clone(),
            device: message.device.clone()?,
            client_id: message.client_id.clone(),
        })
    }
}

/// What a reply names the message by that its thread began with. Nobody can
/// move it out of the thread then, or into another.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootName {
    /// The author: a person, or an agent.
    pub principal: PrincipalId,
    /// The device that posted it. `None` for a message that nobody signs, as
    /// an agent's: its author and its client id name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    pub client_id: ClientId,
}

impl RootName {
    /// The name of any message, for what replies to it.
    pub fn of(message: &Message) -> Self {
        Self {
            principal: message.author.clone(),
            device: message.device.clone(),
            client_id: message.client_id.clone(),
        }
    }

    /// A message that is signed is named by three parts, and one that is not
    /// by two. Ids are the host's to give and may look like a label, so it is
    /// not the label alone that tells the two apart: each part is written
    /// with its length, and nothing reads as both.
    fn sign_into(&self, input: SigningInput) -> SigningInput {
        let (principal, client_id) = (self.principal.as_str(), self.client_id.as_str());
        input.tuple(|name| match &self.device {
            Some(device) => name.text(principal).text(device.as_str()).text(client_id),
            None => name
                .text(UNSIGNED_ROOT)
                .tuple(|whose| whose.text(principal).text(client_id)),
        })
    }
}

impl From<MessageName> for RootName {
    fn from(name: MessageName) -> Self {
        Self {
            principal: name.principal,
            device: Some(name.device),
            client_id: name.client_id,
        }
    }
}

/// What the name of a message that nobody signs begins with.
const UNSIGNED_ROOT: &str = "dure-team-unsigned-root:1";

/// Where a message was written, as the author's app showed it. A
/// conversation's id is the host's, so what sort of conversation it was is
/// signed beside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place<'a> {
    Channel {
        conversation: &'a ResourceId,
        visibility: Visibility,
    },
    /// A direct conversation is private, and is its two parties'.
    Dm {
        conversation: &'a ResourceId,
        parties: &'a [PrincipalId; 2],
    },
}

impl<'a> Place<'a> {
    /// The place that `conversation` is. `None` for one of a kind this build
    /// does not know, or whose parts contradict each other.
    pub fn of(conversation: &'a Conversation) -> Option<Self> {
        let Conversation {
            id,
            kind,
            visibility,
            parties,
            ..
        } = conversation;
        match (kind, visibility, parties) {
            (ConversationKind::Channel, visibility, None) => Some(Self::Channel {
                conversation: id,
                visibility: *visibility,
            }),
            (ConversationKind::Dm, Visibility::Private, Some(parties)) => Some(Self::Dm {
                conversation: id,
                parties,
            }),
            _ => None,
        }
    }

    /// The conversation it is.
    pub fn conversation(&self) -> &'a ResourceId {
        match self {
            Self::Channel { conversation, .. } | Self::Dm { conversation, .. } => conversation,
        }
    }

    /// Whether `author` can have written there. A direct conversation is
    /// between two people, and its author is one of them.
    fn is_open_to(&self, author: &PrincipalId) -> bool {
        match self {
            Self::Channel { .. } => true,
            Self::Dm { parties, .. } => parties[0] != parties[1] && parties.contains(author),
        }
    }

    /// `None` for a visibility this build does not know: what it was called
    /// is not kept, so there is nothing to sign or check.
    fn sign_into(self, input: SigningInput) -> Option<SigningInput> {
        let (conversation, kind, visibility, parties): (_, _, _, &[PrincipalId]) = match self {
            Self::Channel {
                conversation,
                visibility,
            } => (conversation, "channel", visibility, &[]),
            Self::Dm {
                conversation,
                parties,
            } => (conversation, "dm", Visibility::Private, parties),
        };
        let visibility = match visibility {
            Visibility::Open => "open",
            Visibility::Private => "private",
            Visibility::Unknown => return None,
        };
        Some(
            input
                .text(conversation.as_str())
                .text(kind)
                .text(visibility)
                .set(parties.iter().map(PrincipalId::as_str)),
        )
    }
}

/// A message as it now stands, with everything its author's signature
/// covers. Files and whom an agent wrote it for are not among them: a
/// message that has either is not one of these.
#[derive(Clone, Copy, Debug)]
pub struct Written<'a> {
    pub name: &'a MessageName,
    pub place: Place<'a>,
    /// The newest entry of the membership log that the author's app held
    /// when it signed.
    pub head: LogHead,
    /// The top-level message of the thread this one replies in.
    pub thread_root: Option<&'a RootName>,
    /// What it says. Nothing, once it was deleted.
    pub content: Option<Content<'a>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Content<'a> {
    /// The author's clock when the message was first signed, for showing.
    pub sent_at_ms: u64,
    pub body: &'a str,
    pub mentions: &'a [PrincipalId],
}

/// Which version of a message a signature is on, and which device made it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub by: DeviceId,
    /// How often the message was changed, its deletion included. Zero is as
    /// it was posted.
    pub revision: u64,
    /// The author's clock at the edit, for showing. Only an edit has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at_ms: Option<u64>,
    /// The author's clock at the deletion, for showing. Only a deletion has
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_ms: Option<u64>,
}

impl Version {
    /// A message as `device` posts it.
    pub fn posted(device: DeviceId) -> Self {
        Self {
            by: device,
            revision: 0,
            edited_at_ms: None,
            deleted_at_ms: None,
        }
    }
}

/// The signature on a message as it now stands.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MessageSignature {
    #[serde(flatten)]
    pub version: Version,
    pub value: Signature,
}

impl Written<'_> {
    /// What the author signs for this version. `None` when the two
    /// contradict each other, and for a channel of a visibility this build
    /// does not know. A message as it was posted is signed by the
    /// device that posted it. An edit has its time and what the message now
    /// says. A deletion has its time, and the message says nothing. The
    /// author of a direct message is one of its two parties.
    pub fn signing_input(&self, organization: &OrgId, version: &Version) -> Option<SigningInput> {
        let Self { name, place, .. } = self;
        if !place.is_open_to(&name.principal) {
            return None;
        }
        let start = |purpose| {
            let input = SigningInput::new(purpose)
                .text(version.by.as_str())
                .text(organization.as_str())
                .text(name.principal.as_str());
            let input = place
                .sign_into(input)?
                .tuple(|head| head.number(self.head.seq).bytes(self.head.hash.as_bytes()));
            Some(match self.thread_root {
                None => input.absent(),
                Some(root) => root.sign_into(input),
            })
        };
        // A change names the message it is on, and counts up.
        let change = |purpose| {
            let input = start(purpose)?
                .text(name.device.as_str())
                .text(name.client_id.as_str())
                .number(version.revision);
            Some(input)
        };
        let says = |input: SigningInput, content: &Content<'_>| {
            input
                .bytes(&sha256(content.body.as_bytes()))
                .set(content.mentions.iter().map(PrincipalId::as_str))
        };
        match (
            version.revision,
            version.edited_at_ms,
            version.deleted_at_ms,
            &self.content,
        ) {
            (0, None, None, Some(content)) if version.by == name.device => {
                let input = start(Purpose::Message)?
                    .text(name.client_id.as_str())
                    .number(content.sent_at_ms);
                Some(says(input, content))
            }
            (1.., Some(edited_at_ms), None, Some(content)) => {
                let input = change(Purpose::Edit)?
                    .number(content.sent_at_ms)
                    .number(edited_at_ms);
                Some(says(input, content))
            }
            (1.., None, Some(deleted_at_ms), None) => {
                Some(change(Purpose::Delete)?.number(deleted_at_ms))
            }
            _ => None,
        }
    }

    /// Signs this version with the private half of the device's `key`.
    pub fn sign(
        &self,
        organization: &OrgId,
        version: Version,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<MessageSignature, NotSigned> {
        let value = sign(self.signing_input(organization, &version), keys, key)?;
        Ok(MessageSignature { version, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a newer client called it is not kept, so nobody could check it.
    #[test]
    fn a_message_in_a_channel_of_a_visibility_this_build_does_not_know_has_no_signed_form() {
        let device = DeviceId::new("mdev-theo1").expect("valid");
        let name = MessageName {
            principal: PrincipalId::new("prn-theo").expect("valid"),
            device: device.clone(),
            client_id: ClientId::new("c-0001").expect("valid"),
        };
        let channel = ResourceId::new("design").expect("valid");
        let organization = OrgId::new("org-harbor").expect("valid");
        let signed_in = |visibility| {
            let written = Written {
                name: &name,
                place: Place::Channel {
                    conversation: &channel,
                    visibility,
                },
                head: LogHead::START,
                thread_root: None,
                content: Some(Content {
                    sent_at_ms: 1,
                    body: "hello",
                    mentions: &[],
                }),
            };
            written.signing_input(&organization, &Version::posted(device.clone()))
        };
        assert!(signed_in(Visibility::Private).is_some());
        assert!(signed_in(Visibility::Unknown).is_none());
    }
}
