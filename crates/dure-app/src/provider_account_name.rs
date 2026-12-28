//! What people call a provider account (#2659). The backend keeps one name
//! per registered login, so the app, the CLI and the phone show the same one
//! and `dure run --account` takes it. Every ID registered for the login (the
//! app's account ID, the folder the CLI registered) has that one name; account
//! IDs and folders never change with it.
//!
//! Two accounts of one provider never share a name, whatever its case, so a
//! name selects one login.

use serde::Serialize;

use crate::DomainStoreErrorV1;

/// The most characters a name has: a whole row of `dure accounts list`.
const MAX_NAME_CHARS: usize = 128;

/// One registered login's name. Clients take a login to be the IDs that share
/// its credential generation, as in the registry's profile list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountNameV1 {
    pub credential_generation: String,
    pub name: String,
}

/// A name a person gave: without the spaces around it, one line of at most
/// `MAX_NAME_CHARS` characters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderAccountNameInputV1(String);

impl ProviderAccountNameInputV1 {
    pub fn new(name: &str) -> Result<Self, DomainStoreErrorV1> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "name",
                reason: format!("must be one line of 1 to {MAX_NAME_CHARS} characters"),
            });
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What two names of one provider may not share.
    pub fn key(&self) -> String {
        self.0.to_lowercase()
    }
}

/// What a rename did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderAccountRenameV1 {
    /// The login has this name now.
    Renamed(ProviderAccountNameV1),
    /// No login of the provider is registered under the ID.
    Unregistered,
    /// Another login of the provider has the name, or the name already
    /// selects something else for `--account`: `default` (the provider's own
    /// login) in any case, or another login's ID, alias or folder name.
    Taken,
}

/// Display label for a registered login: the name a person gave it, or its ID.
#[must_use]
pub fn provider_account_label<'a>(
    names: &'a [ProviderAccountNameV1],
    reference_id: &'a str,
    credential_generation: Option<&str>,
) -> &'a str {
    names
        .iter()
        .find(|name| Some(name.credential_generation.as_str()) == credential_generation)
        .map_or(reference_id, |name| name.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_trimmed_line() {
        assert_eq!(
            ProviderAccountNameInputV1::new("  Work ").unwrap().as_str(),
            "Work"
        );
        assert_eq!(
            ProviderAccountNameInputV1::new("업무 계정").unwrap().key(),
            "업무 계정"
        );
        for refused in ["", "   ", "two\nlines", &"x".repeat(MAX_NAME_CHARS + 1)] {
            assert!(
                ProviderAccountNameInputV1::new(refused).is_err(),
                "{refused:?}"
            );
        }
        assert!(ProviderAccountNameInputV1::new(&"가".repeat(MAX_NAME_CHARS)).is_ok());
    }

    #[test]
    fn names_that_differ_in_case_share_a_key() {
        assert_eq!(
            ProviderAccountNameInputV1::new("Work").unwrap().key(),
            ProviderAccountNameInputV1::new("WORK").unwrap().key()
        );
    }
}
