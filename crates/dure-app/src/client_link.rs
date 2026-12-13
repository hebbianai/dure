//! The person's consent that a remote backend may reach this computer's
//! agents (#1799). The computer's backend keeps one consent per backend
//! profile. Nothing reads a remote backend's client outbox yet; the link
//! that will (#1799) reads only while the consent holds.
//!
//! A consent names what it was given for: the profile, the host, port and
//! user it points at, and the host key it pins. A profile that now points
//! elsewhere, or pins another key, has no consent. It also says how the
//! person gave it: at the system's prompt, which the backend showed itself,
//! or at a terminal, where nobody is at the screen.
//!
//! At the prompt, consent stops an agent from turning this on through
//! Dure's API; at a terminal it only slows one down. Neither stops code
//! running as the same user that writes Dure's files, the backend's store
//! among them.

use serde::{Deserialize, Serialize};

use crate::DomainStoreErrorV1;
use dure_app_protocol::{valid_backend_profile_id, valid_ssh_host, valid_ssh_user};

pub const CLIENT_LINK_SCHEMA_VERSION_V1: u16 = 1;
/// The capability that admits every `client_link.*` operation.
pub const CLIENT_LINK_CAPABILITY_V1: &str = "client_link.v1";

const MAX_HOST_BYTES: usize = 253;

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

/// How the person gave the consent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientLinkGrantedViaV1 {
    /// At the system's presence prompt (Touch ID or the account password),
    /// which this computer's backend showed itself.
    Presence,
    /// At an interactive terminal, outside any agent, by typing the host.
    /// Only where nobody is logged in at the screen.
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
        if !valid_ssh_host(&self.host) || !valid_ssh_user(&self.user) || self.port == 0 {
            return Err(invalid(
                "destination",
                "must name an SSH host, port and user",
            ));
        }
        Ok(())
    }
}

/// `client_link.consent.put`: give consent for one SSH profile. The backend
/// reads where the profile points and what it pins itself, and asks the
/// person its own way; the request only names the profile and the scope,
/// and, where the backend asks at a terminal, the host the person typed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkConsentPutV1 {
    pub schema_version: u16,
    pub profile_id: String,
    pub scope: ClientLinkScopeV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_host: Option<String>,
}

impl ClientLinkConsentPutV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        profile_id(&self.profile_id)?;
        if self
            .typed_host
            .as_ref()
            .is_some_and(|host| host.is_empty() || host.len() > MAX_HOST_BYTES)
        {
            return Err(invalid("typedHost", "must be a host name"));
        }
        Ok(())
    }
}

/// A profile ID, as the profile catalog spells it.
fn profile_id(value: &str) -> Result<(), DomainStoreErrorV1> {
    if valid_backend_profile_id(value) {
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
    fn a_request_names_the_profile_and_at_most_a_typed_host() {
        let put = |typed: Option<&str>| ClientLinkConsentPutV1 {
            schema_version: 1,
            profile_id: "build-box".into(),
            scope: ClientLinkScopeV1::Any,
            typed_host: typed.map(String::from),
        };
        put(None).validate().unwrap();
        put(Some("build.example.test")).validate().unwrap();
        assert!(put(Some("")).validate().is_err());
        assert!(put(Some(&"h".repeat(254))).validate().is_err());
        let mut unnamed = put(None);
        unnamed.profile_id = "Build Box".into();
        assert!(unnamed.validate().is_err());
        let mut bad = consent();
        bad.destination.host = "host; rm -rf".into();
        assert!(bad.validate().is_err());
    }
}
