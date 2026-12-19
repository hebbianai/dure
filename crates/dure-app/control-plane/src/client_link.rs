//! Consent for a remote backend to reach this computer's agents
//! (`client_link.v1`, #1799).
//!
//! - `client_link.consent.ask` and `client_link.consent.wait` (macOS):
//!   consent for one SSH backend profile at the system's prompt. `ask`
//!   shows the prompt, with a code this backend chose for it, and answers
//!   with that code once the prompt is showing; `wait` gives the answer.
//! - `client_link.consent.put` (Linux): consent for one SSH
//!   backend profile, with the host a person typed.
//! - `client_link.consent.remove`: withdraws it, from anywhere.
//!
//! Either way this backend reads where the profile points and which host
//! key it pins itself, and keeps both with the consent, sealed with its
//! consent key ([`ConsentKeys`]). Every change to the consents seals the
//! ones left under a new key, so a row written into the store by hand, or
//! one saved from before a change and written back, doesn't hold. Where the
//! key is a file (every build but a release-signed one on macOS), any
//! program running as the person can read it, so there the seal only stops
//! a row written without reading it.
//! - `client_link.consents`: how this backend asks, every consent, and
//!   whether it honours each now.
//! - `client_link.consents.reset`: drops every consent and relay consent,
//!   and empties the record of removed profiles: the repair for a record
//!   this backend can't read (#2202).
//!
//! `dure profiles remove` records each profile it takes out
//! (`backend-profile-removals.d/`, one file each, beside the catalog). No consent or
//! relay given for a recorded profile holds, and the next change drops them
//! the way a withdrawal does, forgets who was introduced to its backend and
//! the Runs started there until then, and takes the profile out of the record:
//! one added again under the same ID, for the same server or another, starts
//! with none of them, even when this backend was down meanwhile. A
//! record this backend can't read holds every consent back until it is
//! repaired.
//! - `client_link.introduce`, `client_link.record_run`, `client_link.runs`
//!   and `client_link.client`: this computer's CLI names an agent of this
//!   computer, records a Run it starts on a remote backend, and introduces
//!   it there; a client reads the recorded Runs back to draw each under its
//!   parent ([`introduce`]).
//!
//! This backend asks the person itself, so who sent the request doesn't
//! matter, and how it asks is fixed by the platform it runs on
//! ([`ConsentAsking`]), so nothing a caller or an agent does can move it to
//! a weaker way:
//! - On macOS it always shows the system's prompt (Touch ID or the account
//!   password), with fixed words naming the server from its own catalog
//!   (host, port and user), which agents it opens up, and a code it chose
//!   for that one prompt, which the asking command shows the person. Nobody
//!   but the person can answer it, whoever asked, and only consent given
//!   that way is honoured. With nobody at the screen no prompt can be
//!   shown, so no consent is given. After every prompt no other is shown
//!   for a while, longer with each refusal in a row. The store counts a
//!   prompt as refused before it is shown, so neither stopping the backend
//!   mid-prompt nor a second process on the store lifts the pause.
//! - On Linux the request carries the profile's host, typed by
//!   a person. The CLI asks for it only at an interactive terminal outside
//!   any agent, but an agent that talks to this backend itself can send it
//!   too: that way slows a hijacked local agent down, and doesn't stop one.
//!
//! On macOS consent stops an agent from turning this on through Dure's API
//! and CLI. Neither way stops code running as the same user that rewrites
//! Dure's own files, reads its key file, or deletes its keychain item and
//! plants another; nothing inside Dure can.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentAskV1, ClientLinkConsentPutV1,
    ClientLinkConsentV1, ClientLinkConsentWaitV1, ClientLinkDestinationV1, ClientLinkGrantedViaV1,
    ClientLinkPromptPauseV1, ClientLinkRelayAskV1, ClientLinkRelayConsentV1, ClientLinkRelayEndV1,
    ClientLinkRelayPutV1, ClientLinkRelayRemoveV1, ClientLinkScopeV1,
};
use dure_backend_client::profile_removals::{
    ProfileRemoval, clear_profile_removals, profile_removals, reset_profile_removals,
};
use dure_backend_client::{
    ProfileTransport, RuntimeConfig, has_no_catalog, read_catalog, selected_profile,
};
use dure_presence::{Languages, Phrases, PresenceError, fill};
use hmac::{Hmac, Mac as _};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::watch;

use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, ServiceState, SqliteDomainStore};

mod budget;
mod consent_key;
mod deliver;
mod introduce;
mod link;
mod message;
mod relay;
pub(crate) use budget::Rates;
#[cfg(test)]
pub(crate) use budget::{Budgets, Rate};
pub(crate) use consent_key::ConsentKeys;
use consent_key::{Key, KeyError, SwapError};
#[cfg(test)]
pub(crate) use deliver::{Decision, Held, decide};
pub(crate) use introduce::{CLIENT, INTRODUCE, RECORD_RUN, RUNS};
#[cfg(test)]
pub(crate) use link::{Boxed, LinkFailure, LinkPhase, RemoteOutbox};
pub(crate) use link::{LinkTiming, Links, RemoteOutboxes, SshOutboxes, keep as keep_links};
pub(crate) use message::framed_by_a_link;
#[cfg(test)]
pub(crate) use message::{EntryKey, Kind, frame, remote_sender};
#[cfg(test)]
pub(crate) use relay::Relayed;
pub(crate) use relay::{RELAY_DELIVER, RemoteInboxes, SshInboxes};

/// How this computer's backend dials a remote backend's profile: with its
/// own Hmux, which carries a profile that follows an SSH config alias along
/// the alias's route.
pub(crate) fn profile_dialing(hmux: &Path) -> dure_backend_client::RuntimeConfig {
    dure_backend_client::RuntimeConfig {
        route_command: Some(hmux.to_path_buf()),
        ..dure_backend_client::RuntimeConfig::default()
    }
}

pub(crate) const CONSENT_ASK: &str = "client_link.consent.ask";
pub(crate) const CONSENT_WAIT: &str = "client_link.consent.wait";
pub(crate) const CONSENT_PUT: &str = "client_link.consent.put";
pub(crate) const CONSENT_REMOVE: &str = "client_link.consent.remove";
pub(crate) const CONSENTS: &str = "client_link.consents";
pub(crate) const CONSENTS_RESET: &str = "client_link.consents.reset";
pub(crate) const RELAY_ASK: &str = "client_link.relay.ask";
pub(crate) const RELAY_PUT: &str = "client_link.relay.put";
pub(crate) const RELAY_REMOVE: &str = "client_link.relay.remove";

/// How long the system's prompt waits for the person before it closes as
/// cancelled. `consent.wait` has that much longer than an ordinary request.
pub(crate) const PROMPT_WAIT: Duration = Duration::from_secs(120);

/// The longest a prompt can be open: its wait, and the time the system has
/// to close it.
const PROMPT_OPEN_AT_MOST: Duration =
    Duration::from_secs(PROMPT_WAIT.as_secs() + dure_presence::CLOSE_WAIT.as_secs());

/// How long `consent.ask` gives the system to answer at once, as it does
/// when it can't show a prompt, before it says the prompt is showing.
const SHOWING_AFTER: Duration = Duration::from_millis(300);

/// Which came first for a prompt: `ask` handing out its code, or the prompt
/// ending as one that couldn't be shown. Whichever wins decides how an
/// ending that isn't a pass is counted.
const UNDECIDED: u8 = 0;
const CODE_HANDED_OUT: u8 = 1;
const ENDED_UNSHOWN: u8 = 2;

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
    /// Held while a prompt is open: one at a time in this process.
    open: Arc<tokio::sync::Mutex<()>>,
    /// The latest ask, whose answer `consent.wait` gives.
    latest: Mutex<Option<Ask>>,
}

#[derive(Clone)]
struct Ask {
    id: String,
    answer: watch::Receiver<Option<Answer>>,
}

/// What became of an ask: the consent the person gave, and whether keeping
/// it dropped the others, or why there is none.
type Answer = Result<Recorded, Unanswered>;

/// A consent or relay consent kept, and whether keeping it ended a retired
/// key's retirement, which dropped every other consent.
#[derive(Clone, Debug)]
struct Recorded {
    kept: Asked,
    others_dropped: bool,
}

impl Recorded {
    fn encode(&self) -> Value {
        let (name, kept) = match &self.kept {
            Asked::Consent(consent) => ("consent", json!(consent)),
            Asked::Relay(relay) => ("relay", json!(relay)),
        };
        json!({
            "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
            name: kept,
            "othersDropped": self.others_dropped,
        })
    }
}

/// What the person is asked for: a profile's consent, or a relay's.
#[derive(Clone, Debug)]
enum Asked {
    Consent(ClientLinkConsentV1),
    Relay(ClientLinkRelayConsentV1),
}

impl Asked {
    /// As given at `at`, when the person answered.
    fn given_at(self, at: i64) -> Self {
        match self {
            Self::Consent(consent) => Self::Consent(ClientLinkConsentV1 {
                granted_at_ms: at,
                ..consent
            }),
            Self::Relay(relay) => Self::Relay(ClientLinkRelayConsentV1 {
                granted_at_ms: at,
                ..relay
            }),
        }
    }

    /// Keeps it in place of any earlier one for its profile or pair.
    async fn record(
        self,
        store: &SqliteDomainStore,
        home: &Path,
        keys: &ConsentKeys,
    ) -> Result<Recorded, Changed> {
        match self {
            Self::Consent(consent) => record(store, home, keys, consent).await,
            Self::Relay(relay) => record_relay(store, home, keys, relay).await,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Unanswered {
    Prompt(PresenceError),
    /// The person passed, and the consent couldn't be sealed: its key, kept
    /// in that place, can't be used now.
    KeyUnavailable(&'static str),
    /// The person passed, and the old key was retired, but the consents
    /// couldn't be kept under the new one: none holds now.
    Dropped,
    /// The person passed, and the consent couldn't be recorded.
    NotRecorded,
    /// The person passed, and the record of removed profiles couldn't be
    /// read meanwhile.
    RemovalsUnreadable,
    /// The person passed and the consent was kept, and the record of
    /// removed profiles couldn't be brought up to it.
    RemovalsUnwritable,
}

impl Unanswered {
    fn error(self) -> BackendDispatchError {
        match self {
            Self::Prompt(error) => refused(error),
            Self::KeyUnavailable(place) => key_unavailable(place),
            Self::Dropped => consents_dropped(),
            Self::NotRecorded => BackendDispatchError::terminal("client_link_store_failed")
                .with_message("the person passed the prompt, and the consent couldn't be recorded"),
            Self::RemovalsUnreadable => removals_unreadable(),
            Self::RemovalsUnwritable => removals_unwritable(),
        }
    }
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
            latest: Mutex::new(None),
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
    /// Shows the prompt for `request`, one at a time: claims it in the
    /// store, unless the pause still holds, chooses its code, and answers
    /// with the code and the ask's ID once the prompt is showing. A task of
    /// its own waits for the person, records what the prompt ended as, and
    /// records the consent when the person passed, whether or not anyone
    /// waits for it. Nothing here falls back to another way of asking.
    async fn ask(
        &self,
        state: &ServiceState,
        request: ClientLinkConsentAskV1,
    ) -> Result<Value, BackendDispatchError> {
        request
            .validate()
            .map_err(|error| WIRE.store_error(error))?;
        let (destination, host_key_pin, generation) =
            profile_and_generation_now(state, &request.profile_id)?;
        refuse_second_profile(
            state,
            &request.profile_id,
            &destination,
            &host_key_pin,
            &generation,
        )
        .await?;
        let asked = Asked::Consent(ClientLinkConsentV1 {
            schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
            consent_id: random_id()?,
            profile_id: request.profile_id,
            destination: destination.clone(),
            host_key_pin,
            scope: request.scope,
            granted_via: ClientLinkGrantedViaV1::Presence,
            granted_at_ms: 0,
            mac: String::new(),
        });
        let scope = request.scope;
        self.show(state, asked, move |code, languages| {
            Some(prompt_words(&destination, scope, code, languages))
        })
        .await
    }

    /// Shows the prompt for a relay consent: both profiles' consents must
    /// hold, and its words, naming both servers, must fit whole.
    async fn ask_relay(
        &self,
        state: &ServiceState,
        request: ClientLinkRelayAskV1,
    ) -> Result<Value, BackendDispatchError> {
        request
            .validate()
            .map_err(|error| WIRE.store_error(error))?;
        let (from, to) =
            relay_ends_now(state, &request.from_profile_id, &request.to_profile_id).await?;
        let asked = Asked::Relay(ClientLinkRelayConsentV1 {
            schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
            consent_id: random_id()?,
            from: from.clone(),
            to: to.clone(),
            granted_via: ClientLinkGrantedViaV1::Presence,
            granted_at_ms: 0,
            mac: String::new(),
        });
        self.show(state, asked, move |code, languages| {
            relay_prompt_words(&from, &to, code, languages)
        })
        .await
    }

    /// Shows the prompt for `asked`, in `words` with its code, one at a
    /// time: chooses its code and the words, claims the prompt in the store,
    /// unless the pause still holds, and answers with the code and the ask's
    /// ID once the prompt is showing. A task of its own waits for the
    /// person, records what the prompt ended as, and keeps what was asked
    /// for when the person passed, whether or not anyone waits for it.
    /// Words that can't be shown whole aren't shown at all, and cost no
    /// pause. Nothing here falls back to another way of asking.
    async fn show(
        &self,
        state: &ServiceState,
        asked: Asked,
        words: impl FnOnce(&str, &Languages) -> Option<String>,
    ) -> Result<Value, BackendDispatchError> {
        let code = random_code()?;
        let words = words(&code, &self.asker.languages()).ok_or_else(|| {
            BackendDispatchError::terminal("client_link_relay_words_too_long").with_message(
                "the two servers' names are too long for this Mac's prompt to show whole",
            )
        })?;
        // A consent that can't be sealed isn't asked for: the person's pass
        // and the pause it costs would be spent for nothing.
        on_the_key(
            &state.consent_keys,
            ConsentKeys::stored,
            Err(KeyError::Unavailable),
        )
        .await
        .map_err(|_| key_unavailable(state.consent_keys.place()))?;
        let Ok(open) = Arc::clone(&self.open).try_lock_owned() else {
            return Err(refused(PresenceError::Busy));
        };
        let now = clock()?;
        let claim = claim_prompt(&state.store, now).await?;
        let ask_id = random_id()?;
        let (tell, answer) = watch::channel(None);
        let shown = Arc::new(AtomicU8::new(UNDECIDED));
        let decided = Arc::clone(&shown);
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(Ask {
            id: ask_id.clone(),
            answer: answer.clone(),
        });
        let asker = Arc::clone(&self.asker);
        let store = Arc::clone(&state.store);
        let home = state.home.clone();
        let keys = state.consent_keys.clone();
        let links = Arc::clone(&state.client_links);
        tokio::spawn(async move {
            let _open = open;
            let said = tokio::task::spawn_blocking(move || asker.ask(&words, PROMPT_WAIT))
                .await
                .unwrap_or(Err(PresenceError::Unavailable));
            let ended_at = clock().unwrap_or(now);
            // An ending that isn't a pass counts as a refusal, unless the
            // system said it couldn't show the prompt before `ask` handed
            // out its code. After that, the prompt was on the screen, however
            // it ended.
            let unshown = matches!(said, Err(PresenceError::Busy | PresenceError::Unavailable))
                && decided
                    .compare_exchange(
                        UNDECIDED,
                        ENDED_UNSHOWN,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok();
            let ended = match said {
                Ok(()) => ClientLinkPromptPauseV1::passed(ended_at),
                Err(_) if unshown => claim.not_shown(ended_at),
                Err(_) => claim.refused(ended_at),
            };
            // Should this fail, the claim stays: a longer pause, never a
            // shorter one.
            let _ = store
                .replace_client_link_prompt_pause(Some(claim), ended)
                .await;
            if said.is_ok() {
                // No message is delivered under the consent before once
                // this one is recorded.
                links.close_gates(None).await;
            }
            let answer = match said {
                Ok(()) => asked
                    .given_at(ended_at)
                    .record(&store, &home, &keys)
                    .await
                    .map_err(|error| match error {
                        Changed::KeyUnavailable => Unanswered::KeyUnavailable(keys.place()),
                        Changed::Dropped => Unanswered::Dropped,
                        Changed::RemovalsUnreadable => Unanswered::RemovalsUnreadable,
                        Changed::RemovalsUnwritable => Unanswered::RemovalsUnwritable,
                        Changed::Failed(_) => Unanswered::NotRecorded,
                    }),
                Err(error) => Err(Unanswered::Prompt(error)),
            };
            links.consents_changed();
            let _ = tell.send(Some(answer));
        });
        let mut early = answer;
        if tokio::time::timeout(SHOWING_AFTER, early.wait_for(Option::is_some))
            .await
            .is_ok()
        {
            let answered = early.borrow().clone();
            if let Some(Err(unanswered)) = answered {
                return Err(unanswered.error());
            }
        }
        if shown
            .compare_exchange(
                UNDECIDED,
                CODE_HANDED_OUT,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            // The system said it couldn't show the prompt just now; its
            // answer follows.
            let answered = early
                .wait_for(Option::is_some)
                .await
                .map(|answered| answered.clone())
                .ok()
                .flatten();
            return Err(match answered {
                Some(Err(unanswered)) => unanswered.error(),
                _ => refused(PresenceError::Unavailable),
            });
        }
        Ok(json!({
            "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
            "askId": ask_id,
            "code": code,
        }))
    }

    /// The answer to the ask `request` names, once the person gave it.
    async fn wait(&self, request: ClientLinkConsentWaitV1) -> Result<Value, BackendDispatchError> {
        request
            .validate()
            .map_err(|error| WIRE.store_error(error))?;
        let ask = self
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|ask| ask.id == request.ask_id)
            .ok_or_else(|| {
                BackendDispatchError::terminal("client_link_ask_unknown")
                    .with_message("this backend has no such ask: a later one replaced it")
            })?;
        let mut answer = ask.answer;
        let answered = answer
            .wait_for(Option::is_some)
            .await
            .map(|answered| answered.clone())
            .ok()
            .flatten()
            .unwrap_or(Err(Unanswered::Prompt(PresenceError::Unavailable)));
        match answered {
            Ok(recorded) => Ok(recorded.encode()),
            Err(unanswered) => Err(unanswered.error()),
        }
    }
}

/// Counts a prompt as refused before it is shown, unless the pause still
/// holds: one conditional replacement in the store, so that neither a
/// backend stopped mid-prompt and started again nor a second process on the
/// same store shows another before the pause is over. A pause stamped
/// further ahead than any prompt could have set, after the clock moved
/// back, is first brought within one pause of now.
async fn claim_prompt(
    store: &SqliteDomainStore,
    now: i64,
) -> Result<ClientLinkPromptPauseV1, BackendDispatchError> {
    let open_ms = i64::try_from(PROMPT_OPEN_AT_MOST.as_millis()).unwrap_or(i64::MAX);
    let paused = || {
        BackendDispatchError::terminal("client_link_consent_paused").with_message(
            "this Mac's prompt was shown too recently; each refusal in a row doubles the wait, up \
             to 10 minutes",
        )
    };
    let mut seen = store
        .client_link_prompt_pause()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    if let Some(found) = seen {
        let trusted = found.clamped(now, open_ms);
        if trusted != found {
            if !store
                .replace_client_link_prompt_pause(Some(found), trusted)
                .await
                .map_err(|error| WIRE.store_error(error))?
            {
                return Err(refused(PresenceError::Busy));
            }
            seen = Some(trusted);
        }
        if trusted.holds_at(now) {
            return Err(paused());
        }
    }
    let claim = ClientLinkPromptPauseV1::claimed(seen, now.saturating_add(open_ms));
    if !store
        .replace_client_link_prompt_pause(seen, claim)
        .await
        .map_err(|error| WIRE.store_error(error))?
    {
        return Err(refused(PresenceError::Busy));
    }
    Ok(claim)
}

/// Four random digits, chosen by this backend for one prompt.
fn random_code() -> Result<String, BackendDispatchError> {
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("backend_entropy_unavailable"))?;
    Ok(format!("{:04}", u32::from_le_bytes(bytes) % 10_000))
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
    // Within what the system shows whole: both languages while they fit,
    // otherwise the computer's alone.
    PHRASES
        .words_within(languages, |copy| Ok::<_, ()>(fill(&copy[phrase], &values)))
        .unwrap_or_default()
}

/// The words of the system's prompt for a relay consent: both servers, as
/// this backend's catalog names them, with the person's own profile names
/// for them, which tell apart two backends at one host, port and user; the
/// way messages go between them; and the asking command's code. `None` when
/// even the computer's language alone is too long to be shown whole: two
/// long host names can be.
pub(crate) fn relay_prompt_words(
    from: &ClientLinkRelayEndV1,
    to: &ClientLinkRelayEndV1,
    code: &str,
    languages: &Languages,
) -> Option<String> {
    static PHRASES: LazyLock<Phrases> =
        LazyLock::new(|| Phrases::parse(include_str!("client_link_prompt.json")));
    // As in [`prompt_words`]: no host, user, profile ID or code can end the
    // phrase; a profile ID is lowercase letters, digits, `.`, `_` and `-`.
    let values = [
        ("from_host", from.destination.host.clone()),
        ("from_port", from.destination.port.to_string()),
        ("from_user", from.destination.user.clone()),
        ("from_profile", from.profile_id.clone()),
        ("to_host", to.destination.host.clone()),
        ("to_port", to.destination.port.to_string()),
        ("to_user", to.destination.user.clone()),
        ("to_profile", to.profile_id.clone()),
        ("code", code.to_owned()),
    ];
    let words = PHRASES
        .words_within(languages, |copy| {
            Ok::<_, ()>(fill(&copy["allow_relay"], &values))
        })
        .ok()?;
    (words.encode_utf16().count() <= dure_presence::MAX_WORDS_UTF16).then_some(words)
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
        // A consent can't be recorded while the record of removed profiles
        // can't be read: refused before anyone is asked.
        CONSENT_ASK | CONSENT_PUT | RELAY_ASK | RELAY_PUT
            if profile_removals(&state.home).is_err() =>
        {
            Err(removals_unreadable())
        }
        CONSENT_ASK => match &state.consent_asking {
            ConsentAsking::Presence(prompt) => prompt.ask(state, WIRE.parse(body)?).await,
            ConsentAsking::Terminal => Err(WIRE.request_invalid()),
        },
        CONSENT_WAIT => match &state.consent_asking {
            ConsentAsking::Presence(prompt) => prompt.wait(WIRE.parse(body)?).await,
            ConsentAsking::Terminal => Err(WIRE.request_invalid()),
        },
        CONSENT_PUT => put(state, WIRE.parse(body)?).await,
        RELAY_ASK => match &state.consent_asking {
            ConsentAsking::Presence(prompt) => prompt.ask_relay(state, WIRE.parse(body)?).await,
            ConsentAsking::Terminal => Err(WIRE.request_invalid()),
        },
        RELAY_PUT => put_relay(state, WIRE.parse(body)?).await,
        RELAY_DELIVER => relay::take(state, WIRE.parse(body)?).await,
        RELAY_REMOVE => {
            let request: ClientLinkRelayRemoveV1 = WIRE.parse(body)?;
            request
                .validate()
                .map_err(|error| WIRE.store_error(error))?;
            let withdrawn = withdraw(
                state,
                Withdrawal::Relay {
                    from: &request.from_profile_id,
                    to: &request.to_profile_id,
                },
            )
            .await;
            state.client_links.consents_changed();
            let withdrawn = withdrawn?;
            Ok(json!({
                "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
                "removed": withdrawn.removed,
                "othersStopped": withdrawn.others_stopped,
            }))
        }
        INTRODUCE => introduce::introduce(state, WIRE.parse(body)?).await,
        RECORD_RUN => introduce::record_run(state, WIRE.parse(body)?).await,
        RUNS => introduce::runs(state, WIRE.parse(body)?).await,
        CLIENT => introduce::client(state, WIRE.parse(body)?).await,
        CONSENT_REMOVE => {
            let request: RemoveBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let withdrawn = withdraw(state, Withdrawal::Profile(&request.profile_id)).await;
            state.client_links.consents_changed();
            let withdrawn = withdrawn?;
            // Taken back now; the keeper takes back whatever this misses.
            if let Ok(holding) = try_holding_consents(state).await {
                let profiles: Vec<String> = holding
                    .into_iter()
                    .map(|consent| consent.profile_id)
                    .collect();
                withdraw_queued_inputs(state, &profiles).await;
            }
            Ok(json!({
                "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
                "removed": withdrawn.removed,
                "othersStopped": withdrawn.others_stopped,
            }))
        }
        CONSENTS_RESET => {
            let request: BareBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let withdrawn = withdraw(state, Withdrawal::Everything).await;
            state.client_links.consents_changed();
            let withdrawn = withdrawn?;
            withdraw_queued_inputs(state, &[] as &[&str]).await;
            Ok(json!({
                "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
                "removed": withdrawn.removed,
            }))
        }
        CONSENTS => {
            let request: BareBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let (set, key) = consents(state).await?;
            let key_usable = key.is_some();
            let relays = set
                .relays
                .iter()
                .map(|relay| {
                    let holds = honours_relay(state, key.as_ref(), relay, &set.consents);
                    json!({ "relay": relay, "holds": holds })
                })
                .collect::<Vec<_>>();
            let consents = set
                .consents
                .into_iter()
                .map(|consent| {
                    let lapsed = lapse(state, key.as_ref(), &consent);
                    let link = state.client_links.state(&consent.profile_id);
                    let mut entry = json!({
                        "consent": consent,
                        "holds": lapsed.is_none(),
                        "link": link,
                    });
                    if let Some(lapsed) = lapsed {
                        entry["lapsed"] = json!(lapsed);
                    }
                    entry
                })
                .collect::<Vec<_>>();
            Ok(json!({
                "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
                "asks": state.consent_asking.name(),
                // Whether consents can hold now at all: not while the key
                // is retired, missing or can't be read.
                "keyUsable": key_usable,
                "consents": consents,
                "relays": relays,
                // Relays given here pass between two real backends: a build
                // before this one told them apart by a name every backend
                // shares, and refused each one (#1799). A screen offers
                // relays only where this is said.
                "passesRelays": true,
            }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

/// Takes back the messages that wait as a Chat agent's queued input and
/// haven't started a turn, from every profile but those in `holding`, whose
/// consent holds: once consent stops holding, nothing more from there
/// reaches an agent. What was taken back was not delivered, as kept here.
/// Messages in an inbox stay, as everything delivered does; their wakes stop
/// ([`reaching_profile_tags`]). Returns whether it did all it found to do.
pub(crate) async fn withdraw_queued_inputs(
    state: &ServiceState,
    holding: &[impl AsRef<str>],
) -> bool {
    let holding: std::collections::HashSet<String> = holding
        .iter()
        .map(|profile| message::profile_tag(profile.as_ref()))
        .collect();
    let Ok(queued) = state
        .store
        .client_link_queued_inputs(message::INPUTS_PREFIX)
        .await
    else {
        return false;
    };
    let mut done = true;
    for (session, input) in queued {
        let Some((profile, digest)) = message::input_parts(&input) else {
            continue;
        };
        if holding.contains(profile) {
            continue;
        }
        let digest = digest.to_owned();
        let (Ok(interaction_session_id), Ok(client_message_id)) = (
            dure_app::AgentInteractionSessionIdV1::new(session),
            dure_app::AgentClientMessageIdV1::new(input),
        ) else {
            continue;
        };
        // One that started meanwhile has started: it isn't listed again.
        let canceled = state
            .agent_conversations
            .cancel_queued(&dure_app::AgentCancelQueuedTurnV1 {
                schema_version: 1,
                interaction_session_id,
                client_message_id,
                notice_revision: None,
            })
            .await;
        let recorded = match (canceled, clock()) {
            (Ok(()), Ok(at_ms)) => state
                .store
                .withdraw_client_link_delivery(&digest, at_ms)
                .await
                .is_ok(),
            _ => false,
        };
        done &= recorded;
    }
    done
}

/// The tags of the profiles whose consent holds now, which a remote
/// message's IDs carry; `None` when that can't be read now, and then no
/// remote message is acted on.
pub(crate) async fn reaching_profile_tags(
    state: &ServiceState,
) -> Option<std::collections::HashSet<String>> {
    let holding = try_holding_consents(state).await.ok()?;
    Some(
        holding
            .iter()
            .map(|consent| message::profile_tag(&consent.profile_id))
            .collect(),
    )
}

/// The profile tag a remote message's interaction ID carries, or `None` for
/// any other Message.
pub(crate) fn remote_message_profile_tag(interaction_id: &str) -> Option<&str> {
    message::interaction_profile_tag(interaction_id)
}

/// Whether this backend honours `consent` now: it is sealed under this
/// backend's consent key, `key`, it was given in a way this backend takes,
/// and the profile still points where it did and pins what it did. A link
/// reads a remote outbox only under consent this backend honours.
/// A backend that shows the prompt, on macOS, honours only consent given at
/// its prompt: a terminal's can have come from an agent that sent the host
/// itself.
pub(crate) fn honours(
    state: &ServiceState,
    key: Option<&Key>,
    consent: &ClientLinkConsentV1,
) -> bool {
    lapse(state, key, consent).is_none()
}

/// Why this backend doesn't honour `consent` now, or `None` when it does:
/// - `unconfirmed`: it isn't sealed under the key now, or there is none;
/// - `terminal`: a terminal gave it, and this backend asks at the prompt;
/// - `removals_unreadable`: this backend can't read its record of removed
///   profiles, so it can't tell whether the profile was removed;
/// - `moved`: the profile points elsewhere, pins another host key, is gone,
///   or was removed since, even if added again as it was.
pub(crate) fn lapse(
    state: &ServiceState,
    key: Option<&Key>,
    consent: &ClientLinkConsentV1,
) -> Option<&'static str> {
    if !key.is_some_and(|key| sealed_under(key, consent)) {
        return Some("unconfirmed");
    }
    if matches!(state.consent_asking, ConsentAsking::Presence(_))
        && consent.granted_via != ClientLinkGrantedViaV1::Presence
    {
        return Some("terminal");
    }
    match profile_removals(&state.home) {
        Err(_) => return Some("removals_unreadable"),
        Ok(removals) if removed(&removals, &consent.profile_id) => return Some("moved"),
        Ok(_) => {}
    }
    let pointed = profile_now(state, &consent.profile_id)
        .is_ok_and(|(destination, pin)| consent.holds_for(&destination, &pin));
    (!pointed).then_some("moved")
}

/// Whether the record of removed profiles names `profile_id`.
fn removed(removals: &[ProfileRemoval], profile_id: &str) -> bool {
    removals
        .iter()
        .any(|removal| removal.profile_id == profile_id)
}

/// Whether this backend honours `relay` now: sealed under `key`, given in a
/// way it takes, each profile still pointing where it did and pinning what
/// it did, each profile's own consent, among `consents`, honoured too, and
/// the two still expecting two backends. A profile repinned to the other's
/// generation since makes them one: what is held then settles not delivered,
/// as under a relay withdrawn.
pub(crate) fn honours_relay(
    state: &ServiceState,
    key: Option<&Key>,
    relay: &ClientLinkRelayConsentV1,
    consents: &[ClientLinkConsentV1],
) -> bool {
    let taken = match state.consent_asking {
        ConsentAsking::Presence(_) => relay.granted_via == ClientLinkGrantedViaV1::Presence,
        ConsentAsking::Terminal => true,
    };
    // The generation the end's profile expects, while the end holds.
    let end_now = |end: &ClientLinkRelayEndV1| {
        profile_and_generation_now(state, &end.profile_id)
            .ok()
            .filter(|(destination, pin, _)| end.holds_for(destination, pin))
            .filter(|_| {
                consents.iter().any(|consent| {
                    consent.profile_id == end.profile_id && honours(state, key, consent)
                })
            })
            .map(|(_, _, generation)| generation)
    };
    key.is_some_and(|key| sealed_under(key, relay))
        && taken
        && end_now(&relay.from)
            .zip(end_now(&relay.to))
            .is_some_and(|(from, to)| from != to)
}

/// Consent at a terminal, on Linux: the host the person typed
/// must be the profile's. A Mac takes consent only at its prompt.
async fn put(
    state: &ServiceState,
    request: ClientLinkConsentPutV1,
) -> Result<Value, BackendDispatchError> {
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    if !matches!(state.consent_asking, ConsentAsking::Terminal) {
        return Err(WIRE.request_invalid());
    }
    let (destination, host_key_pin, generation) =
        profile_and_generation_now(state, &request.profile_id)?;
    if request.typed_host.as_deref() != Some(destination.host.as_str()) {
        return Err(
            BackendDispatchError::terminal("client_link_consent_host_mismatch")
                .with_message("the host typed is not the one the profile points at"),
        );
    }
    refuse_second_profile(
        state,
        &request.profile_id,
        &destination,
        &host_key_pin,
        &generation,
    )
    .await?;
    let consent = ClientLinkConsentV1 {
        schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
        consent_id: random_id()?,
        profile_id: request.profile_id,
        destination,
        host_key_pin,
        scope: request.scope,
        granted_via: ClientLinkGrantedViaV1::Terminal,
        granted_at_ms: clock()?,
        mac: String::new(),
    };
    state.client_links.close_gates(None).await;
    let consent = record(&state.store, &state.home, &state.consent_keys, consent).await;
    state.client_links.consents_changed();
    let consent = consent.map_err(|error| error.into_error(&state.consent_keys))?;
    Ok(consent.encode())
}

/// Changes to the consents in this process, one at a time: each reads the
/// key, seals the result under a new one and puts that in place.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Why a change to the consents wasn't made.
enum Changed {
    /// The key can't be read or replaced now; nothing changed.
    KeyUnavailable,
    /// The old key was retired, and the consents couldn't be kept under the
    /// new one: none holds now.
    Dropped,
    /// The record of removed profiles can't be read; nothing changed.
    RemovalsUnreadable,
    /// The change was kept, and the record of removed profiles couldn't be
    /// brought up to it: the profiles it names hold nothing until it can.
    RemovalsUnwritable,
    Failed(BackendDispatchError),
}

impl Changed {
    fn into_error(self, keys: &ConsentKeys) -> BackendDispatchError {
        match self {
            Self::KeyUnavailable => key_unavailable(keys.place()),
            Self::Dropped => consents_dropped(),
            Self::RemovalsUnreadable => removals_unreadable(),
            Self::RemovalsUnwritable => removals_unwritable(),
            Self::Failed(error) => error,
        }
    }
}

fn removals_unreadable() -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_removals_unreadable").with_message(
        "this backend can't read its record of removed backend profiles, so no consent holds; \
         `dure profiles messages --reset` drops every consent and relay and starts the record \
         again",
    )
}

fn removals_unwritable() -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_removals_unwritable").with_message(
        "this backend changed the consents but couldn't update its record of removed backend \
         profiles beside its profile catalog; consents for those profiles don't hold until it can",
    )
}

fn key_unavailable(place: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_key_unavailable").with_message(&format!(
        "this backend can't read or keep the key it seals consent with, in {place}; nothing \
         changed"
    ))
}

fn consents_dropped() -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_consents_dropped").with_message(
        "this backend retired its consent key and couldn't keep the consents under a new one: \
         none holds now, and each must be given again",
    )
}

/// Runs a blocking call on the key away from the request threads.
async fn on_the_key<T: Send + 'static>(
    keys: &ConsentKeys,
    call: impl FnOnce(&ConsentKeys) -> T + Send + 'static,
    failed: T,
) -> T {
    let keys = keys.clone();
    tokio::task::spawn_blocking(move || call(&keys))
        .await
        .unwrap_or(failed)
}

/// The key consents are sealed under now: `None` when none was made, it was
/// taken away, or it is retired.
async fn read_key(keys: &ConsentKeys) -> Result<Option<Key>, BackendDispatchError> {
    on_the_key(keys, ConsentKeys::usable, Err(KeyError::Unavailable))
        .await
        .map_err(|_| key_unavailable(keys.place()))
}

/// Every consent and every relay consent: one set, which the consent key
/// seals as a whole.
#[derive(Default)]
struct ConsentSet {
    consents: Vec<ClientLinkConsentV1>,
    relays: Vec<ClientLinkRelayConsentV1>,
}

impl ConsentSet {
    /// Leaves out every relay that lacks the consent of one of its two
    /// profiles: a relay holds only beside them, so withdrawing either ends
    /// it, and giving that consent again doesn't bring it back.
    fn drop_unpaired_relays(&mut self) {
        let consents = &self.consents;
        let given = |profile: &str| consents.iter().any(|consent| consent.profile_id == profile);
        self.relays
            .retain(|relay| given(&relay.from.profile_id) && given(&relay.to.profile_id));
    }
}

/// Changes the consents, and returns them with the key they are sealed
/// under. It keeps the consents and relay consents sealed under the key
/// now, of profiles the catalog still has, applies `change`, drops each
/// relay that lacks one of its profiles' consents, and seals the result
/// under a new key. The new key takes the old one's place first, only if the old one is
/// still the one read; then the rows are kept, and a retired key is
/// reinstated. An interruption anywhere leaves nothing holding: the old key
/// never verifies anything again, so a row saved from before the change and
/// written back never holds.
async fn change_consents(
    store: &SqliteDomainStore,
    home: &Path,
    keys: &ConsentKeys,
    change: impl FnOnce(&mut ConsentSet),
) -> Result<Change, Changed> {
    change_consents_with(store, home, keys, Removals::Handle, change).await
}

/// What a change does with the record of removed profiles.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Removals {
    /// Drops the consents and relays of each recorded profile, then takes
    /// what it handled out of the record; refuses when it can't be read.
    Handle,
    /// The repair: reads none, and empties it once the change is kept. Only
    /// for a change that drops every consent.
    Reset,
}

/// [`change_consents`], doing `removals` with the record of removed
/// profiles.
async fn change_consents_with(
    store: &SqliteDomainStore,
    home: &Path,
    keys: &ConsentKeys,
    removals: Removals,
    change: impl FnOnce(&mut ConsentSet),
) -> Result<Change, Changed> {
    let _one = CHANGES.lock().await;
    let removed_profiles = match removals {
        Removals::Handle => profile_removals(home).map_err(|_| Changed::RemovalsUnreadable)?,
        Removals::Reset => Vec::new(),
    };
    let stored = on_the_key(keys, ConsentKeys::stored, Err(KeyError::Unavailable))
        .await
        .map_err(|_| Changed::KeyUnavailable)?;
    let retired = keys.is_retired();
    let rows = store
        .client_link_consents()
        .await
        .map_err(|error| Changed::Failed(WIRE.store_error(error)))?;
    let relay_rows = store
        .client_link_relay_consents()
        .await
        .map_err(|error| Changed::Failed(WIRE.store_error(error)))?;
    let rows_for: Vec<String> = rows
        .iter()
        .map(|consent| consent.profile_id.clone())
        .collect();
    let mut set = match stored.filter(|_| !retired) {
        Some(key) => ConsentSet {
            consents: rows
                .into_iter()
                .filter(|consent| sealed_under(&key, consent))
                .collect(),
            relays: relay_rows
                .into_iter()
                .filter(|relay| sealed_under(&key, relay))
                .collect(),
        },
        None => ConsentSet::default(),
    };
    if let Ok(catalog) = read_catalog(home) {
        set.consents.retain(|consent| {
            catalog
                .profiles
                .iter()
                .any(|profile| profile.id == consent.profile_id)
        });
    }
    set.consents
        .retain(|consent| !removed(&removed_profiles, &consent.profile_id));
    set.drop_unpaired_relays();
    let held: Vec<String> = set
        .consents
        .iter()
        .map(|consent| consent.profile_id.clone())
        .collect();
    change(&mut set);
    set.drop_unpaired_relays();
    let ConsentSet { consents, relays } = set;
    // Every profile whose row stops standing for a consent that held, by
    // this change or before it, has its recorded Runs forgotten with it: a
    // consent given again starts from none. A removed one's are forgotten as
    // the removal is settled, and not those recorded since.
    let withdrawn: Vec<String> = rows_for
        .into_iter()
        .filter(|profile| !removed(&removed_profiles, profile))
        .filter(|profile| {
            !(held.contains(profile)
                && consents
                    .iter()
                    .any(|consent| &consent.profile_id == profile))
        })
        .collect();
    let mut next = [0_u8; consent_key::KEY_BYTES];
    getrandom::fill(&mut next)
        .map_err(|_| Changed::Failed(BackendDispatchError::from("backend_entropy_unavailable")))?;
    let sealed: Vec<_> = consents
        .into_iter()
        .map(|consent| ClientLinkConsentV1 {
            mac: seal(&next, &consent),
            ..consent
        })
        .collect();
    let sealed_relays: Vec<_> = relays
        .into_iter()
        .map(|relay| ClientLinkRelayConsentV1 {
            mac: seal(&next, &relay),
            ..relay
        })
        .collect();
    let swapped = on_the_key(
        keys,
        move |keys| keys.swap(stored.as_ref(), &next),
        Err(SwapError::Untouched),
    )
    .await;
    let kept = match swapped {
        Err(SwapError::Untouched) => return Err(Changed::KeyUnavailable),
        Err(SwapError::Gone) => false,
        Ok(()) => store
            .replace_client_link_consents(&sealed, &sealed_relays, &withdrawn)
            .await
            .is_ok(),
    };
    if !kept {
        // The old key may be gone, or may come back if the swap didn't
        // reach the disk: retire it, so nothing from before holds either way.
        on_the_key(keys, ConsentKeys::retire, Err(KeyError::Unavailable))
            .await
            .ok();
        return Err(Changed::Dropped);
    }
    if retired {
        on_the_key(keys, ConsentKeys::reinstate, Err(KeyError::Unavailable))
            .await
            .map_err(|_| Changed::Dropped)?;
    }
    // Only once the change is kept: a profile still in the record holds
    // nothing meanwhile.
    settle_removals(store, home, removals, &removed_profiles)
        .await
        .map_err(|()| Changed::RemovalsUnwritable)?;
    Ok(Change {
        consents: sealed,
        relays: sealed_relays,
        key: next,
        ended_retirement: retired,
    })
}

/// Forgets what was kept for the profiles in `removed` beside their consents
/// until each was removed, then takes them out of the record. The repair can't
/// tell which profiles were removed, so it forgets that of every one.
async fn settle_removals(
    store: &SqliteDomainStore,
    home: &Path,
    removals: Removals,
    removed: &[ProfileRemoval],
) -> Result<(), ()> {
    match removals {
        Removals::Handle if removed.is_empty() => return Ok(()),
        Removals::Handle => {
            let profiles: Vec<(&str, i64)> = removed
                .iter()
                .map(|removal| (removal.profile_id.as_str(), removal.removed_at_ms))
                .collect();
            store
                .forget_client_link_profiles(&profiles, clock().map_err(|_| ())?)
                .await
                .map_err(|_| ())?;
            clear_profile_removals(home, removed)
        }
        Removals::Reset => {
            store
                .forget_client_link_profiles_but(&[])
                .await
                .map_err(|_| ())?;
            reset_profile_removals(home)
        }
    }
    .map_err(|_| ())
}

/// Forgets who was introduced to the backends of profiles this computer no
/// longer has, and the Runs started there: what was left before removing a
/// profile forgot it, and what a catalog edited by hand leaves. The last
/// profile removed takes the catalog with it. One that can't be read says
/// nothing of what is gone.
pub(crate) async fn forget_missing_profiles(state: &ServiceState) {
    let catalog = match read_catalog(&state.home) {
        Ok(catalog) => Some(catalog),
        Err(_) if has_no_catalog(&state.home) => None,
        Err(_) => return,
    };
    let profiles: Vec<&str> = catalog
        .iter()
        .flat_map(|catalog| &catalog.profiles)
        .map(|profile| profile.id.as_str())
        .collect();
    let _ = state.store.forget_client_link_profiles_but(&profiles).await;
}

/// A change made: the consents and relay consents now, the key they are
/// sealed under, and whether it ended a retirement, which dropped every
/// consent from before.
struct Change {
    consents: Vec<ClientLinkConsentV1>,
    relays: Vec<ClientLinkRelayConsentV1>,
    key: Key,
    ended_retirement: bool,
}

/// Keeps `consent` in place of any earlier one for its profile, and of any
/// other for its backend: one that lapsed could hold again beside it, and one
/// given at the same moment would.
async fn record(
    store: &SqliteDomainStore,
    home: &Path,
    keys: &ConsentKeys,
    consent: ClientLinkConsentV1,
) -> Result<Recorded, Changed> {
    let profile_id = consent.profile_id.clone();
    let expected = profile_in(home, &profile_id).map(|(_, _, generation)| generation);
    let change = change_consents(store, home, keys, |set| {
        set.consents.retain(|kept| {
            kept.profile_id != profile_id
                && !expected.as_ref().is_ok_and(|generation| {
                    is_for_backend(
                        home,
                        kept,
                        &consent.destination,
                        &consent.host_key_pin,
                        generation,
                    )
                })
        });
        set.consents.push(consent);
    })
    .await?;
    let others_dropped = change.ended_retirement;
    change
        .consents
        .into_iter()
        .find(|kept| kept.profile_id == profile_id)
        .map(|consent| Recorded {
            kept: Asked::Consent(consent),
            others_dropped,
        })
        .ok_or_else(|| {
            // The profile was removed while the person answered.
            Changed::Failed(
                BackendDispatchError::terminal("client_link_profile_unavailable")
                    .with_message("this computer has no usable backend profile with that ID"),
            )
        })
}

/// Keeps `relay` in place of any earlier one for its pair. It is kept only
/// beside both its profiles' consents.
async fn record_relay(
    store: &SqliteDomainStore,
    home: &Path,
    keys: &ConsentKeys,
    relay: ClientLinkRelayConsentV1,
) -> Result<Recorded, Changed> {
    let (from, to) = (relay.from.profile_id.clone(), relay.to.profile_id.clone());
    let change = change_consents(store, home, keys, |set| {
        set.relays.retain(|kept| !kept.is_pair(&from, &to));
        set.relays.push(relay);
    })
    .await?;
    let others_dropped = change.ended_retirement;
    change
        .relays
        .into_iter()
        .find(|kept| kept.is_pair(&from, &to))
        .map(|relay| Recorded {
            kept: Asked::Relay(relay),
            others_dropped,
        })
        .ok_or_else(|| {
            // A profile's consent was withdrawn while the person answered.
            Changed::Failed(relay_needs_consents())
        })
}

fn relay_needs_consents() -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_relay_needs_consents").with_message(
        "a relay holds only while messages from both backends are on: give consent for each \
         first",
    )
}

/// Whether `kept` is for the backend that a profile reaches at `destination`,
/// pinning `host_key_pin` and expecting `generation`: it was given for the
/// same place, it would hold there, also when one of the two was pinned
/// before that backend was updated, or its profile expects that generation
/// now, as one backend reached under two host names does.
fn is_for_backend(
    home: &Path,
    kept: &ClientLinkConsentV1,
    destination: &ClientLinkDestinationV1,
    host_key_pin: &str,
    generation: &str,
) -> bool {
    kept.destination.place() == destination.place()
        || kept.holds_for(destination, host_key_pin)
        || profile_in(home, &kept.profile_id).is_ok_and(|(_, _, expected)| expected == generation)
}

/// Refuses consent for `profile_id` while another profile of its backend has
/// one that holds. What a link delivers, and the Runs whose results it
/// expects, are kept by profile, so a backend read over two would deliver a
/// message twice. Two that hold already both go on until one is withdrawn.
async fn refuse_second_profile(
    state: &ServiceState,
    profile_id: &str,
    destination: &ClientLinkDestinationV1,
    host_key_pin: &str,
    generation: &str,
) -> Result<(), BackendDispatchError> {
    let holding = try_holding_consents(state)
        .await
        .map_err(|()| key_unavailable(state.consent_keys.place()))?;
    if holding.iter().any(|kept| {
        kept.profile_id != profile_id
            && is_for_backend(&state.home, kept, destination, host_key_pin, generation)
    }) {
        return Err(
            BackendDispatchError::terminal("client_link_consent_same_backend").with_message(
                "messages from this backend are on through another of its profiles: withdraw that \
                 consent first",
            ),
        );
    }
    Ok(())
}

/// Both ends of a relay as their profiles stand now. Each must be an SSH
/// profile whose own consent this backend honours now.
async fn relay_ends_now(
    state: &ServiceState,
    from: &str,
    to: &str,
) -> Result<(ClientLinkRelayEndV1, ClientLinkRelayEndV1), BackendDispatchError> {
    let end = |profile_id: &str| {
        profile_and_generation_now(state, profile_id).map(
            |(destination, host_key_pin, generation)| {
                let end = ClientLinkRelayEndV1 {
                    profile_id: profile_id.to_owned(),
                    destination,
                    host_key_pin,
                };
                (end, generation)
            },
        )
    };
    let ((from_end, from_generation), (to_end, to_generation)) = (end(from)?, end(to)?);
    // The generation each profile expects names its backend: one backend
    // reached under two host names expects one generation.
    if from_end.reaches_the_backend_of(&to_end) || from_generation == to_generation {
        return Err(
            BackendDispatchError::terminal("client_link_relay_same_backend").with_message(
                "the two profiles reach one backend, or two copies of one backend's home: a \
                 relay goes from one backend to another",
            ),
        );
    }
    let holding = try_holding_consents(state)
        .await
        .map_err(|()| key_unavailable(state.consent_keys.place()))?;
    let holds = |profile: &str| holding.iter().any(|consent| consent.profile_id == profile);
    if !(holds(from) && holds(to)) {
        return Err(relay_needs_consents());
    }
    Ok((from_end, to_end))
}

/// A relay consent at a terminal, on Linux: the host the person
/// typed must be that of `to`, the backend written into. A Mac takes consent
/// only at its prompt.
async fn put_relay(
    state: &ServiceState,
    request: ClientLinkRelayPutV1,
) -> Result<Value, BackendDispatchError> {
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    if !matches!(state.consent_asking, ConsentAsking::Terminal) {
        return Err(WIRE.request_invalid());
    }
    let (from, to) =
        relay_ends_now(state, &request.from_profile_id, &request.to_profile_id).await?;
    if request.typed_host.as_deref() != Some(to.destination.host.as_str()) {
        return Err(
            BackendDispatchError::terminal("client_link_consent_host_mismatch").with_message(
                "the host typed is not the one the profile messages would be relayed to points at",
            ),
        );
    }
    let relay = ClientLinkRelayConsentV1 {
        schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
        consent_id: random_id()?,
        from,
        to,
        granted_via: ClientLinkGrantedViaV1::Terminal,
        granted_at_ms: clock()?,
        mac: String::new(),
    };
    state.client_links.close_gates(None).await;
    let recorded = record_relay(&state.store, &state.home, &state.consent_keys, relay).await;
    state.client_links.consents_changed();
    let recorded = recorded.map_err(|error| error.into_error(&state.consent_keys))?;
    Ok(recorded.encode())
}

/// What a withdrawal did: whether there was a consent, and whether the
/// others stopped holding with it.
struct Withdrawn {
    removed: bool,
    others_stopped: bool,
}

/// What a withdrawal takes back: a profile's consent, with every relay to
/// or from it, or one relay's.
#[derive(Clone, Copy)]
enum Withdrawal<'a> {
    Profile(&'a str),
    Relay {
        from: &'a str,
        to: &'a str,
    },
    /// Every consent and relay consent, and the record of removed profiles
    /// emptied: the repair for a record this backend can't read, which can't
    /// say which profiles were removed (#2202).
    Everything,
}

impl Withdrawal<'_> {
    /// Whether the store has a row for it now.
    async fn had(self, store: &SqliteDomainStore) -> Result<bool, BackendDispatchError> {
        Ok(match self {
            Self::Profile(profile_id) => store
                .client_link_consents()
                .await
                .map_err(|error| WIRE.store_error(error))?
                .iter()
                .any(|consent| consent.profile_id == profile_id),
            Self::Relay { from, to } => store
                .client_link_relay_consents()
                .await
                .map_err(|error| WIRE.store_error(error))?
                .iter()
                .any(|relay| relay.is_pair(from, to)),
            Self::Everything => {
                !store
                    .client_link_consents()
                    .await
                    .map_err(|error| WIRE.store_error(error))?
                    .is_empty()
                    || !store
                        .client_link_relay_consents()
                        .await
                        .map_err(|error| WIRE.store_error(error))?
                        .is_empty()
            }
        })
    }

    /// What it does with the record of removed profiles.
    fn removals(self) -> Removals {
        match self {
            Self::Everything => Removals::Reset,
            Self::Profile(_) | Self::Relay { .. } => Removals::Handle,
        }
    }

    fn take_from(self, set: &mut ConsentSet) {
        match self {
            Self::Profile(profile_id) => set
                .consents
                .retain(|consent| consent.profile_id != profile_id),
            Self::Relay { from, to } => set.relays.retain(|relay| !relay.is_pair(from, to)),
            Self::Everything => {
                set.consents.clear();
                set.relays.clear();
            }
        }
    }

    /// Takes its row out alone, whatever the others hold.
    async fn remove_row(self, store: &SqliteDomainStore) {
        let _ = match self {
            Self::Profile(profile_id) => store.remove_client_link_consent(profile_id).await,
            Self::Relay { from, to } => store.remove_client_link_relay_consent(from, to).await,
            Self::Everything => {
                let profiles: Vec<String> = store
                    .client_link_consents()
                    .await
                    .map(|rows| rows.into_iter().map(|consent| consent.profile_id).collect())
                    .unwrap_or_default();
                store
                    .replace_client_link_consents(&[], &[], &profiles)
                    .await
            }
        };
    }
}

/// Withdraws a consent or a relay consent, from anywhere. Without a usable
/// key, the key is retired first, so that no consent holds until the next
/// change replaces it and a saved copy of this one can't come back. Once it
/// is retired the withdrawal holds, and every other consent has stopped,
/// whatever becomes of the row, which is taken out on its own.
async fn withdraw(
    state: &ServiceState,
    what: Withdrawal<'_>,
) -> Result<Withdrawn, BackendDispatchError> {
    // Its gate stays closed until the store has changed: once this returns,
    // nothing is being delivered or relayed under the consent, and nothing
    // will be. A relay holds both profiles' gates and its own.
    let gates = match what {
        Withdrawal::Profile(profile_id) => vec![profile_id.to_owned()],
        Withdrawal::Relay { from, to } => vec![link::relay_gate_key(from, to)],
        Withdrawal::Everything => every_gate(&state.store).await?,
    };
    let gates: Vec<&str> = gates.iter().map(String::as_str).collect();
    state
        .client_links
        .close_gates_while(&gates, withdraw_closed(state, what))
        .await
}

/// The gate of every consent and relay consent the store has.
async fn every_gate(store: &SqliteDomainStore) -> Result<Vec<String>, BackendDispatchError> {
    let consents = store
        .client_link_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    let relays = store
        .client_link_relay_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    Ok(consents
        .into_iter()
        .map(|consent| consent.profile_id)
        .chain(
            relays
                .iter()
                .map(|relay| link::relay_gate_key(&relay.from.profile_id, &relay.to.profile_id)),
        )
        .collect())
}

/// [`withdraw`], once its gate is closed.
async fn withdraw_closed(
    state: &ServiceState,
    what: Withdrawal<'_>,
) -> Result<Withdrawn, BackendDispatchError> {
    let had = what.had(&state.store).await?;
    let keys = &state.consent_keys;
    let stopped = Withdrawn {
        removed: had,
        others_stopped: true,
    };
    let changed = change_consents_with(&state.store, &state.home, keys, what.removals(), |set| {
        what.take_from(set);
    })
    .await;
    let withdrawn = match changed {
        Ok(change) => {
            return Ok(Withdrawn {
                removed: had,
                others_stopped: change.ended_retirement,
            });
        }
        Err(Changed::Dropped) => {
            what.remove_row(&state.store).await;
            stopped
        }
        Err(Changed::KeyUnavailable) => {
            let _one = CHANGES.lock().await;
            let retired = on_the_key(keys, ConsentKeys::retire, Err(KeyError::Unavailable))
                .await
                .is_ok()
                || keys.is_retired();
            if !retired {
                return Err(key_unavailable(keys.place()));
            }
            what.remove_row(&state.store).await;
            stopped
        }
        // Nothing holds while the record can't be read, and nothing can be
        // sealed anew: as without a key, the key is retired, so a saved copy
        // of the row never holds again, and the row goes alone. The record
        // stays for the repair.
        Err(Changed::RemovalsUnreadable) => {
            let _one = CHANGES.lock().await;
            let retired = on_the_key(keys, ConsentKeys::retire, Err(KeyError::Unavailable))
                .await
                .is_ok()
                || keys.is_retired();
            if !retired {
                return Err(key_unavailable(keys.place()));
            }
            what.remove_row(&state.store).await;
            return Ok(stopped);
        }
        // The withdrawal was kept; only the repair still owes the record.
        Err(Changed::RemovalsUnwritable) if what.removals() == Removals::Handle => {
            return Ok(Withdrawn {
                removed: had,
                others_stopped: false,
            });
        }
        Err(Changed::RemovalsUnwritable) => return Err(removals_unwritable()),
        Err(Changed::Failed(error)) => return Err(error),
    };
    // The repair empties the record once every row is gone, however they
    // went, as one change.
    if what.removals() == Removals::Reset {
        let _one = CHANGES.lock().await;
        settle_removals(&state.store, &state.home, Removals::Reset, &[])
            .await
            .map_err(|()| removals_unwritable())?;
    }
    Ok(withdrawn)
}

/// A record the consent key seals: a profile's consent or a relay's.
trait Sealed {
    /// The bytes its MAC covers, with a label of the record's kind.
    fn sealed_fields(&self) -> Vec<u8>;
    /// Its MAC, in hex.
    fn mac(&self) -> &str;
}

impl Sealed for ClientLinkConsentV1 {
    fn sealed_fields(&self) -> Vec<u8> {
        ClientLinkConsentV1::sealed_fields(self)
    }

    fn mac(&self) -> &str {
        &self.mac
    }
}

impl Sealed for ClientLinkRelayConsentV1 {
    fn sealed_fields(&self) -> Vec<u8> {
        ClientLinkRelayConsentV1::sealed_fields(self)
    }

    fn mac(&self) -> &str {
        &self.mac
    }
}

/// The MAC of `record`'s fields under `key`, in hex.
fn seal(key: &Key, record: &impl Sealed) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(&record.sealed_fields());
    let mut sealed = String::with_capacity(64);
    for byte in mac.finalize().into_bytes() {
        let _ = write!(sealed, "{byte:02x}");
    }
    sealed
}

/// Whether `record` carries the MAC of its fields under `key`, compared in
/// constant time.
fn sealed_under(key: &Key, record: &impl Sealed) -> bool {
    let Some(given) = hex_bytes(record.mac()) else {
        return false;
    };
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(&record.sealed_fields());
    mac.verify_slice(&given).is_ok()
}

fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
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

/// Every consent, after forgetting those of profiles the catalog no longer
/// has or the record of removed profiles names, which takes a change, with
/// the key to check them under: what every reader of consents reads.
async fn consents(state: &ServiceState) -> Result<(ConsentSet, Option<Key>), BackendDispatchError> {
    let key = read_key(&state.consent_keys).await.ok().flatten();
    let rows = state
        .store
        .client_link_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    let relays = state
        .store
        .client_link_relay_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    // A record that can't be read changes nothing here: every consent reads
    // as lapsed by it, and the repair is the person's.
    let Ok(removals) = profile_removals(&state.home) else {
        return Ok((
            ConsentSet {
                consents: rows,
                relays,
            },
            key,
        ));
    };
    // With no row at all, there is nothing a removal could still let hold:
    // what waits is taken out even without a key.
    if rows.is_empty() && relays.is_empty() && !removals.is_empty() {
        let _one = CHANGES.lock().await;
        settle_removals(&state.store, &state.home, Removals::Handle, &removals)
            .await
            .map_err(|()| removals_unwritable())?;
    }
    let pending = !removals.is_empty() && !(rows.is_empty() && relays.is_empty());
    let gone = read_catalog(&state.home).is_ok_and(|catalog| {
        rows.iter().any(|consent| {
            !catalog
                .profiles
                .iter()
                .any(|profile| profile.id == consent.profile_id)
        })
    });
    if key.is_none() || !(pending || gone) {
        return Ok((
            ConsentSet {
                consents: rows,
                relays,
            },
            key,
        ));
    }
    let change = change_consents(&state.store, &state.home, &state.consent_keys, |_| {})
        .await
        .map_err(|error| error.into_error(&state.consent_keys))?;
    state.client_links.consents_changed();
    Ok((
        ConsentSet {
            consents: change.consents,
            relays: change.relays,
        },
        Some(change.key),
    ))
}

/// The consents that hold now, read without changing anything: what the
/// links read. A removed profile's consent doesn't hold, so it needs no
/// forgetting here.
pub(crate) async fn holding_consents(state: &ServiceState) -> Vec<ClientLinkConsentV1> {
    try_holding_consents(state).await.unwrap_or_default()
}

/// The consents that hold now, or `Err` when the key or the store can't be
/// read now: then nothing is known to have stopped holding. With no key,
/// none holds.
pub(crate) async fn try_holding_consents(
    state: &ServiceState,
) -> Result<Vec<ClientLinkConsentV1>, ()> {
    let Some(key) = read_key(&state.consent_keys).await.map_err(|_| ())? else {
        return Ok(Vec::new());
    };
    let rows = state.store.client_link_consents().await.map_err(|_| ())?;
    Ok(rows
        .into_iter()
        .filter(|consent| honours(state, Some(&key), consent))
        .collect())
}

/// The relay consent from `from` to `to` that this backend honours now,
/// beside both profiles' own consents, or `None`. `Err` when the key or the
/// store can't be read now: then it isn't known to have stopped holding.
pub(crate) async fn holding_relay(
    state: &ServiceState,
    from: &str,
    to: &str,
) -> Result<Option<ClientLinkRelayConsentV1>, ()> {
    let Some(key) = read_key(&state.consent_keys).await.map_err(|_| ())? else {
        return Ok(None);
    };
    let consents = state.store.client_link_consents().await.map_err(|_| ())?;
    let relays = state
        .store
        .client_link_relay_consents()
        .await
        .map_err(|_| ())?;
    Ok(relays.into_iter().find(|relay| {
        relay.is_pair(from, to) && honours_relay(state, Some(&key), relay, &consents)
    }))
}

/// Where an SSH profile points now and the digest of the host-key material
/// it pins, as this backend reads them from its own profile catalog.
fn profile_now(
    state: &ServiceState,
    profile_id: &str,
) -> Result<(ClientLinkDestinationV1, String), BackendDispatchError> {
    profile_and_generation_now(state, profile_id).map(|(destination, pin, _)| (destination, pin))
}

/// As [`profile_now`], with the generation of the backend the profile
/// expects, from the same read: that, not the backend's name, which every
/// backend shares, tells two backends apart.
fn profile_and_generation_now(
    state: &ServiceState,
    profile_id: &str,
) -> Result<(ClientLinkDestinationV1, String, String), BackendDispatchError> {
    profile_in(&state.home, profile_id)
}

/// [`profile_and_generation_now`], by the profile catalog in `home`.
fn profile_in(
    home: &Path,
    profile_id: &str,
) -> Result<(ClientLinkDestinationV1, String, String), BackendDispatchError> {
    let unavailable = |_| {
        BackendDispatchError::terminal("client_link_profile_unavailable")
            .with_message("this computer has no usable backend profile with that ID")
    };
    let selected =
        selected_profile(home, &RuntimeConfig::default(), Some(profile_id)).map_err(unavailable)?;
    let (destination, pin) = pointed(&selected).ok_or_else(|| {
        BackendDispatchError::terminal("client_link_profile_not_remote")
            .with_message("consent is for a remote backend reached over SSH")
    })?;
    Ok((destination, pin, selected.profile.expected.generation))
}

/// Where a selected SSH profile points (the host, port and user, the
/// backend's endpoint there and the backend it expects), and the digest of
/// the host-key material it pins; `None` for a profile that isn't SSH.
fn pointed(
    selected: &dure_backend_client::SelectedProfile,
) -> Option<(ClientLinkDestinationV1, String)> {
    let (
        ProfileTransport::Ssh {
            host,
            port,
            user,
            endpoint,
            ..
        },
        Some(references),
    ) = (&selected.profile.transport, &selected.ssh_references)
    else {
        return None;
    };
    let endpoint = match endpoint {
        dure_backend_client::ProfileEndpoint::Tcp { host, port } => format!("tcp {host}:{port}"),
        dure_backend_client::ProfileEndpoint::UnixSocket { path } => {
            format!("unix {}", path.display())
        }
        dure_backend_client::ProfileEndpoint::WindowsNamedPipe { name } => format!("pipe {name}"),
    };
    let mut pin = String::with_capacity(64);
    for byte in references.known_hosts_file.digest {
        let _ = write!(pin, "{byte:02x}");
    }
    Some((
        ClientLinkDestinationV1 {
            host: host.clone(),
            port: *port,
            user: user.clone(),
            endpoint,
            backend_id: selected.profile.expected.backend_id.clone(),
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
            endpoint: "tcp 127.0.0.1:4681".into(),
            backend_id: "backend-1".into(),
        }
    }

    /// A seal verifies under its own key only, and only for the fields it
    /// was made over.
    #[test]
    fn a_seal_holds_under_its_key_for_its_fields() {
        let consent = ClientLinkConsentV1 {
            schema_version: 1,
            consent_id: "0".repeat(32),
            profile_id: "build-box".into(),
            destination: destination(),
            host_key_pin: "a".repeat(64),
            scope: ClientLinkScopeV1::Introduced,
            granted_via: ClientLinkGrantedViaV1::Presence,
            granted_at_ms: 1,
            mac: String::new(),
        };
        let key = [7_u8; 32];
        let sealed = ClientLinkConsentV1 {
            mac: seal(&key, &consent),
            ..consent.clone()
        };
        sealed.validate().unwrap();
        assert!(sealed_under(&key, &sealed));
        assert!(!sealed_under(&[8_u8; 32], &sealed));
        assert!(!sealed_under(&key, &consent));
        let widened = ClientLinkConsentV1 {
            scope: ClientLinkScopeV1::Any,
            ..sealed.clone()
        };
        assert!(!sealed_under(&key, &widened));
        for broken in ["zz".repeat(32), "0".repeat(63), sealed.mac[..62].to_owned()] {
            let broken = ClientLinkConsentV1 {
                mac: broken,
                ..sealed.clone()
            };
            assert!(!sealed_under(&key, &broken));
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
            assert_eq!(
                keys,
                ["allow_any", "allow_introduced", "allow_relay"],
                "{language}"
            );
            let relay = copy["allow_relay"].as_str().unwrap();
            for place in [
                "{from_host}",
                "{from_port}",
                "{from_user}",
                "{from_profile}",
                "{to_host}",
                "{to_port}",
                "{to_user}",
                "{to_profile}",
                "{code}",
            ] {
                assert_eq!(relay.matches(place).count(), 1, "{language} relay {place}");
            }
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

    /// A relay's prompt names both servers, the way messages go, and the
    /// code. Words that can't be shown whole, even in the computer's
    /// language alone, aren't shown: the code comes last and would be cut.
    #[test]
    fn a_relays_prompt_names_both_servers_whole_or_not_at_all() {
        let end = |profile_id: &str, destination: ClientLinkDestinationV1| ClientLinkRelayEndV1 {
            profile_id: profile_id.into(),
            destination,
            host_key_pin: "a".repeat(64),
        };
        let build = end("build-box", destination());
        let gpu = end(
            "gpu-box",
            ClientLinkDestinationV1 {
                host: "gpu.example.test".into(),
                port: 22,
                user: "dev".into(),
                ..destination()
            },
        );
        assert_eq!(
            relay_prompt_words(&build, &gpu, "4821", &Languages::default()).as_deref(),
            Some(
                "allow messages from agents on the server build.example.test (port 2222, user runner, profile build-box) to reach agents on the server gpu.example.test (port 22, user dev, profile gpu-box) through this Mac (code 4821)"
            )
        );
        // Two backends at one host, port and user read apart by their
        // profiles.
        let beside = end("ci-box", destination());
        let words = relay_prompt_words(&build, &beside, "4821", &Languages::default()).unwrap();
        assert!(words.contains("profile build-box") && words.contains("profile ci-box"));
        let longest = end(
            "p".repeat(64).as_str(),
            ClientLinkDestinationV1 {
                host: "h".repeat(253),
                user: "u".repeat(64),
                port: 65_535,
                ..destination()
            },
        );
        for language in ["en", "es", "fr", "ja", "ko", "pt", "zh"] {
            let languages = Languages {
                computer: Some(language.into()),
                account: None,
            };
            assert_eq!(
                relay_prompt_words(&longest, &longest, "4821", &languages),
                None,
                "{language}"
            );
            let words = relay_prompt_words(&build, &gpu, "4821", &languages).unwrap();
            assert!(
                words.ends_with("4821)") || words.ends_with("4821）"),
                "{language}"
            );
        }
        // Too long in the account's language, not in the computer's: the
        // computer's alone.
        const LONG_HOST: usize = 154;
        let long = |host: char| {
            end(
                if host == 'h' { "build-box" } else { "gpu-box" },
                ClientLinkDestinationV1 {
                    host: host.to_string().repeat(LONG_HOST),
                    ..gpu.destination.clone()
                },
            )
        };
        let words = relay_prompt_words(
            &long('h'),
            &long('g'),
            "4821",
            &Languages {
                computer: Some("en".into()),
                account: Some("es".into()),
            },
        )
        .unwrap();
        assert!(words.starts_with("allow messages") && words.ends_with("(code 4821)"));
        assert!(!words.contains("permitir"));
    }

    /// A relay's prompt is never cut either: in every pair of the seven
    /// languages, with the longest user and profile ID the catalog admits on
    /// both sides, port 65535 and any host length, the words stay within 500
    /// UTF-16 units. They keep both languages while both fit, and otherwise
    /// the computer's, which names both servers, both profiles and the code
    /// in full; when even that can't be shown whole, there are none and the
    /// consent is refused (`client_link_relay_words_too_long`). With those
    /// longest names, hosts of up to 29 characters are shown in every
    /// language.
    #[test]
    fn a_relays_words_fit_the_prompt_in_every_pair_of_languages() {
        const SHOWN_EVERYWHERE: usize = 29;
        let end = |profile: char, host: char, length: usize| ClientLinkRelayEndV1 {
            profile_id: profile.to_string().repeat(64),
            destination: ClientLinkDestinationV1 {
                host: host.to_string().repeat(length),
                port: 65_535,
                user: "u".repeat(64),
                ..destination()
            },
            host_key_pin: "a".repeat(64),
        };
        assert!(dure_backend_client::valid_profile_id(
            &end('p', 'h', 1).profile_id
        ));
        assert!(dure_backend_client::valid_ssh_user(
            &end('p', 'h', 1).destination.user
        ));
        assert!(dure_backend_client::valid_ssh_host(&"h".repeat(253)));
        let names = ["en", "es", "fr", "ja", "ko", "pt", "zh"];
        let mut longest_units = 0;
        for computer in names {
            let alone_in = Languages {
                computer: Some(computer.into()),
                account: None,
            };
            for account in names {
                let languages = Languages {
                    computer: Some(computer.into()),
                    account: Some(account.into()),
                };
                for length in 1..=253 {
                    let (from, to) = (end('p', 'h', length), end('q', 'g', length));
                    let alone = relay_prompt_words(&from, &to, "9999", &alone_in);
                    let Some(words) = relay_prompt_words(&from, &to, "9999", &languages) else {
                        assert!(alone.is_none(), "{computer}/{account} {length}");
                        assert!(length > SHOWN_EVERYWHERE, "{computer}/{account} {length}");
                        continue;
                    };
                    let units = words.encode_utf16().count();
                    assert!(
                        units <= dure_presence::MAX_WORDS_UTF16,
                        "{computer}/{account} {length}: {units}"
                    );
                    longest_units = longest_units.max(units);
                    let alone = alone.expect("the computer's language alone fits when both do");
                    assert!(words.starts_with(&alone), "{computer}/{account} {length}");
                    for name in [
                        &from.destination.host,
                        &to.destination.host,
                        &from.profile_id,
                        &to.profile_id,
                    ] {
                        assert!(alone.contains(name.as_str()), "{computer} {length}");
                    }
                    assert!(
                        alone.ends_with("9999)") || alone.ends_with("9999）"),
                        "{computer} {length}"
                    );
                }
            }
        }
        assert!(longest_units > 490, "{longest_units}");
    }

    /// The system cuts a prompt's reason at 512 UTF-16 units: in every pair
    /// of the seven languages, for either scope, with the longest host, user,
    /// port and code the catalog admits, the words stay within 500. They
    /// keep both languages while both fit, and otherwise the computer's,
    /// which names the server and the code in full.
    #[test]
    fn the_words_fit_the_prompt_in_every_pair_of_languages() {
        let longest = ClientLinkDestinationV1 {
            host: "h".repeat(253),
            port: 65_535,
            user: "u".repeat(64),
            ..destination()
        };
        assert!(dure_backend_client::valid_ssh_host(&longest.host));
        assert!(dure_backend_client::valid_ssh_user(&longest.user));
        let names = ["en", "es", "fr", "ja", "ko", "pt", "zh"];
        let mut longest_units = 0;
        for computer in names {
            for account in names {
                let languages = Languages {
                    computer: Some(computer.into()),
                    account: Some(account.into()),
                };
                for scope in [ClientLinkScopeV1::Introduced, ClientLinkScopeV1::Any] {
                    let words = prompt_words(&longest, scope, "9999", &languages);
                    let units = words.encode_utf16().count();
                    longest_units = longest_units.max(units);
                    assert!(
                        units <= dure_presence::MAX_WORDS_UTF16,
                        "{computer}/{account}: {units}"
                    );
                    let alone = prompt_words(
                        &longest,
                        scope,
                        "9999",
                        &Languages {
                            computer: Some(computer.into()),
                            account: None,
                        },
                    );
                    assert!(words.starts_with(&alone), "{computer}/{account}");
                    assert!(alone.contains(&longest.host) && alone.contains("9999"));
                    // An everyday server keeps both languages.
                    let short = prompt_words(&destination(), scope, "9999", &languages);
                    if computer != account {
                        assert!(short.contains("\n\n"), "{computer}/{account}");
                    }
                }
            }
        }
        assert!(longest_units > 400, "{longest_units}");
    }
}
