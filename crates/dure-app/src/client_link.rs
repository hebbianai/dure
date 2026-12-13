//! The person's consent that a remote backend may reach this computer's
//! agents (#1799). The computer's backend keeps one consent per backend
//! profile and reads that backend's client outbox only while it holds.
//!
//! A consent names what it was given for: the profile, the host, port and
//! user it points at, and the host key it pins. A profile that now points
//! elsewhere, or pins another key, has no consent. It also says who gave it:
//! the signed app on this computer, or a person at a terminal where no app
//! can ask.

use serde::{Deserialize, Serialize};

use crate::DomainStoreErrorV1;

pub const CLIENT_LINK_SCHEMA_VERSION_V1: u16 = 1;
/// The capability that admits every `client_link.*` operation.
pub const CLIENT_LINK_CAPABILITY_V1: &str = "client_link.v1";

const MAX_HOST_BYTES: usize = 253;
const MAX_USER_BYTES: usize = 64;

/// Which agents of this computer a remote backend may reach.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientLinkScopeV1 {
    /// Agents this computer introduced to that backend: the agent that
    /// started a Run there, or one that sent there.
    Introduced,
    /// Any agent of this computer.
    Any,
}

/// Who gave the consent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientLinkGrantedViaV1 {
    /// The signed app on this computer, after asking the person.
    App,
    /// A person at an interactive terminal, outside any agent, who typed the
    /// host. Only where no signed app can ask.
    Terminal,
}

/// Where a profile points.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkDestinationV1 {
    pub host: String,
    pub port: u16,
    pub user: String,
}

/// One consent, as this backend keeps it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkConsentV1 {
    pub schema_version: u16,
    /// 128 random bits in hex, new each time consent is given.
    pub consent_id: String,
    pub profile_id: String,
    pub destination: ClientLinkDestinationV1,
    /// The SHA-256 of the known-hosts material the profile pinned, in hex.
    pub host_key_pin: String,
    pub scope: ClientLinkScopeV1,
    pub granted_via: ClientLinkGrantedViaV1,
    pub granted_at_ms: i64,
}

impl ClientLinkConsentV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        hex("consentId", &self.consent_id, 32)?;
        profile_id(&self.profile_id)?;
        self.destination.validate()?;
        hex("hostKeyPin", &self.host_key_pin, 64)?;
        if self.granted_at_ms < 0 {
            return Err(invalid("grantedAtMs", "must be nonnegative"));
        }
        Ok(())
    }

    /// Whether the consent still holds for a profile that now points at
    /// `destination` and pins `host_key_pin`.
    #[must_use]
    pub fn holds_for(&self, destination: &ClientLinkDestinationV1, host_key_pin: &str) -> bool {
        &self.destination == destination && self.host_key_pin == host_key_pin
    }
}

impl ClientLinkDestinationV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let host_valid = !self.host.is_empty()
            && self.host.len() <= MAX_HOST_BYTES
            && self
                .host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b':' | b'-'));
        let user_valid = !self.user.is_empty()
            && self.user.len() <= MAX_USER_BYTES
            && self
                .user
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
        if !host_valid || !user_valid || self.port == 0 {
            return Err(invalid(
                "destination",
                "must name an SSH host, port and user",
            ));
        }
        Ok(())
    }
}

/// `client_link.consent.put`: give consent for one SSH profile. The backend
/// reads where the profile points and what it pins itself; the request only
/// names the profile, the scope, who gives it and, from a terminal, the host
/// the person typed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkConsentPutV1 {
    pub schema_version: u16,
    pub profile_id: String,
    pub scope: ClientLinkScopeV1,
    pub granted_via: ClientLinkGrantedViaV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_host: Option<String>,
}

impl ClientLinkConsentPutV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        profile_id(&self.profile_id)?;
        match (self.granted_via, &self.typed_host) {
            (ClientLinkGrantedViaV1::Terminal, Some(host)) if host.len() <= MAX_HOST_BYTES => {
                Ok(())
            }
            (ClientLinkGrantedViaV1::App, None) => Ok(()),
            _ => Err(invalid(
                "typedHost",
                "comes with a terminal's consent, and only with it",
            )),
        }
    }
}

/// A profile ID, as the profile catalog spells it.
fn profile_id(value: &str) -> Result<(), DomainStoreErrorV1> {
    let bytes = value.as_bytes();
    let valid = (1..=64).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        });
    if valid {
        Ok(())
    } else {
        Err(invalid("profileId", "must be a backend profile ID"))
    }
}

fn hex(field: &'static str, value: &str, length: usize) -> Result<(), DomainStoreErrorV1> {
    if value.len() == length
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(())
    } else {
        Err(invalid(
            field,
            "must be lowercase hex of the expected length",
        ))
    }
}

fn invalid(field: &'static str, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn consent() -> ClientLinkConsentV1 {
        ClientLinkConsentV1 {
            schema_version: 1,
            consent_id: "0".repeat(32),
            profile_id: "build-box".into(),
            destination: ClientLinkDestinationV1 {
                host: "build.example.test".into(),
                port: 22,
                user: "runner".into(),
            },
            host_key_pin: "a".repeat(64),
            scope: ClientLinkScopeV1::Introduced,
            granted_via: ClientLinkGrantedViaV1::Terminal,
            granted_at_ms: 1,
        }
    }

    #[test]
    fn a_consent_holds_only_for_where_it_was_given() {
        let consent = consent();
        consent.validate().unwrap();
        assert!(consent.holds_for(&consent.destination, &"a".repeat(64)));
        assert!(!consent.holds_for(&consent.destination, &"b".repeat(64)));
        let mut elsewhere = consent.destination.clone();
        elsewhere.port = 2222;
        assert!(!consent.holds_for(&elsewhere, &"a".repeat(64)));
        assert_eq!(
            serde_json::to_value(&consent).unwrap()["grantedVia"],
            "terminal"
        );
    }

    #[test]
    fn a_terminal_names_the_host_it_typed_and_the_app_does_not() {
        let put = |via, typed: Option<&str>| ClientLinkConsentPutV1 {
            schema_version: 1,
            profile_id: "build-box".into(),
            scope: ClientLinkScopeV1::Any,
            granted_via: via,
            typed_host: typed.map(String::from),
        };
        put(ClientLinkGrantedViaV1::Terminal, Some("build.example.test"))
            .validate()
            .unwrap();
        put(ClientLinkGrantedViaV1::App, None).validate().unwrap();
        assert!(
            put(ClientLinkGrantedViaV1::Terminal, None)
                .validate()
                .is_err()
        );
        assert!(
            put(ClientLinkGrantedViaV1::App, Some("x"))
                .validate()
                .is_err()
        );
        let mut bad = consent();
        bad.destination.host = "host; rm -rf".into();
        assert!(bad.validate().is_err());
    }
}
