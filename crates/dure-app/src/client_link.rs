//! The person's consent that a remote backend may reach this computer's
//! agents (#1799). The computer's backend keeps one consent per backend
//! profile, and links to that backend's client outbox only while it holds.
//! Nothing delivers what the link reads yet (#1799).
//!
//! A consent names what it was given for: the profile, the host, port and
//! user it points at, and the host key it pins. A profile that now points
//! elsewhere, or pins another key, has no consent; one pinned again after
//! its backend was updated keeps it. It also says how the
//! person gave it: at the system's prompt, which the backend showed itself,
//! or at a terminal, on Linux.
//!
//! Each consent carries a MAC under the backend's consent key, replaced at
//! every change, so a row written into the backend's store by hand, or saved
//! from before a change and written back, doesn't hold. A release-signed
//! backend on macOS keeps the key in the login keychain, which only that
//! build reads without the system asking. Every other build keeps it in a
//! file any program running as the person can read, so there the MAC only
//! stops a row written without reading the key.
//!
//! At the prompt, consent stops an agent from turning this on through
//! Dure's API and CLI; at a terminal it only slows one down. Neither stops
//! code running as the same user that rewrites Dure's own files, reads its
//! key file, or deletes its keychain item and plants another.

use serde::{Deserialize, Serialize};

use crate::{
    AgentIdV1, CLIENT_OUTBOX_MAX_TEXT_BYTES_V1, ClientOutboxClientV1, DomainStoreErrorV1,
    is_generation_socket_name,
};
use dure_app_protocol::{valid_backend_profile_id, valid_ssh_host, valid_ssh_user};

pub const CLIENT_LINK_SCHEMA_VERSION_V1: u16 = 1;
/// The capability that admits every `client_link.*` operation.
pub const CLIENT_LINK_CAPABILITY_V1: &str = "client_link.v1";
/// A backend that takes relays a computer delivers to its agents
/// (`client_link.relay.deliver`, #1799).
pub const CLIENT_LINK_RELAY_CAPABILITY_V1: &str = "client_link.relay.v1";

const MAX_HOST_BYTES: usize = 253;
const MAX_ENDPOINT_BYTES: usize = 1024;
const MAX_BACKEND_ID_BYTES: usize = 128;
/// How long prompts pause after one ends: after a pass, or after one
/// refusal. Each further refusal in a row doubles it, up to the longest.
pub const CLIENT_LINK_FIRST_PAUSE_MS: i64 = 30_000;
pub const CLIENT_LINK_LONGEST_PAUSE_MS: i64 = 600_000;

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
    /// Only on Linux; a Mac never honours it.
    Terminal,
}

/// Where a profile points: the SSH host, port and user the person is shown,
/// and what the link dials through them, the backend's endpoint there, and
/// the backend the profile expects to find.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkDestinationV1 {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// `tcp <host>:<port>` or `unix <path>`, as the profile names it.
    pub endpoint: String,
    pub backend_id: String,
}

/// What of an endpoint stays when its backend is updated. An update starts a
/// new generation, which serves at a socket named after it
/// (`generation_socket_name`), in a folder that names the account and the
/// Dure home. Any other endpoint is all of it.
#[derive(Eq, PartialEq)]
enum EndpointPlace<'a> {
    GenerationSocketIn(&'a str),
    Exactly(&'a str),
}

impl<'a> EndpointPlace<'a> {
    fn of(endpoint: &'a str) -> Self {
        match endpoint.rsplit_once('/') {
            Some((folder, name))
                if folder.starts_with("unix /") && is_generation_socket_name(name) =>
            {
                Self::GenerationSocketIn(folder)
            }
            _ => Self::Exactly(endpoint),
        }
    }
}

impl ClientLinkDestinationV1 {
    /// Where the profile reaches: its host, port, user and endpoint. This,
    /// not the backend it expects, tells two backends apart: every backend
    /// names itself alike. Two profiles that differ here may still reach one
    /// backend, when one isn't pinned again yet after an update.
    #[must_use]
    pub fn place(&self) -> (&str, u16, &str, &str) {
        (&self.host, self.port, &self.user, &self.endpoint)
    }

    /// [`place`](Self::place), with what of the endpoint outlives an update of
    /// the backend there.
    #[must_use]
    pub fn lasting_place(&self) -> (&str, u16, &str, &str) {
        let endpoint = match EndpointPlace::of(&self.endpoint) {
            EndpointPlace::GenerationSocketIn(endpoint) | EndpointPlace::Exactly(endpoint) => {
                endpoint
            }
        };
        (&self.host, self.port, &self.user, endpoint)
    }

    /// Whether `other` names the same endpoint, or one that another generation
    /// of the same Dure home serves at, wherever each is.
    #[must_use]
    pub fn is_the_endpoint_of(&self, other: &Self) -> bool {
        EndpointPlace::of(&self.endpoint) == EndpointPlace::of(&other.endpoint)
    }

    /// Whether `other` has the same address and user, and
    /// [that endpoint](Self::is_the_endpoint_of). Who answers there is for the
    /// host key to say.
    #[must_use]
    pub fn is_the_place_of(&self, other: &Self) -> bool {
        (&self.host, self.port, &self.user) == (&other.host, other.port, &other.user)
            && self.is_the_endpoint_of(other)
    }

    /// Whether what the person consented to here, with `host_key_pin`
    /// pinned, is what a profile reaches that now points at `now` and pins
    /// `pin_now`. A backend that was updated since is; anything else that
    /// differs is another place.
    fn still_reached_at(&self, host_key_pin: &str, now: &Self, pin_now: &str) -> bool {
        self.is_the_place_of(now) && self.backend_id == now.backend_id && host_key_pin == pin_now
    }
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
    /// HMAC-SHA256 of [`Self::sealed_fields`] under the backend's consent
    /// key, in hex. A row without a valid one never holds.
    #[serde(default)]
    pub mac: String,
}

/// What a consent's MAC covers, in a fixed order with its own label, so
/// that no other record's bytes can pass for it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SealedFieldsV1<'a> {
    kind: &'static str,
    consent_id: &'a str,
    profile_id: &'a str,
    destination: &'a ClientLinkDestinationV1,
    host_key_pin: &'a str,
    scope: ClientLinkScopeV1,
    granted_via: ClientLinkGrantedViaV1,
    granted_at_ms: i64,
}

impl ClientLinkConsentV1 {
    /// The bytes its MAC covers: every field but the MAC itself.
    #[must_use]
    pub fn sealed_fields(&self) -> Vec<u8> {
        serde_json::to_vec(&SealedFieldsV1 {
            kind: "dure.client_link.consent.v1",
            consent_id: &self.consent_id,
            profile_id: &self.profile_id,
            destination: &self.destination,
            host_key_pin: &self.host_key_pin,
            scope: self.scope,
            granted_via: self.granted_via,
            granted_at_ms: self.granted_at_ms,
        })
        .expect("a consent's fields serialize")
    }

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
        if !self.mac.is_empty() {
            hex("mac", &self.mac, 64)?;
        }
        Ok(())
    }

    /// Whether the consent still holds for a profile that now points at
    /// `destination` and pins `host_key_pin`.
    #[must_use]
    pub fn holds_for(&self, destination: &ClientLinkDestinationV1, host_key_pin: &str) -> bool {
        self.destination
            .still_reached_at(&self.host_key_pin, destination, host_key_pin)
    }
}

impl ClientLinkDestinationV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let named = |value: &str, longest: usize| {
            !value.is_empty() && value.len() <= longest && !value.chars().any(char::is_control)
        };
        if !valid_ssh_host(&self.host)
            || !valid_ssh_user(&self.user)
            || self.port == 0
            || !named(&self.endpoint, MAX_ENDPOINT_BYTES)
            || !named(&self.backend_id, MAX_BACKEND_ID_BYTES)
        {
            return Err(invalid(
                "destination",
                "must name an SSH host, port and user, an endpoint and a backend",
            ));
        }
        Ok(())
    }
}

/// `client_link.consent.put`: give consent for one SSH profile at a
/// terminal, on Linux. The backend reads where the profile
/// points and what it pins itself; the request only names the profile, the
/// scope and the host the person typed.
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

/// `client_link.consent.ask`: on macOS, have the backend show the system's
/// prompt for consent to one SSH profile. The backend chooses the prompt's
/// code and answers with it and the ask's ID once the prompt is showing;
/// `client_link.consent.wait` then gives the person's answer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkConsentAskV1 {
    pub schema_version: u16,
    pub profile_id: String,
    pub scope: ClientLinkScopeV1,
}

impl ClientLinkConsentAskV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        profile_id(&self.profile_id)
    }
}

/// One end of a relay consent: a backend profile, where it pointed and the
/// host key it pinned when the person gave it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayEndV1 {
    pub profile_id: String,
    pub destination: ClientLinkDestinationV1,
    /// The SHA-256 of the known-hosts material the profile pinned, in hex.
    pub host_key_pin: String,
}

impl ClientLinkRelayEndV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        profile_id(&self.profile_id)?;
        self.destination.validate()?;
        hex("hostKeyPin", &self.host_key_pin, 64)
    }

    /// Whether `other` reaches the same backend: the same place, its host,
    /// port, user and endpoint. Two profiles of one backend are no pair to
    /// relay between. The backend each expects says nothing here: every
    /// backend names itself the same. One backend under two host names is
    /// caught by the generation each profile expects, when the consent is given
    /// and each time it is honoured.
    #[must_use]
    pub fn reaches_the_backend_of(&self, other: &Self) -> bool {
        self.destination.place() == other.destination.place()
    }

    /// Whether the profile still points at `destination` and pins
    /// `host_key_pin`.
    #[must_use]
    pub fn holds_for(&self, destination: &ClientLinkDestinationV1, host_key_pin: &str) -> bool {
        self.destination
            .still_reached_at(&self.host_key_pin, destination, host_key_pin)
    }
}

/// The most agents of one server this computer keeps a manager for; past it
/// the oldest choice is forgotten.
pub const REMOTE_MANAGER_CHOICES_PER_SERVER_V1: u32 = 256;

/// The server an SSH profile reaches, under the one ID this computer made up
/// for it (#2823), whatever the server says of itself. Two profiles of one
/// backend have the same ID. It holds while the profile points where `at`
/// says and pins those keys, so through updates of that backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteServerV1 {
    /// 128 random bits in hex, never used for another server.
    pub server_id: String,
    pub at: ClientLinkRelayEndV1,
    pub recorded_at_ms: i64,
}

/// Consent that agents on the backend `from` may message agents on the
/// backend `to`, through this computer (#1799). It goes one way: `to` to
/// `from` is a consent of its own. It holds only while each profile's own
/// consent holds too, and the person gives it as they give those.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayConsentV1 {
    pub schema_version: u16,
    /// 128 random bits in hex, new each time consent is given.
    pub consent_id: String,
    pub from: ClientLinkRelayEndV1,
    pub to: ClientLinkRelayEndV1,
    pub granted_via: ClientLinkGrantedViaV1,
    pub granted_at_ms: i64,
    /// HMAC-SHA256 of [`Self::sealed_fields`] under the backend's consent
    /// key, in hex. A row without a valid one never holds.
    #[serde(default)]
    pub mac: String,
}

/// What a relay consent's MAC covers, with a label of its own, so that no
/// profile's consent can pass for a relay's or the other way round.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SealedRelayFieldsV1<'a> {
    kind: &'static str,
    consent_id: &'a str,
    from: &'a ClientLinkRelayEndV1,
    to: &'a ClientLinkRelayEndV1,
    granted_via: ClientLinkGrantedViaV1,
    granted_at_ms: i64,
}

impl ClientLinkRelayConsentV1 {
    /// The bytes its MAC covers: every field but the MAC itself.
    #[must_use]
    pub fn sealed_fields(&self) -> Vec<u8> {
        serde_json::to_vec(&SealedRelayFieldsV1 {
            kind: "dure.client_link.relay_consent.v1",
            consent_id: &self.consent_id,
            from: &self.from,
            to: &self.to,
            granted_via: self.granted_via,
            granted_at_ms: self.granted_at_ms,
        })
        .expect("a relay consent's fields serialize")
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        hex("consentId", &self.consent_id, 32)?;
        self.from.validate()?;
        self.to.validate()?;
        if self.from.profile_id == self.to.profile_id {
            return Err(invalid("to", "must be another profile than from"));
        }
        if self.from.reaches_the_backend_of(&self.to) {
            return Err(invalid("to", "must reach another backend than from"));
        }
        if self.granted_at_ms < 0 {
            return Err(invalid("grantedAtMs", "must be nonnegative"));
        }
        if !self.mac.is_empty() {
            hex("mac", &self.mac, 64)?;
        }
        Ok(())
    }

    /// Whether it names the pair `from` to `to`.
    #[must_use]
    pub fn is_pair(&self, from: &str, to: &str) -> bool {
        self.from.profile_id == from && self.to.profile_id == to
    }

    /// Whether either end is `profile_id`.
    #[must_use]
    pub fn names(&self, profile_id: &str) -> bool {
        self.from.profile_id == profile_id || self.to.profile_id == profile_id
    }
}

/// The pair a relay request names: messages from agents on `from_profile_id`
/// to agents on `to_profile_id`, through this computer.
fn relay_pair(from: &str, to: &str) -> Result<(), DomainStoreErrorV1> {
    profile_id(from)?;
    profile_id(to)?;
    if from == to {
        return Err(invalid(
            "toProfileId",
            "must be another profile than fromProfileId",
        ));
    }
    Ok(())
}

/// `client_link.relay.ask`: on macOS, have the backend show the system's
/// prompt for a relay consent, as `client_link.consent.ask` does for a
/// profile's; `client_link.consent.wait` gives the answer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayAskV1 {
    pub schema_version: u16,
    pub from_profile_id: String,
    pub to_profile_id: String,
}

impl ClientLinkRelayAskV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        relay_pair(&self.from_profile_id, &self.to_profile_id)
    }
}

/// `client_link.relay.put`: on Linux, a relay consent with the
/// host of `to`, the backend written into, as the person typed it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayPutV1 {
    pub schema_version: u16,
    pub from_profile_id: String,
    pub to_profile_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_host: Option<String>,
}

impl ClientLinkRelayPutV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        relay_pair(&self.from_profile_id, &self.to_profile_id)?;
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

/// `client_link.relay.remove`: withdraws a relay consent, from anywhere.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayRemoveV1 {
    pub schema_version: u16,
    pub from_profile_id: String,
    pub to_profile_id: String,
}

impl ClientLinkRelayRemoveV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        relay_pair(&self.from_profile_id, &self.to_profile_id)
    }
}

/// `client_link.relay.deliver`: a computer that links to this backend gives
/// one of its agents a message relayed from an agent on another backend
/// (#1799). This backend takes it as untrusted: it filters the text, writes
/// the frame and who it is from itself, and puts it only in that agent's
/// inbox or queue, as it does a message from any remote. The computer keeps
/// the consents, gates, budgets and bounds; nothing here is consent.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkRelayDeliverV1 {
    pub schema_version: u16,
    /// The computer, as it reads this backend's client outbox: only a
    /// computer this backend links to relays here.
    pub client: ClientOutboxClientV1,
    /// The relayed entry's digest on the computer, 32 lowercase hex digits:
    /// what this backend keys the delivery by, so it is given once.
    pub digest: String,
    /// The backend it came from, by the computer's profile ID for it.
    pub from_profile_id: String,
    /// The agent there that left it.
    pub from_agent_id: AgentIdV1,
    /// The agent here it is for.
    pub agent_id: AgentIdV1,
    pub text: String,
}

/// Everything but the text, which is an agent's words: a log never holds
/// them.
impl std::fmt::Debug for ClientLinkRelayDeliverV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClientLinkRelayDeliverV1")
            .field("schema_version", &self.schema_version)
            .field("client", &self.client)
            .field("digest", &self.digest)
            .field("from_profile_id", &self.from_profile_id)
            .field("from_agent_id", &self.from_agent_id)
            .field("agent_id", &self.agent_id)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

impl ClientLinkRelayDeliverV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        self.client.validate()?;
        hex("digest", &self.digest, 32)?;
        profile_id(&self.from_profile_id)?;
        if self.text.trim().is_empty() || self.text.len() > CLIENT_OUTBOX_MAX_TEXT_BYTES_V1 {
            return Err(invalid("text", "must hold 1 to 16384 bytes"));
        }
        Ok(())
    }
}

/// What became of a relay: given to the agent, or not here for it (no such
/// agent, or one that can't take it again). `later`: it couldn't take it
/// now; the computer tries again within its bounds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientLinkRelayOutcomeV1 {
    Delivered,
    NotHere,
    Later,
}

/// `client_link.consent.wait`: the answer to one ask.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientLinkConsentWaitV1 {
    pub schema_version: u16,
    pub ask_id: String,
}

impl ClientLinkConsentWaitV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CLIENT_LINK_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported"));
        }
        hex("askId", &self.ask_id, 32)
    }
}

/// Until when no prompt for consent is shown, and how many prompts in a row
/// the person declined or left. The backend keeps it in its store and
/// counts a prompt before showing it, so neither a restart nor a second
/// process on the same store lifts the pause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientLinkPromptPauseV1 {
    pub in_a_row: u32,
    pub paused_until_ms: i64,
}

impl ClientLinkPromptPauseV1 {
    /// The pause after a prompt ends: [`CLIENT_LINK_FIRST_PAUSE_MS`] after a
    /// pass or one refusal, doubling with each further refusal in a row, at
    /// most [`CLIENT_LINK_LONGEST_PAUSE_MS`].
    #[must_use]
    pub fn pause_ms(in_a_row: u32) -> i64 {
        let doublings = in_a_row.saturating_sub(1).min(16);
        (CLIENT_LINK_FIRST_PAUSE_MS << doublings).min(CLIENT_LINK_LONGEST_PAUSE_MS)
    }

    /// The pause as `now_ms` can trust it: never later than the longest a
    /// prompt can be open, `prompt_ms`, plus the longest pause, so a clock
    /// set back costs at most one pause.
    #[must_use]
    pub fn clamped(self, now_ms: i64, prompt_ms: i64) -> Self {
        let latest = now_ms
            .saturating_add(prompt_ms)
            .saturating_add(CLIENT_LINK_LONGEST_PAUSE_MS);
        Self {
            paused_until_ms: self.paused_until_ms.min(latest),
            ..self
        }
    }

    #[must_use]
    pub fn holds_at(&self, now_ms: i64) -> bool {
        now_ms < self.paused_until_ms
    }

    /// The claim made before a prompt is shown: one more in a row, paused
    /// until the prompt can no longer be open, `ends_by_ms`, and the pause
    /// after a refusal. A prompt still open when the backend stops counts as
    /// refused.
    #[must_use]
    pub fn claimed(before: Option<Self>, ends_by_ms: i64) -> Self {
        let in_a_row = before.map_or(0, |before| before.in_a_row).saturating_add(1);
        Self {
            in_a_row,
            paused_until_ms: ends_by_ms.saturating_add(Self::pause_ms(in_a_row)),
        }
    }

    /// The person passed the prompt at `at_ms`: the run of refusals ends,
    /// and the next prompt still waits the first pause.
    #[must_use]
    pub fn passed(at_ms: i64) -> Self {
        Self {
            in_a_row: 0,
            paused_until_ms: at_ms.saturating_add(CLIENT_LINK_FIRST_PAUSE_MS),
        }
    }

    /// The person declined or left the claimed prompt, which ended at
    /// `at_ms`.
    #[must_use]
    pub fn refused(self, at_ms: i64) -> Self {
        Self {
            paused_until_ms: at_ms.saturating_add(Self::pause_ms(self.in_a_row)),
            ..self
        }
    }

    /// The claimed prompt couldn't be shown: as before the claim, with no
    /// pause left.
    #[must_use]
    pub fn not_shown(self, at_ms: i64) -> Self {
        Self {
            in_a_row: self.in_a_row.saturating_sub(1),
            paused_until_ms: at_ms,
        }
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
                endpoint: "tcp 127.0.0.1:4681".into(),
                backend_id: "backend-1".into(),
            },
            host_key_pin: "a".repeat(64),
            scope: ClientLinkScopeV1::Introduced,
            granted_via: ClientLinkGrantedViaV1::Terminal,
            granted_at_ms: 1,
            mac: String::new(),
        }
    }

    /// Changing any field but the MAC changes what the MAC covers; a row
    /// from before MACs reads with none.
    #[test]
    fn the_mac_covers_every_field() {
        let sealed = consent().sealed_fields();
        let changes: [fn(&mut ClientLinkConsentV1); 11] = [
            |c| c.consent_id = "1".repeat(32),
            |c| c.profile_id = "gpu-box".into(),
            |c| c.destination.host = "other.example.test".into(),
            |c| c.destination.port = 2222,
            |c| c.destination.user = "someone".into(),
            |c| c.destination.endpoint = "unix /run/other.sock".into(),
            |c| c.destination.backend_id = "backend-2".into(),
            |c| c.host_key_pin = "b".repeat(64),
            |c| c.scope = ClientLinkScopeV1::Any,
            |c| c.granted_via = ClientLinkGrantedViaV1::Presence,
            |c| c.granted_at_ms = 2,
        ];
        for change in changes {
            let mut changed = consent();
            change(&mut changed);
            assert_ne!(changed.sealed_fields(), sealed);
        }
        let mut sealed_again = consent();
        sealed_again.mac = "c".repeat(64);
        sealed_again.validate().unwrap();
        assert_eq!(sealed_again.sealed_fields(), sealed);
        sealed_again.mac = "not hex".into();
        assert!(sealed_again.validate().is_err());
        let mut older = serde_json::to_value(consent()).unwrap();
        older.as_object_mut().unwrap().remove("mac");
        let older: ClientLinkConsentV1 = serde_json::from_value(older).unwrap();
        assert!(older.mac.is_empty());
    }

    /// An update starts a new generation, at a socket of its own name in the
    /// same folder. Nothing else about the endpoint may differ.
    #[test]
    fn a_consent_outlives_an_update_of_its_backend_and_no_other_move() {
        let socket = |folder: &str, generation: &str| {
            format!(
                "unix {folder}/{}",
                crate::generation_socket_name(generation)
            )
        };
        let home = "/tmp/d.1000/b.0123456789abcdef";
        let (first, updated) = (
            "local-v1-0123456789abcdef0123456789abcdef",
            "local-v1-fedcba9876543210fedcba9876543210",
        );
        let mut given = consent();
        given.destination.endpoint = socket(home, first);
        let pin = given.host_key_pin.clone();
        let now_at = |endpoint: String| ClientLinkDestinationV1 {
            endpoint,
            ..given.destination.clone()
        };
        assert_ne!(socket(home, first), socket(home, updated));
        assert!(given.holds_for(&now_at(socket(home, updated)), &pin));

        for moved in [
            // Another Dure home of the account, and another account.
            socket("/tmp/d.1000/b.fedcba9876543210", updated),
            socket("/tmp/d.1001/b.0123456789abcdef", updated),
            socket(&format!("{home}/nested"), updated),
            // A name no generation has, in the same folder.
            format!("unix {home}/control-plane.sock"),
            format!("unix {home}/cp.other.sock"),
            format!("unix {home}/"),
            format!("unix {home}"),
            "tcp 127.0.0.1:4681".to_owned(),
        ] {
            assert!(!given.holds_for(&now_at(moved.clone()), &pin), "{moved}");
            // Nor the other way round.
            let mut there = given.clone();
            there.destination.endpoint = moved.clone();
            assert!(!there.holds_for(&given.destination, &pin), "{moved}");
        }
        // The socket's name excuses nothing else.
        assert!(!given.holds_for(&now_at(socket(home, updated)), &"b".repeat(64)));
        let updated_there = now_at(socket(home, updated));
        for moved in [
            ClientLinkDestinationV1 {
                host: "other.example.test".into(),
                ..updated_there.clone()
            },
            ClientLinkDestinationV1 {
                port: 2222,
                ..updated_there.clone()
            },
            ClientLinkDestinationV1 {
                user: "someone_else".into(),
                ..updated_there.clone()
            },
            ClientLinkDestinationV1 {
                backend_id: "backend-elsewhere".into(),
                ..updated_there.clone()
            },
        ] {
            assert!(!given.holds_for(&moved, &pin), "{moved:?}");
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
    fn requests_name_the_profile_and_at_most_a_typed_host() {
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
        let wait = |ask_id: &str| ClientLinkConsentWaitV1 {
            schema_version: 1,
            ask_id: ask_id.into(),
        };
        wait(&"a".repeat(32)).validate().unwrap();
        assert!(wait("4821").validate().is_err());
        let code: Result<ClientLinkConsentPutV1, _> = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "profileId": "build-box", "scope": "any", "code": "4821"
        }));
        assert!(code.is_err(), "a caller doesn't choose the prompt's code");
    }

    /// 30 s after a pass or one refusal, doubling with each further refusal
    /// in a row, at most 10 minutes.
    #[test]
    fn the_pause_grows_with_refusals_in_a_row() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 40, u32::MAX].map(ClientLinkPromptPauseV1::pause_ms),
            [
                30_000, 30_000, 60_000, 120_000, 240_000, 480_000, 600_000, 600_000, 600_000
            ]
        );
    }

    /// A prompt is counted as refused before it is shown, and what it ends
    /// as replaces that; a clock set back costs at most one pause.
    #[test]
    fn a_prompt_is_counted_before_it_is_shown() {
        let claim = ClientLinkPromptPauseV1::claimed(None, 125_000);
        assert_eq!((claim.in_a_row, claim.paused_until_ms), (1, 155_000));
        assert!(claim.holds_at(0));
        let again = ClientLinkPromptPauseV1::claimed(Some(claim.refused(10_000)), 200_000);
        assert_eq!((again.in_a_row, again.paused_until_ms), (2, 260_000));
        assert_eq!(
            ClientLinkPromptPauseV1::passed(10_000),
            ClientLinkPromptPauseV1 {
                in_a_row: 0,
                paused_until_ms: 40_000
            }
        );
        assert_eq!(
            again.not_shown(5_000),
            ClientLinkPromptPauseV1 {
                in_a_row: 1,
                paused_until_ms: 5_000
            }
        );
        let ahead = ClientLinkPromptPauseV1 {
            in_a_row: 3,
            paused_until_ms: i64::MAX,
        };
        assert_eq!(
            ahead.clamped(1_000, 125_000).paused_until_ms,
            1_000 + 125_000 + CLIENT_LINK_LONGEST_PAUSE_MS
        );
        assert_eq!(claim.clamped(0, 125_000), claim);
    }
}
