//! What an app SSH Host ID may be, as every Rust reader checks it: the
//! backend host links (`backend-hosts.json`) and the Host a diff review was
//! captured on.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::DomainIdErrorV1;

/// A Host ID as the app makes them: one registered from an SSH config alias
/// carries the alias in hex, and aliases run to 512 bytes.
const MAX_APP_SSH_HOST_ID_BYTES: usize = 2048;

/// An app SSH Host ID: letters, digits, `-` and `_`, never starting with
/// `-`, as `isDureSshHostIdV1` in the CLI's protocol identity has it.
#[must_use]
pub fn valid_app_ssh_host_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_APP_SSH_HOST_ID_BYTES
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// The app SSH Host a record names, checked wherever one is built or read.
#[derive(Clone, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(transparent)]
pub struct SshHostIdV1(String);

impl SshHostIdV1 {
    pub fn new(value: impl Into<String>) -> Result<Self, DomainIdErrorV1> {
        let value = value.into();
        if !valid_app_ssh_host_id(&value) {
            return Err(DomainIdErrorV1 {
                value,
                reason: "is not an app SSH Host ID",
            });
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SshHostIdV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for SshHostIdV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ssh_host_ids_keep_the_cli_grammar() {
        assert!(valid_app_ssh_host_id("host-a"));
        assert!(valid_app_ssh_host_id("6f1c_9e2a"));
        assert!(valid_app_ssh_host_id(
            &"a".repeat(MAX_APP_SSH_HOST_ID_BYTES)
        ));
        assert!(!valid_app_ssh_host_id(""));
        assert!(!valid_app_ssh_host_id("-host"));
        assert!(!valid_app_ssh_host_id("host a"));
        assert!(!valid_app_ssh_host_id("host.a"));
        assert!(!valid_app_ssh_host_id(
            &"a".repeat(MAX_APP_SSH_HOST_ID_BYTES + 1)
        ));
    }

    #[test]
    fn ssh_host_ids_are_checked_at_the_serde_boundary() {
        assert_eq!(
            serde_json::from_str::<SshHostIdV1>("\"host-a\"").unwrap(),
            SshHostIdV1::new("host-a").unwrap()
        );
        for refused in ["\"\"", "\"-host\"", "\"host a\"", "\"host/a\""] {
            assert!(serde_json::from_str::<SshHostIdV1>(refused).is_err());
        }
    }
}
