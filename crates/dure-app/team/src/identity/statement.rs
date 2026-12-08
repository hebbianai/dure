//! A statement with the signature on it: the one way this module signs a
//! document and the one way it checks that a key signed it.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use crate::id::OrgId;

/// Something a key can sign in one organization.
///
/// No statement names its organization. It is always read in one, and the
/// reader supplies that organization's id, so a document of another one
/// does not hold.
pub trait Statement {
    /// What a key signs for it. `None` when this build has no form for it: it
    /// is of a kind this build does not know. Nobody signs that, and no
    /// signature on it holds.
    fn signing_input(&self, organization: &OrgId) -> Option<SigningInput>;
}

/// A statement and the signature on it, as one document.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Signed<T> {
    #[serde(flatten)]
    pub statement: T,
    pub signature: Signature,
}

impl<T: Statement> Signed<T> {
    /// Signs `statement` with the private half of `key`.
    pub fn sign(
        statement: T,
        organization: &OrgId,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<Self, NotSigned> {
        let signature = sign(statement.signing_input(organization), keys, key)?;
        Ok(Self {
            statement,
            signature,
        })
    }

    /// Whether the holder of `key` signed exactly this in `organization`.
    /// The reader knows whose key it must be from what the document is, and
    /// never takes the key from the document itself.
    pub fn holds(&self, organization: &OrgId, key: &PublicKey, keys: &dyn IdentityKeys) -> bool {
        self.statement
            .signing_input(organization)
            .is_some_and(|input| keys.verify(key, &input, &self.signature))
    }
}

/// Signs an input, when there is one.
pub(super) fn sign(
    input: Option<SigningInput>,
    keys: &dyn IdentityKeys,
    key: &PublicKey,
) -> Result<Signature, NotSigned> {
    let input = input.ok_or(NotSigned::NoForm)?;
    keys.sign(key, &input).map_err(NotSigned::Key)
}

/// Why something was not signed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotSigned {
    /// There is no signed form for it: it is of a kind this build does not
    /// know, or it contradicts itself.
    NoForm,
    Key(KeyUnavailable),
}

impl fmt::Display for NotSigned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoForm => formatter.write_str("there is no signed form for this"),
            Self::Key(unavailable) => unavailable.fmt(formatter),
        }
    }
}

impl std::error::Error for NotSigned {}
