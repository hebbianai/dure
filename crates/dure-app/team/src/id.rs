//! Typed identifiers and names. Each validates when built and when decoded,
//! so nothing past a decoder holds an unchecked string.

use std::fmt;

/// Why a string is not the identifier or name it was offered as.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvalidToken {
    pub what: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for InvalidToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.what, self.reason)
    }
}

impl std::error::Error for InvalidToken {}

/// An identifier is opaque: its owner assigns it and nobody reads meaning
/// from it. It starts with a letter or digit and continues with letters,
/// digits, `-`, `_`, `.` and `:`.
const MAX_ID_BYTES: usize = 128;

/// A name comes from a vocabulary (`conversation.read`, `agent`): lowercase
/// words joined by `.` or `_`, starting with a letter.
const MAX_NAME_BYTES: usize = 64;

fn check_id(what: &'static str, value: &str) -> Result<(), InvalidToken> {
    check(
        what,
        value,
        MAX_ID_BYTES,
        |first| first.is_ascii_alphanumeric(),
        |byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'),
    )
}

fn check_name(what: &'static str, value: &str) -> Result<(), InvalidToken> {
    check(
        what,
        value,
        MAX_NAME_BYTES,
        |first| first.is_ascii_lowercase(),
        |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_'),
    )
}

/// A handle is typed after an `@`: lowercase letters, digits, `-` and `_`,
/// starting with a letter or digit. It holds nothing that ends a sentence
/// and no letter of another script that looks like one of these.
const MAX_HANDLE_BYTES: usize = 32;

fn check_handle(what: &'static str, value: &str) -> Result<(), InvalidToken> {
    let letter = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    check(what, value, MAX_HANDLE_BYTES, letter, |byte| {
        letter(byte) || matches!(byte, b'-' | b'_')
    })
}

fn check(
    what: &'static str,
    value: &str,
    max_bytes: usize,
    first: impl Fn(u8) -> bool,
    rest: impl Fn(u8) -> bool,
) -> Result<(), InvalidToken> {
    let invalid = |reason| InvalidToken { what, reason };
    let bytes = value.as_bytes();
    let Some(&head) = bytes.first() else {
        return Err(invalid("empty"));
    };
    if bytes.len() > max_bytes {
        return Err(invalid("too_long"));
    }
    if !first(head) || !bytes.iter().copied().all(rest) {
        return Err(invalid("invalid_character"));
    }
    Ok(())
}

macro_rules! token {
    ($(#[$doc:meta])* $name:ident, $what:literal, $check:ident) => {
        $(#[$doc])*
        #[derive(
            Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, InvalidToken> {
                let value = value.into();
                $check($what, &value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// A name this crate itself spells (`crate::names`). It is not
            /// checked here: a test holds each one to the vocabulary, and a
            /// name the vocabulary lacks is simply denied.
            #[allow(dead_code)]
            pub(crate) fn known(value: &'static str) -> Self {
                Self(value.to_string())
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidToken;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

token!(
    /// An organization: a person's personal one, or a team's.
    OrgId,
    "organizationId",
    check_id
);
token!(
    /// A backend as the home of one person's items.
    HomeId,
    "homeId",
    check_id
);
token!(
    /// Who acts. A host assigns it when the principal is created and it never
    /// changes, whatever keys or backends the principal later uses.
    PrincipalId,
    "principalId",
    check_id
);
token!(
    /// One device of a principal.
    DeviceId,
    "deviceId",
    check_id
);
token!(
    /// What a person is called after an `@`. Nobody in an organization has
    /// one that someone else has or had there.
    Handle,
    "handle",
    check_handle
);
token!(
    /// One invitation to an organization.
    InviteId,
    "inviteId",
    check_id
);
token!(
    /// One resource of its kind inside its scope.
    ResourceId,
    "resourceId",
    check_id
);
token!(
    /// One relation row.
    RelationId,
    "relationId",
    check_id
);
token!(
    /// What a client names one of its own requests, so that sending it twice
    /// does the thing once.
    ClientId,
    "clientId",
    check_id
);
token!(
    /// One delivery of a message to an agent.
    DeliveryId,
    "deliveryId",
    check_id
);
token!(
    /// One file received for a conversation.
    AttachmentId,
    "attachmentId",
    check_id
);
token!(
    /// One verifiable reference to a person-authored message (#5695).
    QuoteId,
    "quoteId",
    check_id
);
token!(
    /// One turn of an agent, as the session host that runs it names it.
    TurnId,
    "turnId",
    check_id
);
token!(
    /// Something one agent's turn produced for another agent's inbox, as
    /// the backend that carries it names it: a child's result, a message.
    InputId,
    "inputId",
    check_id
);
token!(
    /// An agent, as the backend it runs on names it.
    AgentRef,
    "agentRef",
    check_id
);
token!(
    /// What is being attempted, such as `conversation.read`.
    Action,
    "action",
    check_name
);
token!(
    /// What sort of thing a resource is, such as `conversation`.
    ResourceKind,
    "resourceKind",
    check_name
);
token!(
    /// A named bundle of actions, such as `conversation.member`.
    RoleName,
    "role",
    check_name
);
token!(
    /// What sort of principal acts, such as `person` or `agent`. It is an
    /// open name: a kind this build does not know is the least trusted.
    PrincipalKind,
    "principalKind",
    check_name
);
token!(
    /// What sort of thing a device is, such as `desktop`. It is an open
    /// name: a device's certificate signs the name as it was written.
    DeviceKind,
    "deviceKind",
    check_name
);
token!(
    /// What guards a device's keys, such as `os_bound`. It is an open name,
    /// signed as it was written: a class this build does not know guards
    /// nothing.
    KeystoreClass,
    "keystoreClass",
    check_name
);
token!(
    /// What a limit counts, such as `agent.posts`. It is an open name: a
    /// limit this build does not know is never asked.
    LimitKind,
    "limit",
    check_name
);

impl PrincipalId {
    /// An invite as the principal it is: whoever holds it may join.
    pub fn of_invite(invite: &InviteId) -> Self {
        Self(invite.0.clone())
    }
}

impl ResourceId {
    /// The organization as a resource: what organization-wide actions are
    /// asked on. Both ids are opaque text of the same shape.
    pub fn of_organization(organization: &OrgId) -> Self {
        Self(organization.0.clone())
    }

    /// A principal as a resource: an agent that is managed, shared or asked.
    pub fn of_principal(principal: &PrincipalId) -> Self {
        Self(principal.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identifier_is_refused_when_empty_too_long_or_not_opaque_text() {
        assert!(PrincipalId::new("prn-7f3a").is_ok());
        assert_eq!(PrincipalId::new("").unwrap_err().reason, "empty");
        assert_eq!(
            PrincipalId::new("a".repeat(MAX_ID_BYTES + 1))
                .unwrap_err()
                .reason,
            "too_long"
        );
        for hostile in ["../x", "a b", "a/b", "-a", "a\n", "é"] {
            assert_eq!(
                PrincipalId::new(hostile).unwrap_err().reason,
                "invalid_character",
                "{hostile:?}"
            );
        }
    }

    #[test]
    fn a_name_is_lowercase_words() {
        assert!(Action::new("conversation.read").is_ok());
        assert!(Action::new("message.edit_own").is_ok());
        for wrong in ["Conversation.read", "1st", ".read", "a-b", "a b"] {
            assert!(Action::new(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_handle_is_one_lowercase_word() {
        for right in ["mina", "theo-2", "7seas", "a_b"] {
            assert!(Handle::new(right).is_ok(), "{right:?}");
        }
        // Nothing that ends a sentence, separates an agent from its owner
        // or looks like another letter.
        for wrong in [
            "Mina",
            "-a",
            "mina.",
            "mina/lead",
            "@mina",
            "m\u{456}na",
            "mi na",
        ] {
            assert_eq!(
                Handle::new(wrong).unwrap_err().reason,
                "invalid_character",
                "{wrong:?}"
            );
        }
        assert_eq!(Handle::new("a".repeat(33)).unwrap_err().reason, "too_long");
    }

    #[test]
    fn decoding_validates_as_building_does() {
        let decoded: Result<OrgId, _> = serde_json::from_str("\"org/../etc\"");
        assert!(decoded.is_err());
        let decoded: OrgId = serde_json::from_str("\"org-harbor\"").expect("a valid id decodes");
        assert_eq!(decoded.as_str(), "org-harbor");
        assert_eq!(
            serde_json::to_string(&decoded).expect("encodes"),
            "\"org-harbor\""
        );
    }
}
