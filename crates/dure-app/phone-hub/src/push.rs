//! Paired-device delivery. The notification service alone owns APNs credentials
//! and deduplication; the existing registry owns consent and token replacement.
//!
//! A hub is given a [`PushService`], which knows where the service is
//! (`address.rs`), and decides here what to sign, whom to send to and what an
//! answer means.

mod address;
mod https;
mod record;
mod registration;
mod sign;
#[cfg(any(test, feature = "test-support"))]
pub mod test_grant;
#[cfg(test)]
mod test_service;

pub use address::{OVERRIDE_FILE, ServiceInUse};
pub use https::tls_config;
pub(crate) use record::expires_at as grant_expires_at;
pub use record::{AlertRoute, AlertState, PushApi};
use registration::ask_v1;
pub use registration::{Registration, register_again};
pub(crate) use registration::{answer_registration, answer_subscription};
pub use sign::SignedRequest;
use sign::{V2, sign_reconcile, sign_request};

use super::devices::DeviceRegistry;
use super::identity;
use super::trouble::HubTrouble;
use address::{Address, Api, Resolved, Route};
use dure_hub_protocol::push::{
    PushApproval, PushChatApproval, PushGrant, PushId, PushKind, PushReply, PushSubscription,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

/// Names, in a debug build only, a file that takes each signed request in
/// place of the push service, answered as taken. Native QA reads it where a
/// test service's certificate cannot be trusted without changing the
/// computer's own trust store (#1246 S3 design 11).
pub const RECORD_ENV: &str = "DURE_QA_PUSH_RECORD";

/// The base URL a recording service is reached at: never dialed.
const RECORDED_SERVICE: &str = "https://push.qa.invalid/";

static SEND_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
/// At most this many background wakes may be in flight at once, leaving the
/// remaining transport slots free for user-facing alerts.
static WAKE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// The signed event is identifiers only: what the agent asked or said stays
/// on this computer, which the phone asks over its paired channel.
///
/// Read from outside the hub, as `phone_hub.alert` and the app's command read
/// it, it is never a `message`: only the hub's own notices send one, within
/// their budget.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushEvent {
    #[serde(deserialize_with = "not_a_message")]
    kind: PushKind,
    event_id: String,
    /// The agent a tap on the alert opens on the phone.
    #[serde(
        default,
        deserialize_with = "opaque",
        skip_serializing_if = "Option::is_none"
    )]
    session_id: Option<PushId>,
    /// The pending approval Allow once and Deny on the alert answer. Only
    /// beside an `approval` event whose request the phone can answer.
    #[serde(
        default,
        deserialize_with = "opaque",
        skip_serializing_if = "Option::is_none"
    )]
    approval: Option<PushApproval>,
    /// A Chat permission in place of a terminal approval. Earlier push
    /// services ignore this field and deliver the same alert without buttons.
    #[serde(
        default,
        deserialize_with = "opaque",
        skip_serializing_if = "Option::is_none"
    )]
    chat_approval: Option<PushChatApproval>,
    /// The process a text reply on a finished turn's alert reaches. Only
    /// beside a `done` event of an agent whose prompts this desktop serves.
    #[serde(
        default,
        deserialize_with = "opaque",
        skip_serializing_if = "Option::is_none"
    )]
    reply: Option<PushReply>,
    /// The notice whose text the phone asks for. Only beside a `message`.
    #[serde(
        default,
        deserialize_with = "opaque",
        skip_serializing_if = "Option::is_none"
    )]
    notice: Option<PushId>,
}

impl PushEvent {
    /// The alert `event_id` of `kind`, about the agent `session_id`.
    pub(crate) fn new(
        kind: PushKind,
        event_id: String,
        session_id: Option<PushId>,
        answer: Option<crate::alerts::Approval>,
        reply: Option<PushReply>,
        notice: Option<PushId>,
    ) -> Self {
        let (approval, chat_approval) = match answer {
            Some(crate::alerts::Approval::Terminal(host)) => (Some(host), None),
            Some(crate::alerts::Approval::Chat(chat)) => (None, Some(chat)),
            None => (None, None),
        };
        Self {
            kind,
            event_id,
            session_id,
            approval,
            chat_approval,
            reply,
            notice,
        }
    }

    #[must_use]
    pub fn kind(&self) -> PushKind {
        self.kind
    }

    #[must_use]
    pub fn event_id(&self) -> &str {
        &self.event_id
    }

    /// The same event under another id.
    fn with_event_id(&self, event_id: String) -> Self {
        Self {
            event_id,
            ..self.clone()
        }
    }

    #[must_use]
    pub fn session_id(&self) -> Option<&PushId> {
        self.session_id.as_ref()
    }

    #[must_use]
    pub fn approval(&self) -> Option<&PushApproval> {
        self.approval.as_ref()
    }

    #[must_use]
    pub fn chat_approval(&self) -> Option<&PushChatApproval> {
        self.chat_approval.as_ref()
    }

    #[must_use]
    pub fn reply(&self) -> Option<&PushReply> {
        self.reply.as_ref()
    }

    #[must_use]
    pub fn notice(&self) -> Option<&PushId> {
        self.notice.as_ref()
    }

    /// Keeps each answer the alert offers only where the phone can give it:
    /// an approval on an approval event, a reply on a finished turn of an
    /// Hmux-managed agent whose prompts this desktop serves (`provider`).
    fn offer_only_answerable(&mut self, provider: Option<&str>) {
        if self.session_id.is_none()
            || self.kind != PushKind::Approval
            || (self.approval.is_some() && self.chat_approval.is_some())
        {
            self.approval = None;
            self.chat_approval = None;
        }
        let serves = provider.is_some_and(|provider| {
            dure_hub_conversation::serves_conversation(
                &hmux_client::SessionClass::Managed,
                provider,
            )
        });
        if self.session_id.is_none() || self.kind != PushKind::Done || !serves {
            self.reply = None;
        }
        // A command's message names its notice without an agent.
        if self.kind != PushKind::Message {
            self.notice = None;
        }
    }

    /// The same message without its notice, when it names one and no agent:
    /// the alert as a service from before that shape takes it (#1297). None
    /// for any other event.
    fn without_agentless_notice(&self) -> Option<Self> {
        (self.session_id.is_none() && self.notice.is_some()).then(|| Self {
            notice: None,
            ..self.clone()
        })
    }
}

/// Refuses the kind only the hub's own notices send.
fn not_a_message<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PushKind, D::Error> {
    match PushKind::deserialize(deserializer)? {
        PushKind::Message => Err(serde::de::Error::custom(
            "Only the hub's own notices send a message",
        )),
        kind => Ok(kind),
    }
}

/// An identifier outside the opaque alphabet is dropped at this boundary: the
/// alert still goes, without the tap target or actions it would have named.
fn opaque<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Ok(Option::<serde_json::Value>::deserialize(deserializer)?
        .and_then(|value| serde_json::from_value(value).ok()))
}

/// The service did not answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unreachable;

/// What the service answered: the status, when it asked to be tried again,
/// if it did (`Retry-After`, in seconds), and what its JSON body says.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub retry_after: Option<Duration>,
    /// The body's `status`. On v2 it tells a refusal of the bound phone's
    /// own grant (`grant_expired`, `grant_superseded`) from the bare
    /// `refused` the service gives anyone else.
    pub said: Option<String>,
    /// The body's `key`: the phone key a challenge went to.
    pub key: Option<String>,
}

impl From<u16> for Answer {
    fn from(status: u16) -> Self {
        Self {
            status,
            retry_after: None,
            said: None,
            key: None,
        }
    }
}

impl Answer {
    /// `status` with a body that says `said`.
    #[must_use]
    pub fn saying(status: u16, said: &str) -> Self {
        Self {
            said: Some(said.to_owned()),
            ..Self::from(status)
        }
    }
}

/// The HTTP client a hub's signed requests go out through. It posts the
/// request as JSON, follows no redirect and gives up after a timeout.
pub trait PushHttp: Send + Sync {
    /// Post from a thread that may block, and return the answer.
    fn post(&self, url: &Url, request: &SignedRequest) -> Result<Answer, Unreachable>;
}

/// What became of one alert for one phone.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// The service took it.
    Delivered,
    /// The service said this subscription will never deliver again, and it
    /// was retired.
    Retired,
    /// Refused for good: sending the same alert again changes nothing. No
    /// push service on this computer, or the service's 403 or 422.
    Refused(String),
    /// The relay does not serve this kind. Keep the registration for other alerts.
    UnsupportedKind,
    /// Not now. Try again, not before `retry_after` when the service said.
    Later {
        retry_after: Option<Duration>,
        why: String,
    },
}

impl Delivery {
    /// The service has not taken this phone, so nothing was asked of it. The
    /// alert is tried again as if it had not answered.
    #[must_use]
    pub fn not_taken() -> Self {
        Self::Later {
            retry_after: None,
            why: "The push service has not taken this phone yet".to_owned(),
        }
    }

    /// Nothing is left to do for this phone.
    #[must_use]
    pub fn settled(&self) -> bool {
        !matches!(self, Self::Later { .. })
    }

    /// A permanent refusal for this event, if any.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        match self {
            Self::Refused(why) => Some(why),
            Self::UnsupportedKind => {
                Some("Phone notification service does not support this alert kind (422)")
            }
            _ => None,
        }
    }

    /// Why this send failed, whether permanently or for now.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        match self {
            Self::Later { why, .. } => Some(why),
            _ => self.refusal(),
        }
    }

    fn of(answer: Result<Answer, Unreachable>) -> Self {
        match answer {
            Ok(Answer {
                status: 200 | 202, ..
            }) => Self::Delivered,
            Ok(Answer { status: 410, .. }) => Self::Retired,
            Ok(Answer {
                status: 422,
                said: Some(kind),
                ..
            }) if kind == "unsupported_kind" => Self::UnsupportedKind,
            Ok(Answer {
                status: status @ (408 | 429 | 500..),
                retry_after,
                ..
            }) => Self::Later {
                retry_after,
                why: format!("Phone notification service refused delivery ({status})"),
            },
            Ok(Answer { status, .. }) => Self::Refused(format!(
                "Phone notification service refused delivery ({status})"
            )),
            Err(Unreachable) => Self::Later {
                retry_after: None,
                why: "Could not reach the phone notification service".to_string(),
            },
        }
    }
}

/// The push service a hub sends to, and the client that reaches it.
pub struct PushService {
    address: Address,
    http: Arc<dyn PushHttp>,
    /// The phones whose registration is being asked about again, by device
    /// id ([`Self::ask_once`]).
    asking: Mutex<HashMap<String, Asking>>,
}

/// One request under way, and what came of it.
type Asking = Arc<OnceLock<Result<(), String>>>;

impl PushService {
    /// The service of a hub in the Dure home `home`: the official one,
    /// unless the home names another ([`OVERRIDE_FILE`]). In a debug build,
    /// the file [`RECORD_ENV`] names takes each request instead.
    #[must_use]
    pub fn of_dure_home(home: impl Into<PathBuf>) -> Self {
        if cfg!(debug_assertions)
            && let Some(path) = std::env::var_os(RECORD_ENV)
        {
            return Self::reached_through(
                Some(RECORDED_SERVICE.to_owned()),
                Arc::new(Recorded { path: path.into() }),
            );
        }
        Self::at(
            Address::Home(home.into()),
            Arc::new(https::HttpsPush::default()),
        )
    }

    /// The service at the base URL `base`, over HTTPS, or none at all: a
    /// test's.
    #[must_use]
    pub fn new(base: Option<String>) -> Self {
        Self::reached_through(base, Arc::new(https::HttpsPush::default()))
    }

    /// The service at the base URL `base`, or none, through a given client.
    pub fn reached_through(base: Option<String>, http: Arc<dyn PushHttp>) -> Self {
        Self::at(Address::Given(base), http)
    }

    fn at(address: Address, http: Arc<dyn PushHttp>) -> Self {
        Self {
            address,
            http,
            asking: Mutex::default(),
        }
    }

    /// Run `ask` for the phone `device_id` unless that is under way. Then
    /// wait for it and take what came of it: a burst of refused alerts asks
    /// once.
    fn ask_once(
        &self,
        device_id: &str,
        ask: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let asking = || self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        let flight = Arc::clone(asking().entry(device_id.to_owned()).or_default());
        let came = flight.get_or_init(ask).clone();
        let mut asking = asking();
        if asking
            .get(device_id)
            .is_some_and(|now| Arc::ptr_eq(now, &flight))
        {
            asking.remove(device_id);
        }
        came
    }

    /// Whether there is a service to send to now: the official one, or one
    /// the Dure home names and that can be used. Read again at each call.
    #[must_use]
    pub fn configured(&self) -> bool {
        self.address.resolve().is_ok()
    }

    /// The origin of the service alerts go to now. None when there is no
    /// service to use.
    #[must_use]
    pub fn origin(&self) -> Option<String> {
        self.address.resolve().ok().map(|service| service.origin())
    }

    /// The service alerts go to now, as Settings names it. None for a
    /// service given outright, which no Dure home speaks for.
    #[must_use]
    pub fn in_use(&self) -> Option<ServiceInUse> {
        self.address.in_use()
    }

    /// Sign one request and post it to the service in use now: v2 with the
    /// phone's `grant`, v1 without. The URL and the audience come from the
    /// one service this reads.
    fn post(
        &self,
        certificate: &identity::HubCertificate,
        route: Route,
        subscription: &PushSubscription,
        event: Option<&PushEvent>,
        grant: Option<&PushGrant>,
    ) -> Result<Posted, String> {
        let service = self.address.resolve()?;
        self.post_to(service, certificate, route, subscription, event, grant)
    }

    /// Post the alert `event` to `service`, and say what the service made of
    /// it. A service from before a notice could go without an agent forbids
    /// such a message, and its bare 403 says nothing of the phone. So that
    /// message goes once more without the notice, as the service's own
    /// sentence, and only the answer to that one tells whether the service
    /// still takes the phone (#1297).
    fn post_alert(
        &self,
        service: Resolved,
        certificate: &identity::HubCertificate,
        subscription: &PushSubscription,
        event: &PushEvent,
        grant: Option<&PushGrant>,
    ) -> Result<Result<Answer, Unreachable>, String> {
        let post = |service, event| {
            self.post_to(
                service,
                certificate,
                Route::Send,
                subscription,
                Some(event),
                grant,
            )
        };
        let posted = post(service, event)?;
        match (&posted.answer, event.without_agentless_notice()) {
            (Ok(Answer { status: 403, .. }), Some(plain)) => {
                // Told to the log, so that a person who runs their own
                // service can see why phones show only the sentence.
                let why = "the push service takes no notice without an agent";
                super::trouble::report(HubTrouble::NoticeSentPlain, None, &why);
                Ok(post(posted.service, &plain)?.answer)
            }
            _ => Ok(posted.answer),
        }
    }

    /// As [`Self::post`], to `service`: a request that follows another one
    /// goes to the same service, whatever the Dure home names meanwhile.
    fn post_to(
        &self,
        service: Resolved,
        certificate: &identity::HubCertificate,
        route: Route,
        subscription: &PushSubscription,
        event: Option<&PushEvent>,
        grant: Option<&PushGrant>,
    ) -> Result<Posted, String> {
        let api = if grant.is_some() { Api::V2 } else { Api::V1 };
        let v2 = grant.map(|grant| V2 {
            audience: service.audience(),
            grant,
        });
        let request = sign_request(certificate, subscription, event, now_secs()?, v2)?;
        let answer = self.http.post(&service.url(api, route), &request);
        Ok(Posted { answer, service })
    }
}

/// What one request to the service came to, and the service it went to.
struct Posted {
    answer: Result<Answer, Unreachable>,
    service: Resolved,
}

fn now_secs() -> Result<u64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Could not read the notification clock")?
        .as_secs())
}

/// Send one agent's alert to every paired phone whose alerts accept its
/// kind, but those in `told_by_host`, by device id, which have it from the
/// agent's own Host (#2247). It is signed by this hub's certificate, and a
/// subscription the push service says will never deliver again is retired.
/// Fails when one phone was not sent it.
pub async fn send_agent_notification(
    registry: Arc<DeviceRegistry>,
    push: Arc<PushService>,
    event: PushEvent,
    provider: Option<&str>,
    told_by_host: &[String],
) -> Result<(), String> {
    let only = registry
        .load()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|device| device.device_id)
        .filter(|id| !told_by_host.contains(id))
        .collect();
    deliver_alert(registry, push, event, provider, Some(only))
        .await?
        .into_iter()
        .find_map(|(_, delivery)| delivery.failure().map(str::to_owned))
        .map_or(Ok(()), Err)
}

/// Send one agent's alert to the paired phones whose alerts accept its kind,
/// only to those named in `only` when it is given, and say what became of it
/// for each phone it was sent to, by device id.
///
/// A phone revoked, or whose subscription changed, before its turn is
/// skipped. A subscription the service retires is removed.
pub async fn deliver_alert(
    registry: Arc<DeviceRegistry>,
    push: Arc<PushService>,
    mut event: PushEvent,
    provider: Option<&str>,
    only: Option<HashSet<String>>,
) -> Result<Vec<(String, Delivery)>, String> {
    if event.event_id.is_empty() || event.event_id.len() > 512 {
        return Err("Invalid notification event identity".into());
    }
    event.offer_only_answerable(provider);
    let recipients: Vec<_> = registry
        .load()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|device| {
            device.push.as_ref().is_some_and(|s| s.accepts(event.kind))
                && only
                    .as_ref()
                    .is_none_or(|only| only.contains(&device.device_id))
        })
        .collect();
    if recipients.is_empty() {
        return Ok(Vec::new());
    }
    // Distinct simultaneous episodes wait for transport capacity; capacity
    // never acts as a time throttle that silently drops their event IDs.
    let slot = SEND_SLOTS
        .acquire()
        .await
        .map_err(|_| "Phone notification delivery stopped")?;
    tokio::task::spawn_blocking(move || {
        // Held by the send itself, which goes on if its caller stops waiting.
        let _slot = slot;
        deliver(&registry, &push, &event, recipients)
    })
    .await
    .map_err(|_| "Phone notification delivery stopped")?
}

fn deliver(
    registry: &DeviceRegistry,
    push: &PushService,
    event: &PushEvent,
    recipients: Vec<identity::DeviceToken>,
) -> Result<Vec<(String, Delivery)>, String> {
    // No service to use, as when the file that names one is broken: nothing
    // reaches a phone, and nothing falls back to another.
    if let Err(why) = push.address.resolve() {
        return Ok(recipients
            .into_iter()
            .map(|device| (device.device_id, Delivery::Refused(why.to_owned())))
            .collect());
    }
    // A phone to send to was paired with this identity: one that is missing
    // now is reported, never replaced by a new one no phone pins.
    let certificate =
        identity::load_certificate(registry.root()).map_err(|error| error.to_string())?;
    let mut outcome = Vec::new();
    for device in recipients {
        let Some(subscription) = device.push.clone().filter(|s| s.accepts(event.kind)) else {
            continue;
        };
        // Over the API the phone registered with: a phone that spoke V2 is
        // never sent to over v1, which it could not take back.
        let delivery = match &device.push_api {
            None | Some(PushApi::V1Fallback { .. }) => {
                deliver_v1(registry, push, &certificate, event, &device, &subscription)?
            }
            Some(PushApi::V2 {
                grant: Some(grant),
                registered: true,
            }) => deliver_v2(
                registry,
                push,
                &certificate,
                event,
                &device.device_id,
                &subscription,
                grant,
            )?,
            // Until the phone's own sync registers it again.
            Some(_) => Some(Delivery::not_taken()),
        };
        if let Some(delivery) = delivery {
            outcome.push((device.device_id, delivery));
        }
    }
    Ok(outcome)
}

/// One alert to a phone registered over v1. None when the phone replaced
/// its subscription, or was revoked, while the alert waited.
fn deliver_v1(
    registry: &DeviceRegistry,
    push: &PushService,
    certificate: &identity::HubCertificate,
    event: &PushEvent,
    device: &identity::DeviceToken,
    subscription: &PushSubscription,
) -> Result<Option<Delivery>, String> {
    let registered = device.registered;
    // A queued send cannot outlive revocation or a newer preference/token.
    let current = || -> Result<Option<identity::DeviceToken>, String> {
        let devices = registry.load().map_err(|error| error.to_string())?;
        Ok(devices.into_iter().find(|now| {
            now.device_id == device.device_id && now.push.as_ref() == Some(subscription)
        }))
    };
    let Some(now) = current()? else {
        return Ok(None);
    };
    // Another alert learned, while this one waited, that the service takes
    // the phone no more; or the phone spoke V2 meanwhile, and is never sent
    // to over v1.
    if (registered && !now.registered) || !now.asked_by_computer() {
        return Ok(Some(Delivery::not_taken()));
    }
    // A phone registered over v1 instead of v2 is sent to only by the custom
    // service that took it. Another one has not: its own V2 sync registers it
    // there.
    let service = push.address.resolve()?;
    if !now.v1_reaches(&service.origin()) {
        registry
            .note_registration(&device.device_id, subscription, false)
            .map_err(|error| error.to_string())?;
        return Ok(Some(Delivery::not_taken()));
    }
    let answer = push.post_alert(service, certificate, subscription, event, None)?;
    // It may no longer take this computer, or not this one alert: a bare 403
    // does not say. Refused as a whole, the phone is sent nothing more until
    // the service takes it again.
    if registered && matches!(answer, Ok(Answer { status: 403, .. })) {
        push.ask_once(&device.device_id, || {
            // The one before may have learned it.
            let taken = current()?.is_some_and(|now| now.registered);
            if taken
                && let Registration::Refused(_) =
                    ask_v1(registry, Some(push), device, subscription)?
            {
                registry
                    .note_refusal(&device.device_id, subscription)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        })?;
    }
    let delivery = Delivery::of(answer);
    if delivery == Delivery::Retired {
        registry
            .retire_push(&device.device_id, subscription)
            .map_err(|error| error.to_string())?;
    }
    Ok(Some(delivery))
}

/// One alert to a phone registered over v2 with `grant`. None when the
/// phone replaced its subscription, or was revoked, while the alert waited.
///
/// A refusal is not asked about again: that would register the phone
/// anew, and only its own sync does that (`registration.rs`).
fn deliver_v2(
    registry: &DeviceRegistry,
    push: &PushService,
    certificate: &identity::HubCertificate,
    event: &PushEvent,
    device_id: &str,
    subscription: &PushSubscription,
    grant: &PushGrant,
) -> Result<Option<Delivery>, String> {
    // A queued send cannot outlive revocation, or a newer subscription or
    // grant, or the service taking the phone no more.
    let devices = registry.load().map_err(|error| error.to_string())?;
    let Some(current) = devices
        .iter()
        .find(|now| now.device_id == device_id && now.push.as_ref() == Some(subscription))
    else {
        return Ok(None);
    };
    if current.alert_route() != Some((subscription, AlertRoute::V2(grant))) {
        return Ok(Some(Delivery::not_taken()));
    }
    let now = now_secs()?;
    if record::expires_at(grant).is_some_and(|end| end <= now) {
        return Ok(Some(Delivery::Refused(
            "This phone's alert grant has ended. It renews when Dure opens on the phone".into(),
        )));
    }
    let service = push.address.resolve()?;
    let answer = push.post_alert(service, certificate, subscription, event, Some(grant))?;
    // The service no longer takes this grant from this computer, or serves
    // no v2: the phone is sent nothing more until it registers again.
    let lost = matches!(
        answer,
        Ok(Answer {
            status: 403 | 404,
            ..
        })
    );
    let delivery = match answer {
        Ok(Answer { status: 404, .. }) => {
            Delivery::Refused("The push service does not serve v2".into())
        }
        answer => Delivery::of(answer),
    };
    if lost {
        registry
            .note_v2_registration(device_id, subscription, grant, false)
            .map_err(|error| error.to_string())?;
    }
    if delivery == Delivery::Retired {
        registry
            .retire_push(device_id, subscription)
            .map_err(|error| error.to_string())?;
    }
    Ok(Some(delivery))
}

/// What became of one silent background reconcile wake (#5689).
///
/// Separate from [`Delivery`]: a wake is not an alert, stays out of `told`, is
/// never reported as an unsent alert, and carries no retry loop of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeOutcome {
    /// The push service accepted (or deduplicated) the wake.
    Sent,
    /// Nothing was sent: phone has no active v2 grant, is revoked/expired, or
    /// no push service is configured.
    Skipped,
    /// The service said this push token is permanently unregistered (410), and
    /// it was retired.
    Retired,
    /// An older push service does not serve `reconcile` (422 `unsupported_kind`).
    /// The phone's registration stays intact for ordinary alerts.
    UnsupportedKind,
    /// The push service rate-limited the wake (429), optionally naming how
    /// long to wait before the next wake.
    RateLimited(Option<Duration>),
    /// Refused or unreachable (403/404 clears v2 registration; 5xx/unreachable
    /// leaves it intact).
    Refused,
}

/// Send one silent v2 background wake to `device_id` asking the phone to check
/// which alerts from this computer still stand (#5689).
///
/// Bypasses `PushSubscription::accepts` because a phone with `Approvals` only
/// still needs settled approval alerts cleared. Never falls back to v1.
pub async fn send_reconcile_wake(
    registry: Arc<DeviceRegistry>,
    push: Arc<PushService>,
    device_id: String,
    event_id: String,
) -> WakeOutcome {
    if event_id.is_empty() || event_id.len() > 512 || !push.configured() {
        return WakeOutcome::Skipped;
    }
    let Ok(wake_slot) = WAKE_SLOTS.acquire().await else {
        return WakeOutcome::Skipped;
    };
    let Ok(slot) = SEND_SLOTS.acquire().await else {
        return WakeOutcome::Skipped;
    };
    tokio::task::spawn_blocking(move || {
        let (_wake_slot, _slot) = (wake_slot, slot);
        deliver_reconcile_v2(&registry, &push, &device_id, &event_id)
    })
    .await
    .unwrap_or(WakeOutcome::Refused)
}

fn deliver_reconcile_v2(
    registry: &DeviceRegistry,
    push: &PushService,
    device_id: &str,
    event_id: &str,
) -> WakeOutcome {
    let Ok(service) = push.address.resolve() else {
        return WakeOutcome::Skipped;
    };
    let Ok(devices) = registry.load() else {
        return WakeOutcome::Refused;
    };
    let Some(device) = devices.iter().find(|now| now.device_id == device_id) else {
        return WakeOutcome::Skipped;
    };
    let Some((subscription, AlertRoute::V2(grant))) = device.alert_route() else {
        return WakeOutcome::Skipped;
    };
    let Ok(now) = now_secs() else {
        return WakeOutcome::Refused;
    };
    if record::expires_at(grant).is_some_and(|end| end <= now) {
        return WakeOutcome::Skipped;
    }
    let Ok(certificate) = identity::load_certificate(registry.root()) else {
        return WakeOutcome::Refused;
    };
    let v2 = V2 {
        audience: service.audience(),
        grant,
    };
    let Ok(request) = sign_reconcile(&certificate, subscription, event_id, now, v2) else {
        return WakeOutcome::Refused;
    };
    let answer = push.http.post(&service.url(Api::V2, Route::Send), &request);
    match answer {
        Ok(Answer {
            status: 200 | 202, ..
        }) => WakeOutcome::Sent,
        Ok(Answer { status: 410, .. }) => {
            let _ = registry.retire_push(device_id, subscription);
            WakeOutcome::Retired
        }
        Ok(Answer {
            status: 422,
            said: Some(kind),
            ..
        }) if kind == "unsupported_kind" => WakeOutcome::UnsupportedKind,
        Ok(Answer {
            status: 429,
            retry_after,
            ..
        }) => WakeOutcome::RateLimited(retry_after),
        Ok(Answer {
            status: 403 | 404, ..
        }) => {
            let _ = registry.note_v2_registration(device_id, subscription, grant, false);
            WakeOutcome::Refused
        }
        Ok(_) | Err(Unreachable) => WakeOutcome::Refused,
    }
}

/// Signed requests appended to a file, one JSON line each, with the path
/// they were posted to ([`RECORD_ENV`]).
struct Recorded {
    path: std::path::PathBuf,
}

impl Recorded {
    /// The file, this user's alone: each line holds a phone's push token and a
    /// request the service would take. A link, or a file others can open, is
    /// refused.
    fn open(&self) -> std::io::Result<std::fs::File> {
        use dure_private_files::{Entry, create_private_file, open_without_following};
        match create_private_file(&self.path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let file = open_without_following(&self.path, std::fs::OpenOptions::new().append(true))?;
        let found = Entry::of(&file)?;
        if !found.metadata().is_file() || !found.owner_only() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(file)
    }
}

impl PushHttp for Recorded {
    fn post(&self, url: &Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        use std::io::Write as _;
        let mut line = serde_json::json!({ "path": url.path(), "request": request }).to_string();
        line.push('\n');
        self.open()
            .and_then(|mut file| file.write_all(line.as_bytes()))
            .map_err(|_| Unreachable)?;
        Ok(Answer::from(200))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use dure_hub_protocol::push::PushSubscriptionResult;
    use dure_hub_protocol::push::{ApnsEnvironment, PushLanguage, PushPreference};
    use std::{
        io::Write as _,
        process::{Command, Stdio},
        time::Duration,
    };

    pub(super) fn subscription(token: &str) -> PushSubscription {
        PushSubscription {
            token: token.to_string().try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference: PushPreference::All,
            language: PushLanguage::Ko,
        }
    }

    #[test]
    fn native_hub_signature_reaches_apns_without_a_mobile_attachment() {
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let subscription = subscription(&"ab".repeat(32));
        let event = PushEvent {
            kind: PushKind::Approval,
            event_id: "host:session:approval:1".into(),
            session_id: Some("managed_0123456789abcdef".to_string().try_into().unwrap()),
            chat_approval: None,
            approval: Some(PushApproval {
                attention_id: "attention-3".to_string().try_into().unwrap(),
                terminal_epoch: "7".to_string().try_into().unwrap(),
            }),
            reply: None,
            notice: None,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let requests = [
            sign_request(&certificate, &subscription, None, now, None).unwrap(),
            sign_request(&certificate, &subscription, Some(&event), now, None).unwrap(),
        ];
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../mobile/push-service/verify-native.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&requests).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("APNs alert: passed"));
    }

    /// The real service takes a v2 request this hub signs with a phone's
    /// grant: it registers the bound key and sends the alert to APNs, with
    /// no allowlist. A grant naming another computer, and a request signed
    /// for another service, are refused.
    #[test]
    fn native_v2_grant_reaches_apns() {
        use dure_hub_protocol::push::PUSH_GRANT_LIFETIME_SECS;
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let wish = subscription(&"ab".repeat(32));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let key = test_grant::TestPhoneKey::default();
        let grant = key.grant(
            &certificate.fingerprint(),
            &wish,
            1,
            now,
            now + PUSH_GRANT_LIFETIME_SECS,
        );
        let elsewhere = key.grant(
            "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            &wish,
            1,
            now,
            now + PUSH_GRANT_LIFETIME_SECS,
        );
        let event = PushEvent::new(
            PushKind::Approval,
            "host:session:approval:1".into(),
            Some("managed_0123456789abcdef".to_string().try_into().unwrap()),
            Some(crate::alerts::Approval::Terminal(PushApproval {
                attention_id: "attention-3".to_string().try_into().unwrap(),
                terminal_epoch: "7".to_string().try_into().unwrap(),
            })),
            None,
            None,
        );
        let v2 = |audience, grant| Some(V2 { audience, grant });
        let audience = "https://push.invalid/";
        let sign = |event: Option<&PushEvent>, v2| {
            serde_json::to_value(sign_request(&certificate, &wish, event, now, v2).unwrap())
                .unwrap()
        };
        let reconcile = serde_json::to_value(
            sign_reconcile(
                &certificate,
                &wish,
                "reconcile.native0123456789abcdef",
                now,
                V2 {
                    audience,
                    grant: &grant,
                },
            )
            .unwrap(),
        )
        .unwrap();
        let input = serde_json::json!({ "v2": {
            "register": sign(None, v2(audience, &grant)),
            "send": sign(Some(&event), v2(audience, &grant)),
            "reconcile": reconcile,
            "elsewhere": sign(None, v2(audience, &elsewhere)),
            "wrongAudience": sign(None, v2("https://push.elsewhere.invalid/", &grant)),
        }});
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../mobile/push-service/verify-native.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&input).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("v2 grant -> gateway"));
    }

    /// In place of the service, each signed request is one line of the file,
    /// with the path it was posted to, answered as taken (`RECORD_ENV`).
    #[test]
    fn a_recording_service_appends_each_signed_request_as_taken() {
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let request =
            sign_request(&certificate, &subscription(&"ab".repeat(32)), None, 1, None).unwrap();
        let path = root.path().join("pushes.jsonl");
        let recorded = Arc::new(Recorded { path: path.clone() });
        let service = PushService::reached_through(Some(RECORDED_SERVICE.to_owned()), recorded);
        assert!(service.configured());
        let resolved = service.address.resolve().unwrap();
        for route in [Route::Register, Route::Send] {
            let url = resolved.url(Api::V1, route);
            assert_eq!(service.http.post(&url, &request), Ok(Answer::from(200)));
        }
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let line = |path: &str| {
            serde_json::json!({
                "path": path,
                "request": serde_json::to_value(&request).unwrap(),
            })
        };
        assert_eq!(lines, [line("/v1/register"), line("/v1/send")]);
    }

    /// What it records could be sent by whoever reads it: the file is this
    /// user's alone, and neither a link nor a file others can read takes it.
    #[cfg(unix)]
    #[test]
    fn a_recording_service_writes_only_to_a_file_of_this_user_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let request =
            sign_request(&certificate, &subscription(&"ab".repeat(32)), None, 1, None).unwrap();
        let send = Url::parse(RECORDED_SERVICE)
            .unwrap()
            .join("v1/send")
            .unwrap();
        let record = |name: &str| {
            let path = root.path().join(name);
            Recorded { path }.post(&send, &request)
        };
        let mode = |name: &str| {
            let found = std::fs::metadata(root.path().join(name)).unwrap();
            found.permissions().mode() & 0o777
        };
        assert_eq!(record("new"), Ok(Answer::from(200)));
        assert_eq!(mode("new"), 0o600);

        std::os::unix::fs::symlink(root.path().join("new"), root.path().join("link")).unwrap();
        let before = std::fs::read(root.path().join("new")).unwrap();
        assert_eq!(record("link"), Err(Unreachable));
        assert_eq!(std::fs::read(root.path().join("new")).unwrap(), before);

        std::fs::write(root.path().join("shared"), "").unwrap();
        let shared = std::fs::Permissions::from_mode(0o644);
        std::fs::set_permissions(root.path().join("shared"), shared).unwrap();
        assert_eq!(record("shared"), Err(Unreachable));
        assert_eq!(std::fs::read(root.path().join("shared")).unwrap(), b"");
    }

    #[test]
    fn the_signed_relay_event_names_the_agent_by_identifier_only() {
        let event = |session: &str| -> PushEvent {
            serde_json::from_value(serde_json::json!({
                "kind": "approval",
                "eventId": "hmux:pane-1:7:attention:3",
                "sessionId": session,
                "approval": { "attentionId": "attention-3", "terminalEpoch": "7" },
            }))
            .unwrap()
        };
        // A path or a title is no identifier: dropped, and the alert still goes.
        for unusable in ["/Users/me/project", "Fix the build", ""] {
            assert!(event(unusable).session_id.is_none());
        }
        let approval = |attention: &str| -> Option<PushApproval> {
            serde_json::from_value::<PushEvent>(serde_json::json!({
                "kind": "approval",
                "eventId": "e",
                "approval": { "attentionId": attention, "terminalEpoch": "7" },
            }))
            .unwrap()
            .approval
        };
        assert!(approval("attention 3").is_none());
        assert!(approval("attention-3").is_some());
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let signed = sign_request(
            &certificate,
            &subscription(&"ab".repeat(32)),
            Some(&event("managed_0123456789abcdef")),
            1,
            None,
        )
        .unwrap();
        let message: serde_json::Value =
            serde_json::from_slice(&STANDARD.decode(signed.message).unwrap()).unwrap();
        assert_eq!(
            message["event"],
            serde_json::json!({
                "kind": "approval",
                "eventId": "hmux:pane-1:7:attention:3",
                "sessionId": "managed_0123456789abcdef",
                "approval": { "attentionId": "attention-3", "terminalEpoch": "7" },
            })
        );
        let mut fields: Vec<_> = message.as_object().unwrap().keys().cloned().collect();
        fields.sort();
        assert_eq!(
            fields,
            ["event", "issuedAt", "operation", "subscription", "version"]
        );
    }

    #[test]
    fn an_alert_offers_a_reply_only_on_a_finished_turn_whose_prompts_this_desktop_serves() {
        let event = |kind: &str| -> PushEvent {
            serde_json::from_value(serde_json::json!({
                "kind": kind,
                "eventId": "hmux:pane-1:7:turn:4",
                "sessionId": "managed_1",
                "reply": { "terminalEpoch": "7" },
                "approval": { "attentionId": "attention-3", "terminalEpoch": "7" },
            }))
            .unwrap()
        };
        let offered = |kind: &str, provider: Option<&str>| {
            let mut event = event(kind);
            event.offer_only_answerable(provider);
            (event.reply.is_some(), event.approval.is_some())
        };
        assert_eq!(offered("done", Some("claude")), (true, false));
        assert_eq!(offered("done", Some("codex")), (true, false));
        assert_eq!(offered("done", Some("gemini")), (false, false));
        assert_eq!(offered("done", None), (false, false));
        assert_eq!(offered("input", Some("claude")), (false, false));
        assert_eq!(offered("approval", Some("claude")), (false, true));
        let signed: serde_json::Value = {
            let mut done = event("done");
            done.offer_only_answerable(Some("claude"));
            serde_json::to_value(&done).unwrap()
        };
        assert_eq!(
            signed,
            serde_json::json!({
                "kind": "done",
                "eventId": "hmux:pane-1:7:turn:4",
                "sessionId": "managed_1",
                "reply": { "terminalEpoch": "7" },
            })
        );
    }

    /// `phone_hub.alert` and the app's command read their event this way.
    #[test]
    fn a_message_read_from_outside_the_hub_is_refused() {
        let read = |kind: &str| {
            serde_json::from_value::<PushEvent>(serde_json::json!({
                "kind": kind,
                "eventId": "notify:n.1",
                "sessionId": "managed_1",
            }))
        };
        assert!(read("message").is_err());
        for kind in ["approval", "done", "input", "failure"] {
            assert!(read(kind).is_ok(), "{kind}");
        }
    }

    #[test]
    fn a_notice_is_named_only_beside_a_message() {
        let notice: PushId = "n.0123456789abcdef".to_string().try_into().unwrap();
        let signed = |kind: PushKind| {
            let mut event = PushEvent::new(
                kind,
                "notify:n.1".into(),
                Some("managed_1".to_string().try_into().unwrap()),
                None,
                None,
                Some(notice.clone()),
            );
            event.offer_only_answerable(Some("claude"));
            serde_json::to_value(&event).unwrap()
        };
        assert_eq!(
            signed(PushKind::Message),
            serde_json::json!({
                "kind": "message",
                "eventId": "notify:n.1",
                "sessionId": "managed_1",
                "notice": "n.0123456789abcdef",
            })
        );
        for kind in [
            PushKind::Approval,
            PushKind::Done,
            PushKind::Input,
            PushKind::Failure,
        ] {
            assert!(signed(kind).get("notice").is_none(), "{kind:?}");
        }
        // A command's message names its notice without an agent (#1297),
        // and is the plain message for a service that forbids that.
        let mut without_agent = PushEvent::new(
            PushKind::Message,
            "notify:n.1".into(),
            None,
            None,
            None,
            Some(notice.clone()),
        );
        without_agent.offer_only_answerable(None);
        assert_eq!(
            serde_json::to_value(&without_agent).unwrap(),
            serde_json::json!({
                "kind": "message",
                "eventId": "notify:n.1",
                "notice": "n.0123456789abcdef",
            })
        );
        let plain = without_agent.without_agentless_notice().unwrap();
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::json!({ "kind": "message", "eventId": "notify:n.1" })
        );
        // No other event has a plainer shape to fall back to.
        assert!(plain.without_agentless_notice().is_none());
        let with_agent = PushEvent::new(
            PushKind::Message,
            "notify:n.1".into(),
            Some("managed_1".to_string().try_into().unwrap()),
            None,
            None,
            Some(notice),
        );
        assert!(with_agent.without_agentless_notice().is_none());
    }

    #[test]
    fn push_consent_is_replaced_and_revocation_cannot_be_undone_by_an_old_connection() {
        let root = tempfile::tempdir().unwrap();
        let registry = super::super::devices::DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        let old = subscription("aaaa");
        let current = subscription("bbbb");
        registry.set_push(&phone.token, Some(old.clone())).unwrap();
        registry
            .set_push(&phone.token, Some(current.clone()))
            .unwrap();
        registry.retire_push(&phone.device_id, &old).unwrap();
        assert_eq!(registry.load().unwrap()[0].push, Some(current));
        registry.set_push(&phone.token, None).unwrap();
        assert!(registry.load().unwrap()[0].push.is_none());
        registry.revoke(&phone.device_id).unwrap();
        assert!(registry.set_push(&phone.token, Some(old)).is_err());
        assert!(registry.load().unwrap().is_empty());
    }

    #[test]
    fn delivery_failure_cannot_retain_an_older_more_permissive_preference() {
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry.register("Phone".into()).unwrap();
        registry
            .set_push(&phone.token, Some(subscription("aaaa")))
            .unwrap();
        let mut current = subscription("bbbb");
        current.preference = PushPreference::Approvals;
        let offline = service(None, None);
        assert!(matches!(
            answer_subscription(&registry, Some(&offline), &phone, Some(current.clone())),
            PushSubscriptionResult::Refused { .. }
        ));
        assert_eq!(registry.load().unwrap()[0].push, Some(current.clone()));

        /// Revokes the phone while it is asked about, then takes it.
        struct Revoking {
            registry: Arc<DeviceRegistry>,
            device_id: String,
        }
        impl PushHttp for Revoking {
            fn post(&self, _: &Url, _: &SignedRequest) -> Result<Answer, Unreachable> {
                self.registry.revoke(&self.device_id).unwrap();
                Ok(Answer::from(200))
            }
        }
        let revoking = PushService::reached_through(
            Some("https://push.invalid/".into()),
            Arc::new(Revoking {
                registry: Arc::clone(&registry),
                device_id: phone.device_id.clone(),
            }),
        );
        answer_subscription(&registry, Some(&revoking), &phone, Some(current));
        assert!(registry.load().unwrap().is_empty());
    }

    /// Answers a registration and an alert with a status each, or nothing.
    struct Answering {
        register: Option<u16>,
        send: Option<u16>,
        registrations: std::sync::atomic::AtomicUsize,
    }

    impl PushHttp for Answering {
        fn post(&self, url: &Url, _: &SignedRequest) -> Result<Answer, Unreachable> {
            let status = match url.path() {
                "/v1/register" => {
                    self.registrations
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    self.register
                }
                _ => self.send,
            };
            status.map(Answer::from).ok_or(Unreachable)
        }
    }

    fn answering(register: Option<u16>, send: Option<u16>) -> (Arc<Answering>, PushService) {
        let answers = Arc::new(Answering {
            register,
            send,
            registrations: std::sync::atomic::AtomicUsize::new(0),
        });
        let endpoint = Some("https://push.invalid/".into());
        let service = PushService::reached_through(endpoint, answers.clone());
        (answers, service)
    }

    fn service(register: Option<u16>, send: Option<u16>) -> PushService {
        answering(register, send).1
    }

    /// The service took a phone only with a 200 about the subscription the
    /// phone has now. Nothing else counts, and the subscription is kept.
    #[test]
    fn a_phone_is_registered_only_by_the_service_taking_its_current_subscription() {
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        let wish = subscription("aaaa");
        let answer = |status, wish: &PushSubscription| {
            let service = service(status, None);
            let result = answer_subscription(&registry, Some(&service), &phone, Some(wish.clone()));
            let stored = registry.load().unwrap().remove(0);
            assert_eq!(stored.push.as_ref(), Some(wish));
            assert_eq!(stored.alerted().is_some(), stored.registered);
            (result == PushSubscriptionResult::Saved, stored.registered)
        };
        assert_eq!(answer(Some(200), &wish), (true, true));
        // The phone sends the same one again each time it comes to the front:
        // no answer to that changes nothing, and a refusal does.
        for silent in [Some(503), None] {
            assert_eq!(answer(silent, &wish), (false, true), "{silent:?}");
        }
        for refused in [Some(403), Some(422)] {
            assert_eq!(answer(Some(200), &wish), (true, true));
            assert_eq!(answer(refused, &wish), (false, false), "{refused:?}");
            assert_eq!(answer(None, &wish), (false, false));
        }
        assert_eq!(answer(Some(200), &wish), (true, true));
        let mut approvals = wish.clone();
        approvals.preference = PushPreference::Approvals;
        assert_eq!(answer(None, &approvals), (false, false));
        assert_eq!(answer(Some(200), &wish), (true, true));

        // An answer about an older subscription says nothing of this one.
        let newer = subscription("bbbb");
        registry
            .set_push(&phone.token, Some(newer.clone()))
            .unwrap();
        registry
            .note_registration(&phone.device_id, &wish, true)
            .unwrap();
        assert!(!registry.load().unwrap()[0].registered);
        registry
            .note_registration(&phone.device_id, &newer, true)
            .unwrap();
        registry.set_push(&phone.token, None).unwrap();
        assert!(!registry.load().unwrap()[0].registered);
    }

    #[test]
    fn only_a_refusal_that_lasts_is_one() {
        let said = |status| Registration::of(Ok(Answer::from(status)));
        assert_eq!(said(200), Registration::Taken);
        for status in [400, 401, 403, 404, 410, 422] {
            assert!(matches!(said(status), Registration::Refused(_)), "{status}");
        }
        for status in [408, 429, 500, 502, 503] {
            assert!(
                matches!(said(status), Registration::Unanswered(_)),
                "{status}"
            );
        }
        assert!(matches!(
            Registration::of(Err(Unreachable)),
            Registration::Unanswered(_)
        ));
    }

    /// A 403 to an alert has the service asked whether it still takes the
    /// phone, and only a refusal of that ends the registration.
    #[tokio::test]
    async fn an_alert_the_service_forbids_has_the_registration_asked_again() {
        for (send, register, registered) in [
            (403, Some(403), false),
            (403, Some(200), true),
            (403, Some(503), true),
            (403, None, true),
            (422, Some(403), true),
            (503, Some(403), true),
        ] {
            let root = tempfile::tempdir().unwrap();
            identity::load_or_create_certificate(root.path()).unwrap();
            let registry = Arc::new(DeviceRegistry::new(root.path()));
            let phone = registry.register("Phone".into()).unwrap();
            let taken = service(Some(200), None);
            let wish = Some(subscription("aaaa"));
            answer_subscription(&registry, Some(&taken), &phone, wish.clone());
            let event = serde_json::from_value(serde_json::json!({
                "kind": "done",
                "eventId": "hmux:pane-1:7:turn:1",
            }))
            .unwrap();
            let service = Arc::new(service(register, Some(send)));
            deliver_alert(Arc::clone(&registry), service, event, None, None)
                .await
                .unwrap();
            let stored = registry.load().unwrap().remove(0);
            assert_eq!(
                (stored.registered, stored.push),
                (registered, wish),
                "{send}, {register:?}"
            );
        }
    }

    /// A service that says `named` to a message that names a notice and no
    /// agent, and `plain` to any other alert: None is no answer at all. One
    /// from before such a message could go forbids it (#1297). It keeps the
    /// path and the event of each request.
    struct BeforeAgentlessNotices {
        named: Option<u16>,
        plain: Option<u16>,
        sent: Mutex<Vec<(String, serde_json::Value)>>,
    }

    impl BeforeAgentlessNotices {
        fn answering(plain: u16) -> Arc<Self> {
            Self::saying(Some(403), Some(plain))
        }

        fn saying(named: Option<u16>, plain: Option<u16>) -> Arc<Self> {
            Arc::new(Self {
                named,
                plain,
                sent: Mutex::default(),
            })
        }

        fn take(&self) -> Vec<(String, serde_json::Value)> {
            std::mem::take(&mut self.sent.lock().unwrap())
        }
    }

    impl PushHttp for BeforeAgentlessNotices {
        fn post(&self, url: &Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
            let message = STANDARD.decode(&request.message).unwrap();
            let message: serde_json::Value = serde_json::from_slice(&message).unwrap();
            let event = message["event"].clone();
            let path = url.path().to_owned();
            let status = match path.as_str() {
                "/v1/register" | "/v2/register" => Some(200),
                _ if event.get("notice").is_some() && event.get("sessionId").is_none() => {
                    self.named
                }
                _ => self.plain,
            };
            self.sent.lock().unwrap().push((path, event));
            let status = status.ok_or(Unreachable)?;
            Ok(Answer::saying(
                status,
                if status == 200 {
                    "registered"
                } else {
                    "refused"
                },
            ))
        }
    }

    /// A command's message that names its notice, as the hub sends one whose
    /// words it keeps.
    fn command_notice(id: &str) -> (PushEvent, [serde_json::Value; 2]) {
        let event = PushEvent::new(
            PushKind::Message,
            format!("notify:n.{id}"),
            None,
            None,
            None,
            Some(format!("n.{id}").try_into().unwrap()),
        );
        let plain = serde_json::json!({ "kind": "message", "eventId": format!("notify:n.{id}") });
        let mut named = plain.clone();
        named["notice"] = serde_json::json!(format!("n.{id}"));
        (event, [named, plain])
    }

    /// A phone the service `http` took over v1 or v2, with the hub's phones
    /// and its way to that service. The folder lives as long as the test.
    fn phone_registered_over(
        v2: bool,
        http: &Arc<BeforeAgentlessNotices>,
    ) -> (
        tempfile::TempDir,
        Arc<DeviceRegistry>,
        Arc<PushService>,
        PushSubscription,
    ) {
        use dure_hub_protocol::push::PushRegistration;
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("phone-hub");
        std::fs::create_dir(&root).unwrap();
        let hub = identity::load_or_create_certificate(&root)
            .unwrap()
            .fingerprint();
        let registry = Arc::new(DeviceRegistry::new(&root));
        let phone = registry.register("Phone".into()).unwrap();
        let wish = subscription("aaaa");
        let push = if v2 {
            let address = Address::Home(home.path().to_path_buf());
            let push = Arc::new(PushService::at(address, http.clone()));
            let grant = test_grant::TestPhoneKey::default().grant(&hub, &wish, 1, 1, u64::MAX / 2);
            let registration = PushRegistration {
                subscription: wish.clone(),
                grant,
            };
            answer_registration(&registry, Some(&push), &phone, Some(registration));
            push
        } else {
            let endpoint = Some("https://push.invalid/".into());
            let push = Arc::new(PushService::reached_through(endpoint, http.clone()));
            answer_subscription(&registry, Some(&push), &phone, Some(wish.clone()));
            push
        };
        assert_eq!(http.take().len(), 1, "registered once");
        (home, registry, push, wish)
    }

    #[test]
    fn invalid_chat_approval_leaves_an_ordinary_event() {
        let plain = serde_json::json!({"kind":"approval","eventId":"e1","sessionId":"agent"});
        let mut named = plain.clone();
        named["chatApproval"] =
            serde_json::json!({"interactionSessionId":"chat-1","requestId":"/tmp"});
        let event: PushEvent = serde_json::from_value(named).unwrap();
        assert_eq!(serde_json::to_value(event).unwrap(), plain);
    }

    /// Only a 403 for a message that names a notice and no agent is sent
    /// once more. Any other first answer is read as ever. When the second
    /// send gets no clear answer the alert waits, and the phone keeps its
    /// alerts, over v1 and over v2 (#1297).
    #[tokio::test]
    async fn only_a_forbidden_notice_without_an_agent_is_sent_once_more() {
        for v2 in [false, true] {
            let send = if v2 { "/v2/send" } else { "/v1/send" };
            for (named, plain, sends, later) in [
                (Some(404), Some(202), 1, false),
                (Some(429), Some(202), 1, true),
                (None, Some(202), 1, true),
                (Some(403), Some(503), 2, true),
                (Some(403), None, 2, true),
            ] {
                let said = format!("v2 {v2}: {named:?} then {plain:?}");
                let service = BeforeAgentlessNotices::saying(named, plain);
                let (_home, registry, push, _) = phone_registered_over(v2, &service);
                let (event, _) = command_notice("1");
                let result = deliver_alert(Arc::clone(&registry), push, event, None, None)
                    .await
                    .unwrap();
                assert_eq!(
                    matches!(result[..], [(_, Delivery::Later { .. })]),
                    later,
                    "{said}: {result:?}"
                );
                assert_eq!(
                    matches!(result[..], [(_, Delivery::Refused(_))]),
                    !later,
                    "{said}: {result:?}"
                );
                // Nothing was sent again, and the service was not asked
                // about the phone.
                let sent = service.take();
                assert_eq!(sent.len(), sends, "{said}: {sent:?}");
                assert!(
                    sent.iter().all(|(path, _)| path == send),
                    "{said}: {sent:?}"
                );
                // An alert that waits has cost the phone nothing. A 404 is
                // read as ever: over v2 the service serves the phone no more.
                let stored = registry.load().unwrap().remove(0);
                assert_eq!(stored.alert_route().is_some(), later || !v2, "{said}");
            }
        }
    }

    /// The resend is told to the log, with no id and no words, and only the
    /// resend: an alert that goes as it is tells nothing (#1297).
    #[test]
    fn a_message_that_went_without_its_notice_is_reported() {
        let old = BeforeAgentlessNotices::answering(202);
        let root = tempfile::tempdir().unwrap();
        let certificate = identity::load_or_create_certificate(root.path()).unwrap();
        let endpoint = Some("https://push.invalid/".into());
        let push = PushService::reached_through(endpoint, old.clone());
        let post = |event: &PushEvent| {
            let service = push.address.resolve().unwrap();
            push.post_alert(service, &certificate, &subscription("aaaa"), event, None)
                .unwrap()
                .map(|answer| answer.status)
        };
        let turn = "hmux:pane-1:7:turn:1".to_owned();
        let finished = PushEvent::new(PushKind::Done, turn, None, None, None, None);
        crate::trouble::take_reported();
        assert_eq!(post(&finished), Ok(202));
        assert!(crate::trouble::take_reported().is_empty());
        let (event, _) = command_notice("1");
        assert_eq!(post(&event), Ok(202));
        assert_eq!(
            crate::trouble::take_reported(),
            vec![(HubTrouble::NoticeSentPlain, None)]
        );
    }

    /// A service that forbids a notice without an agent does not cost a v1
    /// phone its alerts: the message goes once more as the plain sentence,
    /// and only a refusal of that one has the registration asked again. This
    /// service still takes the registration, so the phone stays registered.
    #[tokio::test]
    async fn a_v1_phone_keeps_its_alerts_when_the_service_forbids_a_notice_without_an_agent() {
        for (plain, delivered) in [(202, true), (403, false)] {
            let old = BeforeAgentlessNotices::answering(plain);
            let (_home, registry, service, wish) = phone_registered_over(false, &old);
            let wish = Some(wish);
            let (event, [named, sentence]) = command_notice("1");
            let result = deliver_alert(
                Arc::clone(&registry),
                Arc::clone(&service),
                event,
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(
                matches!(result[..], [(_, Delivery::Delivered)]),
                delivered,
                "{plain}: {result:?}"
            );
            let sent = old.take();
            let sends: Vec<_> = (sent.iter())
                .filter(|(path, _)| path == "/v1/send")
                .map(|(_, event)| event.clone())
                .collect();
            assert_eq!(sends, [named, sentence], "{plain}");
            // Asked about the phone again only when the plain alert is refused.
            let asked = sent
                .iter()
                .filter(|(path, _)| path == "/v1/register")
                .count();
            assert_eq!(asked, usize::from(!delivered), "{plain}");
            let stored = registry.load().unwrap().remove(0);
            assert_eq!((stored.registered, stored.push), (true, wish), "{plain}");
        }
    }

    /// The same for a phone registered over v2, whose refusal is otherwise a
    /// lost registration at once.
    #[tokio::test]
    async fn a_v2_phone_keeps_its_alerts_when_the_service_forbids_a_notice_without_an_agent() {
        for (plain, delivered) in [(202, true), (403, false)] {
            let old = BeforeAgentlessNotices::answering(plain);
            let (_home, registry, push, _) = phone_registered_over(true, &old);
            let (event, [named, sentence]) = command_notice("1");
            let result = deliver_alert(Arc::clone(&registry), Arc::clone(&push), event, None, None)
                .await
                .unwrap();
            assert_eq!(
                matches!(result[..], [(_, Delivery::Delivered)]),
                delivered,
                "{plain}: {result:?}"
            );
            let sent = old.take();
            assert_eq!(
                sent,
                [
                    ("/v2/send".to_owned(), named),
                    ("/v2/send".to_owned(), sentence)
                ],
                "{plain}"
            );
            // Still registered, so the next alert goes: only a refused plain
            // alert is a lost registration.
            let finished = serde_json::from_value(serde_json::json!({
                "kind": "done",
                "eventId": "hmux:pane-1:7:turn:1",
            }))
            .unwrap();
            deliver_alert(
                Arc::clone(&registry),
                Arc::clone(&push),
                finished,
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(old.take().len(), usize::from(delivered), "{plain}");
        }
    }

    /// How many alerts are sent at once.
    const BURST: usize = 4;

    /// Forbids every alert, the first [`BURST`] once they are all there, and
    /// refuses the registration.
    struct Forbidding {
        alerts: std::sync::Barrier,
        sent: std::sync::atomic::AtomicUsize,
        registrations: std::sync::atomic::AtomicUsize,
    }

    impl PushHttp for Forbidding {
        fn post(&self, url: &Url, _: &SignedRequest) -> Result<Answer, Unreachable> {
            use std::sync::atomic::Ordering::SeqCst;
            if url.path() == "/v1/register" {
                self.registrations.fetch_add(1, SeqCst);
                std::thread::sleep(Duration::from_millis(50));
            } else {
                if self.sent.fetch_add(1, SeqCst) < BURST {
                    self.alerts.wait();
                }
            }
            Ok(Answer::from(403))
        }
    }

    /// A burst of forbidden alerts asks about the phone once, and an alert
    /// that waited meanwhile is not sent.
    #[tokio::test]
    async fn a_burst_of_forbidden_alerts_asks_about_the_registration_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry.register("Phone".into()).unwrap();
        let wish = Some(subscription("aaaa"));
        answer_subscription(&registry, Some(&service(Some(200), None)), &phone, wish);
        let taken = registry.load().unwrap();
        assert!(taken[0].registered);

        let answers = Arc::new(Forbidding {
            alerts: std::sync::Barrier::new(BURST),
            sent: AtomicUsize::new(0),
            registrations: AtomicUsize::new(0),
        });
        let endpoint = Some("https://push.invalid/".into());
        let push = Arc::new(PushService::reached_through(endpoint, answers.clone()));
        let event = |turn: usize| -> PushEvent {
            serde_json::from_value(serde_json::json!({
                "kind": "done",
                "eventId": format!("hmux:pane-1:7:turn:{turn}"),
            }))
            .unwrap()
        };
        let alerts: Vec<_> = (0..BURST)
            .map(|turn| {
                let (registry, push) = (Arc::clone(&registry), Arc::clone(&push));
                tokio::spawn(deliver_alert(registry, push, event(turn), None, None))
            })
            .collect();
        for alert in alerts {
            let outcome = alert.await.unwrap().unwrap();
            assert!(matches!(outcome[..], [(_, Delivery::Refused(_))]));
        }
        assert_eq!(answers.sent.load(SeqCst), BURST);
        assert_eq!(answers.registrations.load(SeqCst), 1);
        assert!(!registry.load().unwrap()[0].registered);
        assert!(push.asking.lock().unwrap().is_empty());

        // It was let through while the service still took the phone.
        let outcome = deliver(&registry, &push, &event(BURST), taken).unwrap();
        assert_eq!(outcome, [(phone.device_id, Delivery::not_taken())]);
        assert_eq!(answers.sent.load(SeqCst), BURST);
    }

    /// Forbids an alert after `registry`'s phone lost its registration, as by
    /// another alert's answer.
    struct Overtaken {
        registry: Arc<DeviceRegistry>,
        registrations: std::sync::atomic::AtomicUsize,
    }

    impl PushHttp for Overtaken {
        fn post(&self, url: &Url, _: &SignedRequest) -> Result<Answer, Unreachable> {
            if url.path() == "/v1/register" {
                let asked = &self.registrations;
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            } else {
                let phone = self.registry.load().unwrap().remove(0);
                self.registry
                    .note_registration(&phone.device_id, &phone.push.unwrap(), false)
                    .unwrap();
            }
            Ok(Answer::from(403))
        }
    }

    /// An alert forbidden after another one already learned that the service
    /// takes the phone no more has nothing left to ask.
    #[tokio::test]
    async fn a_forbidden_alert_that_comes_late_does_not_ask_again() {
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry.register("Phone".into()).unwrap();
        let wish = Some(subscription("aaaa"));
        answer_subscription(&registry, Some(&service(Some(200), None)), &phone, wish);
        let answers = Arc::new(Overtaken {
            registry: Arc::clone(&registry),
            registrations: std::sync::atomic::AtomicUsize::new(0),
        });
        let endpoint = Some("https://push.invalid/".into());
        let push = PushService::reached_through(endpoint, answers.clone());
        let event = serde_json::from_value(serde_json::json!({
            "kind": "done",
            "eventId": "hmux:pane-1:7:turn:1",
        }))
        .unwrap();
        deliver_alert(Arc::clone(&registry), Arc::new(push), event, None, None)
            .await
            .unwrap();
        assert!(!registry.load().unwrap()[0].registered);
        let asked = &answers.registrations;
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// Takes every request, and keeps the URLs it was posted to.
    #[derive(Default)]
    struct Posted(Mutex<Vec<String>>);

    impl Posted {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl PushHttp for Posted {
        fn post(&self, url: &Url, _: &SignedRequest) -> Result<Answer, Unreachable> {
            self.0.lock().unwrap().push(url.to_string());
            Ok(Answer::from(200))
        }
    }

    /// A hub registers and sends where its Dure home says, read again each
    /// time: the official service, the one it names, or nowhere at all when
    /// the file that names it cannot be used.
    #[tokio::test]
    async fn a_hub_sends_where_its_dure_home_says_and_nowhere_when_that_cannot_be_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("phone-hub");
        std::fs::create_dir(&root).unwrap();
        identity::load_or_create_certificate(&root).unwrap();
        let registry = Arc::new(DeviceRegistry::new(&root));
        let phone = registry.register("Phone".into()).unwrap();
        let posted = Arc::new(Posted::default());
        let push = Arc::new(PushService::at(
            Address::Home(home.path().to_path_buf()),
            posted.clone(),
        ));
        let alert_and_sync = || async {
            let synced =
                answer_subscription(&registry, Some(&push), &phone, Some(subscription("aaaa")));
            let event = serde_json::from_value(serde_json::json!({
                "kind": "done",
                "eventId": "hmux:pane-1:7:turn:1",
            }))
            .unwrap();
            let sent = deliver_alert(Arc::clone(&registry), Arc::clone(&push), event, None, None)
                .await
                .unwrap();
            (synced, sent)
        };

        let (synced, sent) = alert_and_sync().await;
        assert_eq!(synced, PushSubscriptionResult::Saved);
        assert!(matches!(sent[..], [(_, Delivery::Delivered)]));
        assert_eq!(
            posted.take(),
            [
                "https://push.dureai.dev/v1/register",
                "https://push.dureai.dev/v1/send"
            ]
        );
        assert_eq!(push.in_use(), Some(ServiceInUse::Official));

        let named = home.path().join(OVERRIDE_FILE);
        let name = |body: &str| {
            std::fs::write(&named, body).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::Permissions::from_mode(0o600);
                std::fs::set_permissions(&named, mode).unwrap();
            }
        };
        name(r#"{"hub_push_service_version": 1, "endpoint": "https://push.example.org/dure"}"#);
        alert_and_sync().await;
        assert_eq!(
            posted.take(),
            [
                "https://push.example.org/dure/v1/register",
                "https://push.example.org/dure/v1/send"
            ]
        );

        name(r#"{"endpoint": "https://push.example.org/"}"#);
        let (synced, sent) = alert_and_sync().await;
        assert!(matches!(synced, PushSubscriptionResult::Refused { .. }));
        assert!(matches!(sent[..], [(_, Delivery::Refused(_))]));
        assert_eq!(posted.take(), Vec::<String>::new());
        assert!(!push.configured());
        assert_eq!(push.in_use(), Some(ServiceInUse::Unusable { file: named }));
        // What it took before stays: alerts come back with a usable file.
        assert!(registry.load().unwrap()[0].registered);
    }

    /// A phone that spoke V2 is sent alerts over `/v2` with its grant while
    /// the service holds it registered, and never over v1: not before, not
    /// once its grant ended, and not after a refusal, which only the phone's
    /// next sync mends.
    #[tokio::test]
    async fn a_v2_phone_is_sent_alerts_over_v2_only_while_its_grant_is_registered() {
        use dure_hub_protocol::push::PushRegistration;
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("phone-hub");
        std::fs::create_dir(&root).unwrap();
        let hub = identity::load_or_create_certificate(&root)
            .unwrap()
            .fingerprint();
        let registry = Arc::new(DeviceRegistry::new(&root));
        let phone = registry.register("Phone".into()).unwrap();
        let service = Arc::new(test_service::Scripted::default());
        let push = Arc::new(PushService::at(
            Address::Home(home.path().to_path_buf()),
            service.clone(),
        ));
        let key = test_grant::TestPhoneKey::default();
        let wish = subscription("aaaa");
        let register = |grant| {
            answer_registration(
                &registry,
                Some(&push),
                &phone,
                Some(PushRegistration {
                    subscription: wish.clone(),
                    grant,
                }),
            )
        };
        let alert = |turn: u32| {
            let event = serde_json::from_value(serde_json::json!({
                "kind": "done",
                "eventId": format!("hmux:pane-1:7:turn:{turn}"),
            }))
            .unwrap();
            deliver_alert(Arc::clone(&registry), Arc::clone(&push), event, None, None)
        };

        // Not registered yet: the service challenges the phone's key.
        let grant = key.grant(&hub, &wish, 1, 1, u64::MAX / 2);
        service.answer(
            "/v2/register",
            Ok(Answer {
                key: Some(grant.key_id().as_str().to_owned()),
                ..Answer::saying(202, "challenge_sent")
            }),
        );
        register(grant.clone());
        assert!(matches!(
            alert(1).await.unwrap()[..],
            [(_, Delivery::Later { .. })]
        ));
        assert_eq!(service.paths(), ["/v2/register"]);

        // Registered: over /v2, with the grant, for the official service.
        service.answer("/v2/register", Ok(Answer::saying(200, "registered")));
        register(grant.clone());
        service.take();
        assert!(matches!(
            alert(2).await.unwrap()[..],
            [(_, Delivery::Delivered)]
        ));
        let sent = service.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "/v2/send");
        assert_eq!(sent[0].1["grant"], serde_json::to_value(&grant).unwrap());
        assert_eq!(sent[0].1["audience"], "https://push.dureai.dev/");

        // An older relay drops this event. It gets no second request under
        // another kind, and the same registration still serves the next turn.
        service.answer("/v2/send", Ok(Answer::saying(422, "unsupported_kind")));
        let failure = serde_json::json!({
            "kind": "failure", "sessionId": "managed_1", "eventId": "hmux:pane-1:7:attention:f-1"
        });
        let event = serde_json::from_value(failure.clone()).unwrap();
        let result = deliver_alert(Arc::clone(&registry), Arc::clone(&push), event, None, None)
            .await
            .unwrap();
        assert!(matches!(result[..], [(_, Delivery::UnsupportedKind)]));
        let sent = service.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["event"], failure);

        // A refusal ends it, and nothing asks the service again.
        service.answer("/v2/send", Ok(Answer::saying(403, "refused")));
        assert!(matches!(
            alert(3).await.unwrap()[..],
            [(_, Delivery::Refused(_))]
        ));
        assert_eq!(service.paths(), ["/v2/send"]);
        assert!(matches!(
            alert(4).await.unwrap()[..],
            [(_, Delivery::Later { .. })]
        ));
        assert!(service.take().is_empty());

        // A grant that has ended is never sent.
        let ended = key.grant(&hub, &wish, 1, 1, 2);
        service.answer("/v2/register", Ok(Answer::saying(200, "registered")));
        register(ended);
        service.take();
        assert!(matches!(
            alert(5).await.unwrap()[..],
            [(_, Delivery::Refused(_))]
        ));
        assert!(service.take().is_empty());

        // A 404 to an alert is no reason to send it over v1.
        register(grant);
        service.take();
        service.answer("/v2/send", Ok(Answer::from(404)));
        assert!(matches!(
            alert(6).await.unwrap()[..],
            [(_, Delivery::Refused(_))]
        ));
        assert_eq!(service.paths(), ["/v2/send"]);
        assert_eq!(registry.load().unwrap()[0].alerted(), None);
    }

    /// The app hosting the hub leaves out the phone its agent's own Host told,
    /// and no other (#2247).
    #[tokio::test]
    async fn the_app_s_hub_leaves_out_a_phone_the_host_told() {
        struct Tokens(Mutex<Vec<String>>);
        impl PushHttp for Tokens {
            fn post(&self, _: &Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
                let message = STANDARD.decode(&request.message).unwrap();
                let message: serde_json::Value = serde_json::from_slice(&message).unwrap();
                let token = message["subscription"]["token"].as_str().unwrap();
                self.0.lock().unwrap().push(token[..2].to_owned());
                Ok(Answer::from(202))
            }
        }
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let [told, _] = ["aaaa", "bbbb"].map(|to| {
            let phone = registry.register("Phone".into()).unwrap();
            let wish = subscription(to);
            registry.set_push(&phone.token, Some(wish.clone())).unwrap();
            registry
                .note_registration(&phone.device_id, &wish, true)
                .unwrap();
            phone.device_id
        });
        let event = serde_json::from_value(serde_json::json!({
            "kind": "done",
            "eventId": "hmux:pane-1:7:turn:1",
        }))
        .unwrap();
        let sent = Arc::new(Tokens(Mutex::default()));
        let service =
            PushService::reached_through(Some("https://push.invalid/".into()), sent.clone());
        send_agent_notification(registry, Arc::new(service), event, None, &[told])
            .await
            .unwrap();
        assert_eq!(*sent.0.lock().unwrap(), ["bb"]);
    }

    /// The app hosting the hub sends to a phone the service never took, as it
    /// did before: each refused alert is one request, not two.
    #[tokio::test]
    async fn a_phone_never_taken_has_no_registration_to_ask_about() {
        let root = tempfile::tempdir().unwrap();
        identity::load_or_create_certificate(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let phone = registry.register("Phone".into()).unwrap();
        registry
            .set_push(&phone.token, Some(subscription("aaaa")))
            .unwrap();
        let event = serde_json::from_value(serde_json::json!({
            "kind": "done",
            "eventId": "hmux:pane-1:7:turn:1",
        }))
        .unwrap();
        let (answers, service) = answering(Some(403), Some(403));
        let sent = send_agent_notification(registry, Arc::new(service), event, None, &[]).await;
        assert!(sent.is_err());
        let asked = &answers.registrations;
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn push_updates_leave_an_open_registry_reader_on_a_complete_snapshot() {
        use std::io::Read as _;
        let root = tempfile::tempdir().unwrap();
        let registry = super::super::devices::DeviceRegistry::new(root.path());
        let phone = registry.register("Phone".into()).unwrap();
        let path = root.path().join("hub-devices.json");
        let before = std::fs::read(&path).unwrap();
        let reader = std::fs::File::open(&path).unwrap();
        let original = dure_private_files::Entry::of(&reader).unwrap().id();
        let read_snapshot = move || {
            let mut reader = reader;
            let mut observed = Vec::new();
            reader.read_to_end(&mut observed).unwrap();
            observed
        };
        // On Windows the rename can wait for a reader to close. Let it
        // finish independently, within replace_file's bounded retry.
        #[cfg(windows)]
        let read_snapshot = {
            let reading = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                read_snapshot()
            });
            move || reading.join().unwrap()
        };
        registry
            .set_push(&phone.token, Some(subscription("aaaa")))
            .unwrap();
        let observed = read_snapshot();
        assert_eq!(
            observed, before,
            "a reader must not observe an in-place rewrite"
        );
        let replacement = dure_private_files::Entry::at(&path).unwrap();
        assert_ne!(replacement.id(), original);
        assert!(replacement.owner_only());
        assert!(registry.load().unwrap()[0].push.is_some());
    }

    /// A running hub whose one paired phone has alerts on.
    fn paired_hub() -> crate::test_hub::TestHub {
        let hub = crate::test_hub::TestHub::start(|services| services);
        hub.registry()
            .set_push(hub.token(), Some(subscription("aaaa")))
            .unwrap();
        hub
    }

    /// Connects and greets `hub` with `request` as `token`.
    fn ask(
        hub: &crate::test_hub::TestHub,
        token: &str,
        request: dure_hub_protocol::hello::HubRequest,
    ) -> crate::test_hub::PhoneStream {
        hub.send(&dure_hub_protocol::hello::encode_hello_for(token, request).unwrap())
    }

    fn stored(hub: &crate::test_hub::TestHub) -> Option<PushSubscription> {
        hub.registry().load().unwrap()[0].push.clone()
    }

    #[test]
    fn paired_tls_off_removes_consent_even_without_a_push_service() {
        use dure_hub_protocol::{
            frame, hello,
            push::{MAX_RESULT_BYTES, PushSubscriptionResult},
        };

        let hub = paired_hub();
        // An unpaired peer cannot remove or replace another device's consent.
        let mut unpaired = ask(
            &hub,
            "unregistered-token",
            hello::HubRequest::UpdatePushSubscriptionV1 { subscription: None },
        );
        assert!(hello::read_ack(&mut unpaired).is_err());
        assert!(stored(&hub).is_some());

        let mut paired = ask(
            &hub,
            hub.token(),
            hello::HubRequest::UpdatePushSubscriptionV1 { subscription: None },
        );
        hello::read_ack(&mut paired).unwrap();
        let result: PushSubscriptionResult = frame::read(&mut paired, MAX_RESULT_BYTES).unwrap();
        assert_eq!(result, PushSubscriptionResult::Saved);
        assert!(stored(&hub).is_none());
    }

    /// A paired phone's V2 request is answered with a registration result
    /// over its pinned connection (#660 S3). With no push service on this
    /// hub the grant is kept and the answer says why nothing reaches the
    /// phone; Off removes the subscription. An unpaired peer changes nothing.
    #[test]
    fn a_v2_registration_is_answered_and_kept_over_the_paired_connection() {
        use dure_hub_protocol::{
            hello,
            push::{
                PushRefusal, PushRegistration, PushRegistrationResult, read_registration_result,
            },
        };

        let hub = paired_hub();
        let wish = subscription("bbbb");
        let grant = test_grant::TestPhoneKey::default().grant(hub.fingerprint(), &wish, 1, 1, 2);
        let registration = Some(PushRegistration {
            subscription: wish.clone(),
            grant: grant.clone(),
        });
        let mut unpaired = ask(
            &hub,
            "unregistered-token",
            hello::HubRequest::UpdatePushSubscriptionV2 {
                registration: registration.clone(),
            },
        );
        assert!(hello::read_ack(&mut unpaired).is_err());
        assert_eq!(stored(&hub), Some(subscription("aaaa")));

        let mut paired = ask(
            &hub,
            hub.token(),
            hello::HubRequest::UpdatePushSubscriptionV2 { registration },
        );
        hello::read_ack(&mut paired).unwrap();
        assert!(matches!(
            read_registration_result(&mut paired).unwrap(),
            PushRegistrationResult::Refused {
                reason: PushRefusal::NotConfigured,
                ..
            }
        ));
        let kept = hub.registry().load().unwrap().remove(0);
        assert_eq!(kept.push, Some(wish));
        assert_eq!(
            kept.push_api,
            Some(PushApi::V2 {
                grant: Some(grant),
                registered: false
            })
        );

        let mut off = ask(
            &hub,
            hub.token(),
            hello::HubRequest::UpdatePushSubscriptionV2 { registration: None },
        );
        hello::read_ack(&mut off).unwrap();
        assert_eq!(
            read_registration_result(&mut off).unwrap(),
            PushRegistrationResult::Saved { expires_at: None }
        );
        assert_eq!(stored(&hub), None);
    }

    #[tokio::test]
    async fn reconcile_wake_uses_v2_bypasses_approvals_preference_and_handles_service_answers() {
        use dure_hub_protocol::push::PushRegistration;

        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("phone-hub");
        std::fs::create_dir(&root).unwrap();
        let hub = identity::load_or_create_certificate(&root)
            .unwrap()
            .fingerprint();
        let registry = Arc::new(DeviceRegistry::new(&root));
        let v1_phone = registry.register("V1 Phone".into()).unwrap();
        let v2_phone = registry.register("V2 Phone".into()).unwrap();
        let service = Arc::new(test_service::Scripted::default());
        let push = Arc::new(PushService::at(
            Address::Home(home.path().to_path_buf()),
            service.clone(),
        ));

        // v1 phone is never sent a background wake.
        let v1_sub = subscription("1111");
        service.answer("/v1/register", Ok(Answer::from(200)));
        answer_subscription(&registry, Some(&push), &v1_phone, Some(v1_sub));
        service.take();
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v1_phone.device_id.clone(),
                "reconcile.v1".into(),
            )
            .await,
            WakeOutcome::Skipped
        );
        assert!(service.take().is_empty());

        // v2 phone with `Approvals` preference still receives reconcile wakes.
        let key = test_grant::TestPhoneKey::default();
        let mut wish = subscription("2222");
        wish.preference = PushPreference::Approvals;
        let grant = key.grant(&hub, &wish, 1, 1, u64::MAX / 2);
        service.answer("/v2/register", Ok(Answer::saying(200, "registered")));
        answer_registration(
            &registry,
            Some(&push),
            &v2_phone,
            Some(PushRegistration {
                subscription: wish.clone(),
                grant: grant.clone(),
            }),
        );
        service.take();

        service.answer("/v2/send", Ok(Answer::saying(202, "accepted")));
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.ok".into(),
            )
            .await,
            WakeOutcome::Sent
        );
        let sent = service.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "/v2/send");
        assert_eq!(
            sent[0].1["event"],
            serde_json::json!({ "kind": "reconcile", "eventId": "reconcile.ok" })
        );

        // 422 unsupported_kind keeps registration intact.
        service.answer("/v2/send", Ok(Answer::saying(422, "unsupported_kind")));
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.old".into(),
            )
            .await,
            WakeOutcome::UnsupportedKind
        );
        assert!(
            registry
                .load()
                .unwrap()
                .iter()
                .find(|d| d.device_id == v2_phone.device_id)
                .unwrap()
                .alert_route()
                .is_some()
        );

        // 429 passes retry_after through and keeps registration intact.
        service.answer(
            "/v2/send",
            Ok(Answer {
                retry_after: Some(Duration::from_secs(1800)),
                ..Answer::saying(429, "rate_limited")
            }),
        );
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.429".into(),
            )
            .await,
            WakeOutcome::RateLimited(Some(Duration::from_secs(1800)))
        );

        // 502 keeps registration intact.
        service.answer("/v2/send", Ok(Answer::saying(502, "unavailable")));
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.502".into(),
            )
            .await,
            WakeOutcome::Refused
        );
        assert!(
            registry
                .load()
                .unwrap()
                .iter()
                .find(|d| d.device_id == v2_phone.device_id)
                .unwrap()
                .alert_route()
                .is_some()
        );

        // 403 drops v2 registration.
        service.answer("/v2/send", Ok(Answer::saying(403, "refused")));
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.403".into(),
            )
            .await,
            WakeOutcome::Refused
        );
        assert!(
            registry
                .load()
                .unwrap()
                .iter()
                .find(|d| d.device_id == v2_phone.device_id)
                .unwrap()
                .alert_route()
                .is_none()
        );

        // Re-register and check 410 retires the push subscription.
        service.answer("/v2/register", Ok(Answer::saying(200, "registered")));
        answer_registration(
            &registry,
            Some(&push),
            &v2_phone,
            Some(PushRegistration {
                subscription: wish,
                grant,
            }),
        );
        service.answer("/v2/send", Ok(Answer::saying(410, "unregistered")));
        assert_eq!(
            send_reconcile_wake(
                Arc::clone(&registry),
                Arc::clone(&push),
                v2_phone.device_id.clone(),
                "reconcile.410".into(),
            )
            .await,
            WakeOutcome::Retired
        );
        assert!(
            registry
                .load()
                .unwrap()
                .iter()
                .find(|d| d.device_id == v2_phone.device_id)
                .unwrap()
                .push
                .is_none()
        );
    }
}
