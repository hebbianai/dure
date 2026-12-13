//! Consent for a remote backend to reach this computer's agents
//! (`client_link.v1`, #1799).
//!
//! - `client_link.consent.ask` and `client_link.consent.wait` (macOS):
//!   consent for one SSH backend profile at the system's prompt. `ask`
//!   shows the prompt, with a code this backend chose for it, and answers
//!   with that code once the prompt is showing; `wait` gives the answer.
//! - `client_link.consent.put` (Linux and Windows): consent for one SSH
//!   backend profile, with the host a person typed.
//! - `client_link.consent.remove`: withdraws it, from anywhere.
//!
//! Either way this backend reads where the profile points and which host
//! key it pins itself, and keeps both with the consent, sealed with a key
//! only it keeps ([`ConsentKeys`]): a row written into its store by hand,
//! or sealed under an earlier key, never holds.
//! - `client_link.consents`: how this backend asks, every consent, and
//!   whether it honours each now.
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
//! - On Linux and Windows the request carries the profile's host, typed by
//!   a person. The CLI asks for it only at an interactive terminal outside
//!   any agent, but an agent that talks to this backend itself can send it
//!   too: that way slows a hijacked local agent down, and doesn't stop one.
//!
//! On macOS consent stops an agent from turning this on through Dure's API
//! and CLI. Neither way stops code running as the same user that rewrites
//! Dure's own files or its keychain item, the backend's store and key among
//! them; nothing inside Dure can.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentAskV1, ClientLinkConsentPutV1,
    ClientLinkConsentV1, ClientLinkConsentWaitV1, ClientLinkDestinationV1, ClientLinkGrantedViaV1,
    ClientLinkPromptPauseV1, ClientLinkScopeV1,
};
use dure_backend_client::{ProfileTransport, RuntimeConfig, read_catalog, selected_profile};
use dure_presence::{Languages, Phrases, PresenceError, fill};
use hmac::{Hmac, Mac as _};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::watch;

use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, ServiceState, SqliteDomainStore};

mod consent_key;
pub(crate) use consent_key::ConsentKeys;
use consent_key::{Key, KeyError};

pub(crate) const CONSENT_ASK: &str = "client_link.consent.ask";
pub(crate) const CONSENT_WAIT: &str = "client_link.consent.wait";
pub(crate) const CONSENT_PUT: &str = "client_link.consent.put";
pub(crate) const CONSENT_REMOVE: &str = "client_link.consent.remove";
pub(crate) const CONSENTS: &str = "client_link.consents";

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

/// What became of an ask: the consent the person gave, or why there is
/// none.
type Answer = Result<ClientLinkConsentV1, Unanswered>;

#[derive(Clone, Copy, Debug)]
enum Unanswered {
    Prompt(PresenceError),
    /// The person passed, and the consent couldn't be recorded.
    NotRecorded,
}

impl Unanswered {
    fn error(self) -> BackendDispatchError {
        match self {
            Self::Prompt(error) => refused(error),
            Self::NotRecorded => BackendDispatchError::terminal("client_link_store_failed")
                .with_message("the person passed the prompt, and the consent couldn't be recorded"),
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
        let (destination, host_key_pin) = profile_now(state, &request.profile_id)?;
        let Ok(open) = Arc::clone(&self.open).try_lock_owned() else {
            return Err(refused(PresenceError::Busy));
        };
        let now = clock()?;
        let claim = claim_prompt(&state.store, now).await?;
        let code = random_code()?;
        let ask_id = random_id()?;
        let words = prompt_words(&destination, request.scope, &code, &self.asker.languages());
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
        let consent = ClientLinkConsentV1 {
            schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
            consent_id: random_id()?,
            profile_id: request.profile_id,
            destination,
            host_key_pin,
            scope: request.scope,
            granted_via: ClientLinkGrantedViaV1::Presence,
            granted_at_ms: now,
            mac: String::new(),
        };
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
            let answer = match said {
                Ok(()) => record(
                    &store,
                    &home,
                    &keys,
                    ClientLinkConsentV1 {
                        granted_at_ms: ended_at,
                        ..consent
                    },
                )
                .await
                .map_err(|_| Unanswered::NotRecorded),
                Err(error) => Err(Unanswered::Prompt(error)),
            };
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
            Ok(consent) => WIRE.encode(&consent),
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
        CONSENT_ASK => match &state.consent_asking {
            ConsentAsking::Presence(prompt) => prompt.ask(state, WIRE.parse(body)?).await,
            ConsentAsking::Terminal => Err(WIRE.request_invalid()),
        },
        CONSENT_WAIT => match &state.consent_asking {
            ConsentAsking::Presence(prompt) => prompt.wait(WIRE.parse(body)?).await,
            ConsentAsking::Terminal => Err(WIRE.request_invalid()),
        },
        CONSENT_PUT => put(state, WIRE.parse(body)?).await,
        CONSENT_REMOVE => {
            let request: RemoveBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            forget_removed_profiles(&state.store, &state.home)
                .await
                .map_err(|error| WIRE.store_error(error))?;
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
            let key = state.consent_keys.read().ok();
            let consents = consents(state)
                .await?
                .into_iter()
                .map(|consent| {
                    let holds = honours(state, key.as_ref(), &consent);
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

/// Whether this backend honours `consent` now: it is sealed under this
/// backend's consent key, `key`, it was given in a way this backend takes,
/// and the profile still points where it did and pins what it did. The
/// link that will read remote outboxes reads only under consent this
/// backend honours.
/// A backend that shows the prompt, on macOS, honours only consent given at
/// its prompt: a terminal's can have come from an agent that sent the host
/// itself.
pub(crate) fn honours(
    state: &ServiceState,
    key: Option<&Key>,
    consent: &ClientLinkConsentV1,
) -> bool {
    let taken = match state.consent_asking {
        ConsentAsking::Presence(_) => consent.granted_via == ClientLinkGrantedViaV1::Presence,
        ConsentAsking::Terminal => true,
    };
    key.is_some_and(|key| sealed_under(key, consent))
        && taken
        && profile_now(state, &consent.profile_id)
            .is_ok_and(|(destination, pin)| consent.holds_for(&destination, &pin))
}

/// Consent at a terminal, on Linux and Windows: the host the person typed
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
    let (destination, host_key_pin) = profile_now(state, &request.profile_id)?;
    if request.typed_host.as_deref() != Some(destination.host.as_str()) {
        return Err(
            BackendDispatchError::terminal("client_link_consent_host_mismatch")
                .with_message("the host typed is not the one the profile points at"),
        );
    }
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
    let consent = record(&state.store, &state.home, &state.consent_keys, consent).await?;
    WIRE.encode(&consent)
}

/// Seals `consent` and keeps it, after forgetting the consents of removed
/// profiles.
async fn record(
    store: &SqliteDomainStore,
    home: &Path,
    keys: &ConsentKeys,
    consent: ClientLinkConsentV1,
) -> Result<ClientLinkConsentV1, BackendDispatchError> {
    let key = sealing_key(store, keys).await?;
    let consent = ClientLinkConsentV1 {
        mac: seal(&key, &consent),
        ..consent
    };
    forget_removed_profiles(store, home)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    store
        .put_client_link_consent(&consent)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    Ok(consent)
}

/// This backend's consent key, made the first time it is needed. A new key
/// drops every consent: none sealed under another can hold, and the person
/// gives them again.
async fn sealing_key(
    store: &SqliteDomainStore,
    keys: &ConsentKeys,
) -> Result<Key, BackendDispatchError> {
    let unavailable = || {
        BackendDispatchError::terminal("client_link_key_unavailable").with_message(
            "this backend can't read or make the key it seals consent with: on a Mac, the \
             login keychain may be locked",
        )
    };
    match keys.read() {
        Ok(key) => return Ok(key),
        Err(KeyError::Missing) => {}
        Err(_) => return Err(unavailable()),
    }
    match keys.create() {
        Ok(key) => {
            store
                .clear_client_link_consents()
                .await
                .map_err(|error| WIRE.store_error(error))?;
            Ok(key)
        }
        Err(KeyError::Exists) => keys.read().map_err(|_| unavailable()),
        Err(_) => Err(unavailable()),
    }
}

/// The MAC of `consent`'s fields under `key`, in hex.
fn seal(key: &Key, consent: &ClientLinkConsentV1) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(&consent.sealed_fields());
    let mut sealed = String::with_capacity(64);
    for byte in mac.finalize().into_bytes() {
        let _ = write!(sealed, "{byte:02x}");
    }
    sealed
}

/// Whether `consent` carries the MAC of its fields under `key`, compared in
/// constant time.
fn sealed_under(key: &Key, consent: &ClientLinkConsentV1) -> bool {
    let Some(given) = hex_bytes(&consent.mac) else {
        return false;
    };
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(&consent.sealed_fields());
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

/// Every consent, after forgetting those of removed profiles: what every
/// reader of consents reads.
async fn consents(state: &ServiceState) -> Result<Vec<ClientLinkConsentV1>, BackendDispatchError> {
    forget_removed_profiles(&state.store, &state.home)
        .await
        .map_err(|error| WIRE.store_error(error))?;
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
async fn forget_removed_profiles(
    store: &SqliteDomainStore,
    home: &Path,
) -> Result<(), dure_app::DomainStoreErrorV1> {
    let Ok(catalog) = read_catalog(home) else {
        return Ok(());
    };
    for consent in store.client_link_consents().await? {
        if !catalog
            .profiles
            .iter()
            .any(|profile| profile.id == consent.profile_id)
        {
            store
                .remove_client_link_consent(&consent.profile_id)
                .await?;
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
