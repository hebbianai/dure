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
//! matter, and how it asks is fixed by the platform it runs on
//! ([`ConsentAsking`]), so nothing a caller or an agent does can move it to
//! a weaker way:
//! - On macOS it always shows the system's prompt (Touch ID or the account
//!   password), with fixed words naming the server from its own catalog
//!   (host, port and user), which agents it opens up, and the code the
//!   asking command showed the person. Nobody but the person can answer it,
//!   whoever asked, and only consent given that way is honoured. With
//!   nobody at the screen no prompt can be shown, so no consent is given.
//!   After a prompt the person declined or left, no other is shown for a
//!   while, longer with each refusal in a row; the store keeps the
//!   refusals, so a restart doesn't lift the pause.
//! - On Linux and Windows the request carries the profile's host, typed by
//!   a person. The CLI asks for it only at an interactive terminal outside
//!   any agent, but an agent that talks to this backend itself can send it
//!   too: that way slows a hijacked local agent down, and doesn't stop one.
//!
//! On macOS consent stops an agent from turning this on through Dure's API
//! and CLI. Neither way stops code running as the same user that rewrites
//! Dure's own files, the backend's store among them; nothing inside Dure
//! can.

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentPutV1, ClientLinkConsentV1,
    ClientLinkDestinationV1, ClientLinkGrantedViaV1, ClientLinkScopeV1,
};
use dure_backend_client::{ProfileTransport, RuntimeConfig, read_catalog, selected_profile};
use dure_presence::{Languages, Phrases, PresenceError, fill};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, ServiceState};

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
    Presence(Arc<Prompt>),
    /// A person at a terminal who types the profile's host.
    Terminal,
}

/// The system's prompt as this backend shows it.
pub(crate) struct Prompt {
    asker: Arc<dyn AskPresence>,
    /// Held while a question is open, so one is open at a time, and whether
    /// a pause holds is read, and a refusal recorded, while it is held.
    open: Arc<tokio::sync::Mutex<()>>,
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
    /// The system's prompt on macOS, whoever is at the screen and however
    /// this backend was started; a terminal on every other platform.
    pub(crate) fn of_this_platform() -> Self {
        if cfg!(target_os = "macos") {
            Self::presence(Arc::new(SystemPresence))
        } else {
            Self::Terminal
        }
    }

    pub(crate) fn presence(asker: Arc<dyn AskPresence>) -> Self {
        Self::Presence(Arc::new(Prompt {
            asker,
            open: Arc::new(tokio::sync::Mutex::new(())),
        }))
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Presence(_) => "presence",
            Self::Terminal => "terminal",
        }
    }
}

impl Prompt {
    /// Asks the person, one question at a time, unless the prompts refused
    /// in a row still pause it. The answer is recorded by a task of its own,
    /// so a caller that goes away while the prompt is open doesn't keep a
    /// refusal from counting. Nothing here falls back to another way of
    /// asking.
    async fn ask(&self, state: &ServiceState, words: String) -> Result<(), BackendDispatchError> {
        let Ok(open) = Arc::clone(&self.open).try_lock_owned() else {
            return Err(refused(PresenceError::Busy));
        };
        let asked_at = clock()?;
        let refusals = state
            .store
            .client_link_prompt_refusals()
            .await
            .map_err(|error| WIRE.store_error(error))?;
        if refusals.is_some_and(|refusals| asked_at < refusals.paused_until_ms()) {
            return Err(
                BackendDispatchError::terminal("client_link_consent_paused").with_message(
                    "this Mac's prompt was declined or left unanswered too recently; each refusal \
                     in a row doubles the wait, up to 10 minutes",
                ),
            );
        }
        let asker = Arc::clone(&self.asker);
        let store = Arc::clone(&state.store);
        let answered = tokio::spawn(async move {
            let _open = open;
            let answer = tokio::task::spawn_blocking(move || asker.ask(&words, PROMPT_WAIT))
                .await
                .unwrap_or(Err(PresenceError::Unavailable));
            let recorded = match answer {
                Ok(()) => store.clear_client_link_prompt_refusals().await,
                Err(PresenceError::Cancelled | PresenceError::Failed) => {
                    let ended_at = clock().unwrap_or(asked_at);
                    store.record_client_link_prompt_refusal(ended_at).await
                }
                Err(PresenceError::Busy | PresenceError::Unavailable) => Ok(()),
            };
            (answer, recorded)
        });
        let (answer, recorded) = answered
            .await
            .unwrap_or((Err(PresenceError::Unavailable), Ok(())));
        recorded.map_err(|error| WIRE.store_error(error))?;
        answer.map_err(refused)
    }
}

/// The words of the system's prompt, after this program's name ("… is
/// trying to …"): the server as this backend's catalog names it, which
/// agents it opens up, and the asking command's code, in the computer's
/// language and again in the account's if that is another.
pub(crate) fn prompt_words(
    destination: &ClientLinkDestinationV1,
    scope: ClientLinkScopeV1,
    code: &str,
    languages: &Languages,
) -> String {
    static PHRASES: LazyLock<Phrases> =
        LazyLock::new(|| Phrases::parse(include_str!("client_link_prompt.json")));
    // The catalog admits only letters, digits and `.:-` in a host, and
    // letters, digits, `_` and `-` in a user, and a code is four digits, so
    // none can end the phrase or pose as another.
    let values = [
        ("host", destination.host.clone()),
        ("port", destination.port.to_string()),
        ("user", destination.user.clone()),
        ("code", code.to_owned()),
    ];
    let phrase = match scope {
        ClientLinkScopeV1::Introduced => "allow_introduced",
        ClientLinkScopeV1::Any => "allow_any",
    };
    PHRASES
        .words(languages, |copy| Ok::<_, ()>(fill(&copy[phrase], &values)))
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
            forget_removed_profiles(state).await?;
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
            let consents = consents(state)
                .await?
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
/// it did. The link that will read remote outboxes reads only under
/// consent this backend honours.
/// A backend that shows the prompt, on macOS, honours only consent given at
/// its prompt: a terminal's can have come from an agent that sent the host
/// itself.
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
        ConsentAsking::Presence(prompt) => {
            let (Some(code), None) = (&request.code, &request.typed_host) else {
                return Err(WIRE.request_invalid());
            };
            let languages = prompt.asker.languages();
            let words = prompt_words(&destination, request.scope, code, &languages);
            prompt.ask(state, words).await?;
            ClientLinkGrantedViaV1::Presence
        }
        ConsentAsking::Terminal => {
            if request.code.is_some() {
                return Err(WIRE.request_invalid());
            }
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

/// Why the prompt gave no consent.
fn refused(error: PresenceError) -> BackendDispatchError {
    match error {
        PresenceError::Cancelled | PresenceError::Failed => {
            BackendDispatchError::terminal("client_link_consent_declined")
                .with_message("the person didn't confirm on this Mac's prompt")
        }
        PresenceError::Busy => BackendDispatchError::terminal("client_link_consent_busy")
            .with_message("this Mac's prompt is already open for a request this one didn't make"),
        PresenceError::Unavailable => {
            BackendDispatchError::terminal("client_link_consent_unavailable").with_message(
                "this Mac can't show its confirmation prompt now: nobody may be logged in at its \
                 screen, or it has no password set",
            )
        }
    }
}

/// Every consent, after forgetting those of removed profiles: what every
/// reader of consents reads.
async fn consents(state: &ServiceState) -> Result<Vec<ClientLinkConsentV1>, BackendDispatchError> {
    forget_removed_profiles(state).await?;
    state
        .store
        .client_link_consents()
        .await
        .map_err(|error| WIRE.store_error(error))
}

/// Forgets the consents of profiles the catalog no longer has, whenever
/// consents are read, given or withdrawn. A profile added again under the
/// same ID then starts without one, and the consents stay within the
/// catalog's bound on profiles.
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
            prompt_words(
                &destination(),
                ClientLinkScopeV1::Introduced,
                "4821",
                &Languages::default()
            ),
            "allow messages from agents on the server build.example.test (port 2222, user runner) to reach the agents this Mac introduced to that server (code 4821)"
        );
        let both = Languages {
            computer: Some("en-US".into()),
            account: Some("ko-KR".into()),
        };
        assert_eq!(
            prompt_words(&destination(), ClientLinkScopeV1::Any, "0377", &both),
            "allow messages from agents on the server build.example.test (port 2222, user runner) to reach any agent on this Mac (code 0377)\n\n\
             서버 build.example.test(포트 2222, 사용자 runner)의 에이전트가 이 Mac의 모든 에이전트에게 메시지를 보내도록 허용하기 (코드 0377)"
        );
    }

    /// Every language names the host, the port, the user and the code once
    /// in each scope's phrase, in the seven languages the app's own prompt
    /// has, and the two scopes read differently: a wider consent never looks
    /// like a narrower one.
    #[test]
    fn every_language_names_the_server_and_the_scope() {
        let phrases: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("client_link_prompt.json")).unwrap();
        let mut languages: Vec<_> = phrases.keys().cloned().collect();
        languages.sort();
        assert_eq!(languages, ["en", "es", "fr", "ja", "ko", "pt", "zh"]);
        for (language, copy) in &phrases {
            let mut keys: Vec<_> = copy.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            assert_eq!(keys, ["allow_any", "allow_introduced"], "{language}");
            let mut shown = Vec::new();
            for (scope, key) in [
                (ClientLinkScopeV1::Introduced, "allow_introduced"),
                (ClientLinkScopeV1::Any, "allow_any"),
            ] {
                let phrase = copy[key].as_str().unwrap();
                for place in ["{host}", "{port}", "{user}", "{code}"] {
                    assert_eq!(phrase.matches(place).count(), 1, "{language} {key} {place}");
                }
                let words = prompt_words(
                    &destination(),
                    scope,
                    "4821",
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
                        ("code", "4821".into()),
                    ]
                )));
                shown.push(words);
            }
            assert_ne!(shown[0], shown[1], "{language}");
        }
    }
}
