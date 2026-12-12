//! The text an invite travels in: `dure-team:1?i=<the document>`.
//!
//! Wrapped as a pairing offer is. The document is the team contract's and is
//! carried as bytes. It holds the invite's key, so the link is a secret until it
//! is used, and nothing here writes it to an error.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const NAMESPACE: &str = "dure-team:";
const VERSION: &str = "1";
const DOCUMENT: &str = "i=";

/// Far above any real link. What a person pastes is bounded before it is read.
const MAX_LINK_BYTES: usize = 16 * 1024;

/// Why a text is no invite link this build can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteLinkError {
    /// Not an invite link at all.
    NotAnInvite,
    /// A link of a later version: this build has to be updated.
    LaterVersion,
    /// An invite link that was cut short or changed on the way.
    Damaged,
}

impl std::fmt::Display for InviteLinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotAnInvite => "this is not a team invite link",
            Self::LaterVersion => "this invite link needs a newer version of Dure",
            Self::Damaged => "this invite link is incomplete",
        })
    }
}

impl std::error::Error for InviteLinkError {}

/// The link that carries `document`.
#[must_use]
pub fn wrap(document: &[u8]) -> String {
    format!(
        "{NAMESPACE}{VERSION}?{DOCUMENT}{}",
        URL_SAFE_NO_PAD.encode(document)
    )
}

/// The document a pasted `link` carries.
///
/// # Errors
/// See [`InviteLinkError`].
pub fn unwrap(link: &str) -> Result<Vec<u8>, InviteLinkError> {
    let rest = link
        .trim()
        .strip_prefix(NAMESPACE)
        .ok_or(InviteLinkError::NotAnInvite)?;
    let version = rest.split('?').next().unwrap_or_default();
    if version.is_empty() || !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InviteLinkError::NotAnInvite);
    }
    if version != VERSION {
        return Err(InviteLinkError::LaterVersion);
    }
    let document = rest[version.len()..]
        .strip_prefix('?')
        .and_then(|query| query.strip_prefix(DOCUMENT))
        .filter(|document| !document.is_empty() && document.len() <= MAX_LINK_BYTES)
        .ok_or(InviteLinkError::Damaged)?;
    URL_SAFE_NO_PAD
        .decode(document)
        .map_err(|_| InviteLinkError::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_comes_back_byte_for_byte_from_a_pasted_link() {
        let document = r#"{ "inviteId": "inv-1", "organizationName": "Harbor é" }"#.as_bytes();
        let link = wrap(document);
        assert!(link.starts_with("dure-team:1?i="), "{link}");
        assert_eq!(unwrap(&link), Ok(document.to_vec()));
        assert_eq!(unwrap(&format!("  {link}\n")), Ok(document.to_vec()));
    }

    #[test]
    fn what_is_wrong_with_a_link_is_told_apart() {
        let link = wrap(b"{}");
        let too_long = wrap(&vec![b'x'; MAX_LINK_BYTES]);
        for (text, error) in [
            ("", InviteLinkError::NotAnInvite),
            ("https://example.com/?i=e30", InviteLinkError::NotAnInvite),
            ("dure-hub:3?o=e30", InviteLinkError::NotAnInvite),
            ("dure-team:?i=e30", InviteLinkError::NotAnInvite),
            ("dure-team:2?i=e30", InviteLinkError::LaterVersion),
            ("dure-team:10?i=e30", InviteLinkError::LaterVersion),
            ("dure-team:2?j=anything", InviteLinkError::LaterVersion),
            ("dure-team:1", InviteLinkError::Damaged),
            ("dure-team:1?i=", InviteLinkError::Damaged),
            ("dure-team:1?i=e3 0", InviteLinkError::Damaged),
            (&link.replace("i=", "o="), InviteLinkError::Damaged),
            (&too_long, InviteLinkError::Damaged),
        ] {
            assert_eq!(unwrap(text), Err(error), "{}", &text[..text.len().min(40)]);
        }
    }
}
