//! Consent for a remote backend to reach this computer's agents
//! (`client_link.v1`, #1799).
//!
//! - `client_link.consent.put`: consent for one SSH backend profile. This
//!   backend reads where the profile points and which host key it pins
//!   itself, asks the person, and keeps both with the consent.
//! - `client_link.consent.remove`: withdraws it, from anywhere.
//! - `client_link.consents`: how this backend asks, every consent, and
//!   whether it honours each now.
//!
//! This backend asks the person itself, so who sent the request doesn't
//! matter. How it asks is decided once, at startup, from the session it runs
//! in ([`ConsentAsking`]), so nothing a caller does when it asks can move it
//! to a weaker way:
//! - In the person's graphical session on macOS it shows the system's prompt
//!   (Touch ID or the account password), with fixed words naming the server
//!   from its own catalog: host, port and user. Nobody but the person can
//!   answer it, whoever asked. Only consent given that way is honoured there.
//! - Elsewhere (Linux, or a Mac reached over SSH with nobody at its screen),
//!   a person at an interactive terminal outside any agent types the
//!   profile's host. The CLI checks the terminal, and this backend that the
//!   host is the profile's. That slows a hijacked local agent down; it
//!   doesn't stop one.
//!
//! Consent stops an agent from turning this on through Dure's API. It
//! doesn't stop code running as the same user that writes Dure's files, the
//! backend's store among them; nothing inside Dure can.

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentPutV1, ClientLinkConsentV1,
    ClientLinkDestinationV1, ClientLinkGrantedViaV1,
};
use dure_backend_client::{ProfileTransport, RuntimeConfig, read_catalog, selected_profile};
use dure_presence::{Languages, Phrases, PresenceError, fill};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState};

pub(crate) const CONSENT_PUT: &str = "client_link.consent.put";
pub(crate) const CONSENT_REMOVE: &str = "client_link.consent.remove";
pub(crate) const CONSENTS: &str = "client_link.consents";

/// How long the system's prompt waits for the person before it closes as
/// cancelled. `consent.put` has that much longer than an ordinary request.
pub(crate) const PROMPT_WAIT: Duration = Duration::from_secs(120);

const WIRE: CapabilityWire = CapabilityWire {
    schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
    request_invalid: "client_link_request_invalid",
    store_failed: "client_link_store_failed",
    receipt_invalid: "client_link_receipt_invalid",
};

/// How this backend asks the person for consent.
#[derive(Clone)]
pub(crate) enum ConsentAsking {
    /// The system's presence prompt, shown by this backend itself.
    Presence(Arc<dyn AskPresence>),
    /// A person at a terminal who types the profile's host.
    Terminal,
}

/// The system's presence prompt, behind a seam so that tests never show it.
pub(crate) trait AskPresence: Send + Sync {
    /// The languages of this computer and account.
    fn languages(&self) -> Languages;
    /// Shows `words` after this program's name and returns once the person
    /// passed, or `limit` has gone by. Blocks.
    fn ask(&self, words: &str, limit: Duration) -> Result<(), PresenceError>;
}

struct SystemPresence;

impl AskPresence for SystemPresence {
    fn languages(&self) -> Languages {
        dure_presence::languages()
    }

    fn ask(&self, words: &str, limit: Duration) -> Result<(), PresenceError> {
        dure_presence::ask(words, Some(limit))
    }
}

impl ConsentAsking {
    /// The system's prompt in the person's graphical session, where it can be
    /// shown; a terminal anywhere else.
    pub(crate) fn of_this_session() -> Self {
        if dure_presence::graphical_session() {
            Self::Presence(Arc::new(SystemPresence))
        } else {
            Self::Terminal
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Presence(_) => "presence",
            Self::Terminal => "terminal",
        }
    }
}

/// The words of the system's prompt, after this program's name ("… is
/// trying to …"): the server as this backend's catalog names it, in the
/// computer's language and again in the account's if that is another.
pub(crate) fn prompt_words(destination: &ClientLinkDestinationV1, languages: &Languages) -> String {
    static PHRASES: LazyLock<Phrases> =
        LazyLock::new(|| Phrases::parse(include_str!("client_link_prompt.json")));
    // The catalog admits only letters, digits and `.:-` in a host, and
    // letters, digits, `_` and `-` in a user, so neither can end the phrase
    // or pose as another.
    let values = [
        ("host", destination.host.clone()),
        ("port", destination.port.to_string()),
        ("user", destination.user.clone()),
    ];
    PHRASES
        .words(languages, |copy| {
            Ok::<_, ()>(fill(&copy["allow_messages"], &values))
        })
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BareBodyV1 {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveBodyV1 {
    schema_version: u16,
    profile_id: String,
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        CONSENT_PUT => put(state, WIRE.parse(body)?).await,
        CONSENT_REMOVE => {
            let request: RemoveBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let removed = state
                .store
                .remove_client_link_consent(&request.profile_id)
                .await
                .map_err(|error| WIRE.store_error(error))?;
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "removed": removed }))
        }
        CONSENTS => {
            let request: BareBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let consents = state
                .store
                .client_link_consents()
                .await
                .map_err(|error| WIRE.store_error(error))?
                .into_iter()
                .map(|consent| {
                    let holds = honours(state, &consent);
                    json!({ "consent": consent, "holds": holds })
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
                "asks": state.consent_asking.name(),
                "consents": consents,
            }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

/// Whether this backend honours `consent` now: it was given in a way this
/// backend takes, and the profile still points where it did and pins what
/// it did. Remote outboxes are read only under consent this backend honours.
/// A backend that shows the prompt honours only consent given at its
/// prompt: a terminal's could have come from another copy of the backend,
/// started where nobody is at the screen.
pub(crate) fn honours(state: &ServiceState, consent: &ClientLinkConsentV1) -> bool {
    let taken = match state.consent_asking {
        ConsentAsking::Presence(_) => consent.granted_via == ClientLinkGrantedViaV1::Presence,
        ConsentAsking::Terminal => true,
    };
    taken
        && profile_now(state, &consent.profile_id)
            .is_ok_and(|(destination, pin)| consent.holds_for(&destination, &pin))
}

async fn put(
    state: &ServiceState,
    request: ClientLinkConsentPutV1,
) -> Result<Value, BackendDispatchError> {
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    let (destination, host_key_pin) = profile_now(state, &request.profile_id)?;
    let granted_via = match &state.consent_asking {
        ConsentAsking::Presence(asker) => {
            if request.typed_host.is_some() {
                return Err(WIRE.request_invalid());
            }
            let words = prompt_words(&destination, &asker.languages());
            let asker = Arc::clone(asker);
            let answer = tokio::task::spawn_blocking(move || asker.ask(&words, PROMPT_WAIT))
                .await
                .unwrap_or(Err(PresenceError::Unavailable));
            answer.map_err(refused)?;
            ClientLinkGrantedViaV1::Presence
        }
        ConsentAsking::Terminal => {
            if request.typed_host.as_deref() != Some(destination.host.as_str()) {
                return Err(
                    BackendDispatchError::terminal("client_link_consent_host_mismatch")
                        .with_message("the host typed is not the one the profile points at"),
                );
            }
            ClientLinkGrantedViaV1::Terminal
        }
    };
    let consent = ClientLinkConsentV1 {
        schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
        consent_id: random_id()?,
        profile_id: request.profile_id,
        destination,
        host_key_pin,
        scope: request.scope,
        granted_via,
        granted_at_ms: clock()?,
    };
    forget_removed_profiles(state).await?;
    state
        .store
        .put_client_link_consent(&consent)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    WIRE.encode(&consent)
}

/// Why the prompt gave no consent. Nothing here falls back to another way of
/// asking.
fn refused(error: PresenceError) -> BackendDispatchError {
    match error {
        PresenceError::Cancelled | PresenceError::Failed => {
            BackendDispatchError::terminal("client_link_consent_declined")
                .with_message("the person didn't confirm on this Mac's prompt")
        }
        PresenceError::Busy => BackendDispatchError::terminal("client_link_consent_busy")
            .with_message("this Mac's prompt is already asking about another server")
            .with_disposition(BackendFailureDispositionV1::RetrySame),
        PresenceError::Unavailable => {
            BackendDispatchError::terminal("client_link_consent_unavailable").with_message(
                "this Mac can't show its confirmation prompt now: it may have no password set",
            )
        }
    }
}

/// Forgets the consents of profiles the catalog no longer has, which can
/// never hold again. Done whenever consent is given, it keeps the consents
/// within the catalog's bound on profiles.
async fn forget_removed_profiles(state: &ServiceState) -> Result<(), BackendDispatchError> {
    let Ok(catalog) = read_catalog(&state.home) else {
        return Ok(());
    };
    let consents = state
        .store
        .client_link_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    for consent in consents {
        if !catalog
            .profiles
            .iter()
            .any(|profile| profile.id == consent.profile_id)
        {
            state
                .store
                .remove_client_link_consent(&consent.profile_id)
                .await
                .map_err(|error| WIRE.store_error(error))?;
        }
    }
    Ok(())
}

/// Where an SSH profile points now and the digest of the host-key material
/// it pins, as this backend reads them from its own profile catalog.
fn profile_now(
    state: &ServiceState,
    profile_id: &str,
) -> Result<(ClientLinkDestinationV1, String), BackendDispatchError> {
    let unavailable = |_| {
        BackendDispatchError::terminal("client_link_profile_unavailable")
            .with_message("this computer has no usable backend profile with that ID")
    };
    let selected = selected_profile(&state.home, &RuntimeConfig::default(), Some(profile_id))
        .map_err(unavailable)?;
    let (
        ProfileTransport::Ssh {
            host, port, user, ..
        },
        Some(references),
    ) = (&selected.profile.transport, &selected.ssh_references)
    else {
        return Err(
            BackendDispatchError::terminal("client_link_profile_not_remote")
                .with_message("consent is for a remote backend reached over SSH"),
        );
    };
    let mut pin = String::with_capacity(64);
    for byte in references.known_hosts_file.digest {
        let _ = write!(pin, "{byte:02x}");
    }
    Ok((
        ClientLinkDestinationV1 {
            host: host.clone(),
            port: *port,
            user: user.clone(),
        },
        pin,
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn destination() -> ClientLinkDestinationV1 {
        ClientLinkDestinationV1 {
            host: "build.example.test".into(),
            port: 2222,
            user: "runner".into(),
        }
    }

    /// The words exactly as the person reads them after "… is trying to":
    /// in the computer's language, then once more in the account's.
    #[test]
    fn the_prompt_names_the_server_in_fixed_words() {
        assert_eq!(
            prompt_words(&destination(), &Languages::default()),
            "allow messages from agents on the server build.example.test (port 2222, user runner) to reach agents on this Mac"
        );
        let both = Languages {
            computer: Some("en-US".into()),
            account: Some("ko-KR".into()),
        };
        assert_eq!(
            prompt_words(&destination(), &both),
            "allow messages from agents on the server build.example.test (port 2222, user runner) to reach agents on this Mac\n\n\
             서버 build.example.test(포트 2222, 사용자 runner)의 에이전트가 이 Mac의 에이전트에게 메시지를 보내도록 허용하기"
        );
    }

    /// Every language names the host, the port and the user once, in the
    /// seven languages the app's own prompt has.
    #[test]
    fn every_language_names_the_host_port_and_user() {
        let phrases: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("client_link_prompt.json")).unwrap();
        let mut languages: Vec<_> = phrases.keys().cloned().collect();
        languages.sort();
        assert_eq!(languages, ["en", "es", "fr", "ja", "ko", "pt", "zh"]);
        for (language, copy) in &phrases {
            let phrase = copy["allow_messages"].as_str().unwrap();
            for place in ["{host}", "{port}", "{user}"] {
                assert_eq!(phrase.matches(place).count(), 1, "{language} {place}");
            }
            let words = prompt_words(
                &destination(),
                &Languages {
                    computer: Some(language.clone()),
                    account: None,
                },
            );
            assert!(words.starts_with(&fill(
                phrase,
                &[
                    ("host", "build.example.test".into()),
                    ("port", "2222".into()),
                    ("user", "runner".into()),
                ]
            )));
        }
    }
}
