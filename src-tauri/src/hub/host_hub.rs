//! This app's client for a full Host's own phone hub (#2247), which that
//! Host's backend serves with no app as its screen.
//!
//! Every call goes over that Host's backend profile, and so over its pinned
//! SSH connection. The hub answers for its own agents alone.
//!
//! # Pairing a phone
//!
//! The Host draws a one-time code and this computer shows it
//! ([`HostHub::pairing_offer`]). The code names the account the hub runs as
//! ([`super::host_account`]), by which the phone tells that account's rows
//! from another machine's. So the hub has to be the one at that account: all
//! of a pairing goes over one connection
//! ([`crate::dure_backend_transport::OneMachine`]). From then on the phone and
//! the Host talk through the relay, with no computer between them.

use super::backend_hub::{
    self, ask, BackendHubError, BackendHubStatus, PhoneHubRequests, ProfileBackend,
};
use super::host_account::HostAccount;
use super::phone_answers::SignedAnswer;
use super::phones::{registered_by, LastFailure, PairingOffer};
use super::server_ids;
use dure_hub_protocol::redemption::KnownAs;
use dure_phone_hub::app_host::Home;
use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::pairing::{encode, offer_for_host, OfferGrant};
use dure_phone_hub::pairing_codes::Withdrawal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// What a backend lists in `phone_hub.status` when it can host a full Host's
/// own hub.
const HOST_HUB: &str = "host_hub.v1";
/// What it lists when its hub goes by the mutes it holds. A phone pairs with no
/// other: an agent the person muted would alert from there.
const HELD_MUTES: &str = "held_mutes.v1";

/// Whether a phone can pair with a Host's hub that lists `features`.
fn takes_phones(features: &[String]) -> bool {
    [HOST_HUB, HELD_MUTES]
        .iter()
        .all(|needed| features.iter().any(|name| name == needed))
}

/// How long to wait before the Host is asked again whether its hub has
/// registered with the relay. Each question crosses the SSH connection.
const REGISTERED_AGAIN: Duration = Duration::from_millis(250);

/// Why a Host's hub did not do what the person asked. The screen words the
/// codes it knows and shows the message of any other.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct HostHubFailure {
    pub code: String,
    pub message: String,
}

impl HostHubFailure {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

impl From<BackendHubError> for HostHubFailure {
    fn from(error: BackendHubError) -> Self {
        Self::new(error.wire_code(), error.to_string())
    }
}

/// The hub runs, and could not register with the relay: why, in words.
impl From<String> for HostHubFailure {
    fn from(why: String) -> Self {
        Self::new("host_hub_relay_unreachable", why)
    }
}

/// A full Host's own hub, as Settings lists it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HostPhones<P = PairedDevice> {
    /// Its backend predates Hosts' own hubs.
    NeedsUpdate,
    /// The hub there is an app's, which pairs its phones itself.
    PairsInItsApp,
    /// Nobody turned one on yet. Pairing a phone does.
    Off,
    On {
        devices: Vec<P>,
    },
}

impl HostPhones {
    /// The same, with its phones as `listed` lists them.
    pub(super) fn listed_by<P>(
        self,
        listed: impl FnOnce(Vec<PairedDevice>) -> Vec<P>,
    ) -> HostPhones<P> {
        match self {
            Self::NeedsUpdate => HostPhones::NeedsUpdate,
            Self::PairsInItsApp => HostPhones::PairsInItsApp,
            Self::Off => HostPhones::Off,
            Self::On { devices } => HostPhones::On {
                devices: listed(devices),
            },
        }
    }
}

/// What a phone is to be paired with a Host's hub by.
pub(super) struct HostPairingRequest {
    /// The backend profile that reaches the Host.
    pub profile_id: String,
    /// What the Host calls the phone until it says its own name.
    pub device_label: String,
    /// The person's name for the Host, which the phone shows. None usable:
    /// its address.
    pub host_label: Option<String>,
    /// The relay a hub without phones registers with. One that has phones
    /// keeps theirs.
    pub relay_endpoint: String,
    /// This computer's own hub, by its certificate, if it has one.
    pub drawn_by: Option<String>,
}

/// The person's alert rules. A Host's hub has no screen to hear them from, so
/// this app tells it. Which agents are muted the Host holds itself.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AlertChoices {
    managed_agent_done: bool,
    agent_messages: bool,
}

/// The Host an agent of this app runs on, through its own backend.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OnHost {
    /// The Host as this computer's catalog names its box.
    pub(super) box_id: String,
    /// The backend profile that reaches it.
    pub(super) profile_id: String,
}

/// What each Host is told of the person's alert choices, by backend profile:
/// one turn at a time, and each turn tells the choices noted last.
///
/// Requests on one profile may each go over a connection of their own, the
/// window that sends them may change or connect again, and pairing a phone
/// takes a while before it tells any. So neither the order requests land in
/// nor the choices a caller came with decide what the Host follows in the end.
#[derive(Default)]
pub(super) struct HostTurns(Mutex<HashMap<String, Arc<Turns>>>);

#[derive(Default)]
struct Turns {
    latest: Mutex<Option<AlertChoices>>,
    one_at_a_time: tokio::sync::Mutex<()>,
}

impl HostTurns {
    fn of(&self, profile_id: &str) -> Arc<Turns> {
        let mut profiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(profiles.entry(profile_id.to_owned()).or_default())
    }

    /// The person chose `choices` now. The next turn tells them, whoever's.
    pub(super) fn note(&self, profile_id: &str, choices: AlertChoices) {
        *self
            .of(profile_id)
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(choices);
    }

    /// Run `tell` with the choices noted last, once every turn taken before it
    /// has ended. None were noted: there is nothing to tell.
    pub(super) async fn take<T, F>(
        &self,
        profile_id: &str,
        tell: impl FnOnce(AlertChoices) -> F,
    ) -> Option<T>
    where
        F: Future<Output = T>,
    {
        let turns = self.of(profile_id);
        let _turn = turns.one_at_a_time.lock().await;
        let latest = turns
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        Some(tell(latest).await)
    }
}

fn not_its_own() -> BackendHubError {
    BackendHubError::failed(
        "host_hub_not_its_own",
        "That backend has no phone hub of its own",
    )
}

/// The phone hub of the Host one backend profile reaches, if it has one.
pub(super) struct HostHub<R = ProfileBackend>(R);

impl HostHub {
    pub(super) fn on(app: &tauri::AppHandle, profile_id: &str) -> Self {
        Self(ProfileBackend::new(app, profile_id))
    }
}

impl<R: PhoneHubRequests> HostHub<R> {
    pub(super) fn through(requests: R) -> Self {
        Self(requests)
    }

    /// What the Host's hub is now, and its phones.
    pub(super) async fn phones(&self) -> Result<HostPhones, BackendHubError> {
        let status = match ask::<BackendHubStatus>(&self.0, "phone_hub.status", json!({})).await {
            Err(BackendHubError::Unsupported) => return Ok(HostPhones::NeedsUpdate),
            answer => answer?,
        };
        if !takes_phones(&status.hub.features) {
            return Ok(HostPhones::NeedsUpdate);
        }
        match status.hub.home {
            Home::Absent => Ok(HostPhones::Off),
            // A copied Host's hub reaches no phone until it is turned on here.
            Home::Copied if status.host_hub => Ok(HostPhones::Off),
            Home::Hosted | Home::Copied if !status.host_hub => Ok(HostPhones::PairsInItsApp),
            Home::Unknown => Err(BackendHubError::failed(
                "phone_hub_home_unknown",
                "That backend is in a state this version of Dure doesn't know. Update Dure",
            )),
            // Whose a broken one was is not known. Asked for its phones, it
            // says why they can't be read.
            _ => Ok(HostPhones::On {
                devices: backend_hub::devices(&self.0).await?,
            }),
        }
    }

    /// Turn the Host's own hub on. A new one goes to `relay_endpoint`; one
    /// with phones stays at the relay they reach it by. Its link ends by
    /// itself when no phone pairs.
    async fn turn_on(&self, relay_endpoint: &str) -> Result<BackendHubStatus, BackendHubError> {
        let body = json!({ "relayEndpoint": relay_endpoint, "host": true });
        ask(&self.0, "phone_hub.enable", body).await
    }

    /// The code a phone pairs with this Host by. Its hub runs as `account`.
    ///
    /// The person's alert choices go first, the latest that `turns` noted: a
    /// phone that paired before them could hear of what the person turned off.
    pub(super) async fn pairing_offer(
        &self,
        account: HostAccount,
        pairing: HostPairingRequest,
        turns: &HostTurns,
    ) -> Result<PairingOffer, HostHubFailure> {
        if matches!(self.phones().await?, HostPhones::NeedsUpdate) {
            return Err(BackendHubError::Unsupported.into());
        }
        self.turn_on(&pairing.relay_endpoint).await?;
        turns
            .take(&pairing.profile_id, |latest| async move {
                self.tell(&latest).await
            })
            .await
            .transpose()?;
        registered_by(REGISTERED_AGAIN, LastFailure::MayBeOld, || async {
            let status: BackendHubStatus = ask(&self.0, "phone_hub.status", json!({})).await?;
            Ok::<_, HostHubFailure>(status.relay)
        })
        .await?;
        let code = backend_hub::draw_code(&self.0, &pairing.device_label).await?;
        let (OfferGrant::Secret(_), Some(relay_endpoint)) = (&code.grant, &code.relay_endpoint)
        else {
            return Err(HostHubFailure::new(
                backend_hub::ANSWER_INVALID,
                "The Host drew a code no phone can redeem",
            ));
        };
        let offer = offer_for_host(
            &account.address,
            &code.fingerprint,
            code.grant.clone(),
            // The person's name for the Host, never the Host's own.
            pairing.host_label.as_deref().unwrap_or(&account.address),
            (relay_endpoint, &code.server_id),
            account.machine,
            pairing.drawn_by,
        );
        Ok(PairingOffer {
            payload: encode(&offer),
            device_id: code.device_id,
            redeemable_for_ms: code.redeemable_for_ms.unwrap_or_default(),
        })
    }

    /// Take back a code the screen stopped showing, unless a phone has
    /// redeemed it.
    pub(super) async fn withdraw_code(
        &self,
        device_id: &str,
    ) -> Result<Withdrawal, BackendHubError> {
        self.is_its_own().await?;
        backend_hub::withdraw_code(&self.0, device_id).await
    }

    /// Remove a phone from the Host's hub; `false` when it was not paired.
    /// The Host's hub goes off by itself with its last phone.
    pub(super) async fn remove_phone(&self, device_id: &str) -> Result<bool, BackendHubError> {
        self.is_its_own().await?;
        backend_hub::revoke(&self.0, device_id).await
    }

    /// The ID that the Host's own hub says it goes by. None: it has no such hub,
    /// or it never drew a code.
    pub(super) async fn server_id(&self) -> Result<Option<String>, BackendHubError> {
        Ok(self.status().await?.and_then(|status| status.hub.server_id))
    }

    /// The ID that the Host's backend says it goes by.
    pub(super) async fn backend_id(&self) -> Result<String, BackendHubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Scope {
            scope_id: String,
        }
        let scope: Scope = ask(&self.0, "backend.scope", json!({})).await?;
        Ok(scope.scope_id)
    }

    /// Hand `each` the IDs the Host goes by: its backend's, and its own hub's
    /// once a phone's code was drawn there.
    pub(super) async fn each_id(
        &self,
        each: impl Fn((&'static str, String)) -> Result<(), HostHubFailure>,
    ) -> Result<(), HostHubFailure> {
        match self.backend_id().await {
            Ok(id) => each((server_ids::BACKEND, id))?,
            // An older backend, which takes no answer that names it.
            Err(BackendHubError::Unsupported) => {}
            Err(error) => return Err(error.into()),
        }
        match self.server_id().await? {
            Some(id) => each((server_ids::PHONES, id)),
            None => Ok(()),
        }
    }

    /// Tell the Host's hub whether the person lets the phone `device_id` answer
    /// for them. `sign` signs it for that hub alone, by its server id.
    pub(super) async fn decide_answers<S>(
        &self,
        device_id: &str,
        allow: bool,
        sign: impl FnOnce(String) -> S,
    ) -> Result<(), HostHubFailure>
    where
        S: Future<Output = Result<SignedAnswer, HostHubFailure>>,
    {
        let server_id = self.server_id().await?.ok_or_else(not_its_own)?;
        let SignedAnswer {
            at_ms,
            key,
            signature,
        } = sign(server_id).await?;
        let body = json!({
            "deviceId": device_id,
            "allow": allow,
            "atMs": at_ms,
            "key": key,
            "signature": signature,
        });
        ask::<Value>(&self.0, "phone_hub.phone_answers", body).await?;
        Ok(())
    }

    /// Remove from the Host's hub whatever it has on record as `phone`: who a
    /// phone said it is at the computer that drew its code. Also in a copied
    /// home, which would let it in once it is turned on. A Host without a hub of
    /// its own has nobody.
    ///
    /// Fails where the phone says it is `held_as` there and the Host has another
    /// record of that device, as after pairing again: only a person can tell.
    pub(super) async fn forget(
        &self,
        phone: &KnownAs,
        held_as: Option<&str>,
    ) -> Result<(), BackendHubError> {
        if self.status().await?.is_none() {
            return Ok(());
        }
        let (own, others): (Vec<_>, Vec<_>) = backend_hub::devices(&self.0)
            .await?
            .into_iter()
            .partition(|device| device.known_as.as_ref() == Some(phone));
        for device in own {
            backend_hub::revoke(&self.0, &device.device_id).await?;
        }
        match others
            .iter()
            .find(|device| Some(device.device_id.as_str()) == held_as)
        {
            None => Ok(()),
            Some(device) => Err(BackendHubError::failed(
                "host_hub_phone_unmatched",
                format!(
                    "This phone says it is \"{}\" there. If it is, remove it there too",
                    device.label
                ),
            )),
        }
    }

    /// Fails for a hub that is an app's: its phones have keys on servers too,
    /// which that app takes back (`removed_phones`).
    async fn is_its_own(&self) -> Result<(), BackendHubError> {
        match self.status().await? {
            Some(_) => Ok(()),
            None => Err(not_its_own()),
        }
    }

    /// Which of `phones`, by their device ids at the Host, have the alert
    /// `event_id` about the agent `key` from the Host's hub. An older backend
    /// fails.
    pub(super) async fn told(
        &self,
        event_id: &str,
        key: Option<&str>,
        phones: &[String],
    ) -> Result<Vec<String>, BackendHubError> {
        #[derive(Deserialize)]
        struct Told {
            devices: Vec<String>,
        }
        ask::<Told>(
            &self.0,
            "phone_hub.alert_told",
            json!({ "eventId": event_id, "sessionId": key, "devices": phones }),
        )
        .await
        .map(|told| told.devices)
    }

    /// The hub's status, or none when that backend serves no Host's hub: it
    /// predates one, nobody turned one on, or its hub is an app's. Whose a hub
    /// is that can't be read now is not known, so that is an error.
    async fn status(&self) -> Result<Option<BackendHubStatus>, BackendHubError> {
        match ask::<BackendHubStatus>(&self.0, "phone_hub.status", json!({})).await {
            Ok(status) if matches!(status.hub.home, Home::Broken | Home::Unknown) => {
                Err(BackendHubError::failed(
                    "phone_hub_identity_broken",
                    "The phone hub there can't be read",
                ))
            }
            Ok(status) => Ok(Some(status).filter(|status| status.host_hub)),
            Err(BackendHubError::Unsupported) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Have the Host's hub follow `choices` from now on. They hold until it
    /// is told others, so with several computers the last to say wins. A Host
    /// without a hub of its own is told nothing, nor is one no phone can pair
    /// with: it expects the muted agents named as well.
    pub(super) async fn follow(&self, choices: &AlertChoices) -> Result<(), BackendHubError> {
        match self.status().await? {
            Some(status) if takes_phones(&status.hub.features) => self.tell(choices).await,
            _ => Ok(()),
        }
    }

    /// Tell a hub that is the Host's own.
    async fn tell(&self, choices: &AlertChoices) -> Result<(), BackendHubError> {
        ask::<Value>(&self.0, "phone_hub.alert_rules", json!(choices))
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script::{status, ScriptedBackend};
    use super::*;
    use dure_phone_hub::pairing::HostMachine;

    fn choices() -> AlertChoices {
        serde_json::from_value(json!({
            "managedAgentDone": true,
            "agentMessages": false,
        }))
        .unwrap()
    }

    fn host_status(host_hub: Option<bool>) -> Value {
        let mut answer = status(json!({ "running": true, "registered": true }));
        if let Some(host_hub) = host_hub {
            answer["hostHub"] = json!(host_hub);
            answer["features"] = json!(["host.v1", HOST_HUB, HELD_MUTES]);
        }
        answer
    }

    #[tokio::test]
    async fn a_host_s_own_hub_is_told_the_person_s_choices() {
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_status(Some(true))))
            .then("phone_hub.alert_rules", Ok(json!({ "schemaVersion": 1 })));
        assert_eq!(HostHub(&script).follow(&choices()).await, Ok(()));
        assert_eq!(
            script.asked.lock().unwrap()[1].1,
            json!({
                "schemaVersion": 1,
                "managedAgentDone": true,
                "agentMessages": false,
            })
        );
    }

    /// A hub of the Host's own whose backend holds no mutes.
    fn host_without_mutes() -> Value {
        let mut answer = host_at("hosted", true, link(true));
        answer["features"] = json!(["host.v1", HOST_HUB]);
        answer
    }

    /// A backend from before Hosts had hubs, one whose hub no phone can pair
    /// with, one whose hub is an app's or was never turned on, and one without a
    /// phone hub at all.
    #[tokio::test]
    async fn a_host_without_a_hub_of_its_own_is_told_nothing() {
        for answer in [
            Ok(host_status(None)),
            Ok(host_without_mutes()),
            Ok(host_status(Some(false))),
            Err(BackendHubError::Unsupported),
        ] {
            let script = ScriptedBackend::default().then("phone_hub.status", answer);
            assert_eq!(HostHub(&script).follow(&choices()).await, Ok(()));
            assert_eq!(script.operations(), ["phone_hub.status"]);
        }
    }

    /// Three choices a test can tell apart.
    fn choice(name: &str) -> AlertChoices {
        let (managed_agent_done, agent_messages) = match name {
            "older" => (true, false),
            "newer" => (false, true),
            _ => (false, false),
        };
        AlertChoices {
            managed_agent_done,
            agent_messages,
        }
    }

    /// What one profile is told waits for what was sent there before it, and
    /// for no other profile.
    #[tokio::test]
    async fn a_host_is_told_in_the_order_the_choices_were_sent() {
        let turns = HostTurns::default();
        let landed = Mutex::new(Vec::new());
        let land = |told: AlertChoices| {
            let names = ["older", "newer", "other"];
            let name = names.into_iter().find(|name| choice(name) == told);
            landed.lock().unwrap().push(name.unwrap());
        };
        let (slow, answered) = tokio::sync::oneshot::channel::<()>();
        let older = async {
            turns.note("build", choice("older"));
            let told = turns.take("build", |latest| async {
                let _ = answered.await;
                land(latest);
            });
            told.await
        };
        let newer = async {
            turns.note("build", choice("newer"));
            turns.take("build", |latest| async { land(latest) }).await
        };
        let elsewhere = async {
            turns.note("other", choice("other"));
            turns.take("other", |latest| async { land(latest) }).await;
            let _ = slow.send(());
        };
        tokio::join!(older, newer, elsewhere);
        assert_eq!(*landed.lock().unwrap(), ["other", "older", "newer"]);
    }

    /// Whoever comes to its turn late tells what the person chose since, never
    /// what it came with.
    #[tokio::test]
    async fn a_turn_tells_the_choices_noted_last() {
        let turns = HostTurns::default();
        assert_eq!(turns.take("build", |latest| async { latest }).await, None);
        turns.note("build", choice("older"));
        turns.note("build", choice("newer"));
        let told = turns.take("build", |latest| async { latest }).await;
        assert_eq!(told, Some(choice("newer")));
    }

    /// A hub that can't be read now may be the Host's own: told nothing and
    /// counted as told, it would go by older rules once it can.
    #[tokio::test]
    async fn a_hub_that_can_t_be_read_is_not_counted_as_told() {
        for home in ["broken", "a later state"] {
            let script = ScriptedBackend::default()
                .then("phone_hub.status", Ok(host_at(home, false, link(false))));
            assert!(HostHub(&script).follow(&choices()).await.is_err(), "{home}");
            assert_eq!(script.operations(), ["phone_hub.status"]);
        }
    }

    /// A backend that just started may not host yet: the caller tries again.
    #[tokio::test]
    async fn a_host_s_hub_that_could_not_be_told_is_a_failure() {
        let starting =
            ScriptedBackend::default().then("phone_hub.status", Err(BackendHubError::NotHosted));
        assert_eq!(
            HostHub(&starting).follow(&choices()).await,
            Err(BackendHubError::NotHosted)
        );
        let refusing = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_status(Some(true))))
            .then("phone_hub.alert_rules", Err(BackendHubError::NotHosted));
        assert_eq!(
            HostHub(&refusing).follow(&choices()).await,
            Err(BackendHubError::NotHosted)
        );
    }

    /// `phone_hub.status` of a Host whose own hub is at `home`, with its
    /// relay link in `relay`.
    fn host_at(home: &str, host_hub: bool, relay: Value) -> Value {
        let mut answer = host_status(Some(host_hub));
        answer["features"] = json!(["host.v1", HOST_HUB, HELD_MUTES, "server_key.v1"]);
        answer["home"] = json!(home);
        answer["relay"] = relay;
        answer
    }

    fn link(registered: bool) -> Value {
        json!({
            "running": true, "registered": registered, "endpoint": "relay.example:8787",
            "server_id": "server-1", "detail": null,
        })
    }

    /// Asking for the phones turns nothing on, whatever the Host has.
    #[tokio::test]
    async fn a_host_s_phones_are_listed_where_it_has_a_hub_of_its_own() {
        let mut older = host_status(None);
        older["features"] = json!(["host.v1"]);
        for (answer, state) in [
            (Err(BackendHubError::Unsupported), HostPhones::NeedsUpdate),
            (Ok(older), HostPhones::NeedsUpdate),
            // A muted agent would alert from there.
            (Ok(host_without_mutes()), HostPhones::NeedsUpdate),
            (Ok(host_at("absent", false, link(false))), HostPhones::Off),
            (Ok(host_at("copied", true, link(false))), HostPhones::Off),
            (
                Ok(host_at("hosted", false, link(true))),
                HostPhones::PairsInItsApp,
            ),
            (
                Ok(host_at("copied", false, link(false))),
                HostPhones::PairsInItsApp,
            ),
        ] {
            let script = ScriptedBackend::default().then("phone_hub.status", answer);
            assert_eq!(HostHub(&script).phones().await, Ok(state));
            assert_eq!(script.operations(), ["phone_hub.status"]);
        }

        let phone = json!({ "device_id": "device_1", "label": "Pixel" });
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_at("hosted", true, link(true))))
            .then("phone_hub.devices", Ok(json!({ "devices": [phone] })));
        assert_eq!(
            HostHub(&script).phones().await,
            Ok(HostPhones::On {
                devices: vec![serde_json::from_value(phone).unwrap()]
            })
        );

        // A state only a later backend has says nothing of its phones.
        let script = ScriptedBackend::default().then(
            "phone_hub.status",
            Ok(host_at("a later state", false, link(false))),
        );
        assert!(HostHub(&script).phones().await.is_err());
        assert_eq!(script.operations(), ["phone_hub.status"]);

        // Whose hub a broken home held is not known, and it is never shown as
        // one without phones.
        let broken = BackendHubError::Failed {
            code: "phone_hub_identity_broken".into(),
            message: "broken".into(),
        };
        let script = ScriptedBackend::default()
            .then(
                "phone_hub.status",
                Ok(host_at("broken", false, link(false))),
            )
            .then("phone_hub.devices", Err(broken.clone()));
        assert_eq!(HostHub(&script).phones().await, Err(broken));
    }

    fn account() -> HostAccount {
        HostAccount {
            machine: HostMachine {
                user: "dure_runner".into(),
                host_key_fingerprints: vec![format!("SHA256:{}", "K".repeat(43))],
            },
            address: "build.example.test".into(),
        }
    }

    fn pairing() -> HostPairingRequest {
        HostPairingRequest {
            profile_id: "build".into(),
            device_label: "Phone".into(),
            host_label: Some("Build box".into()),
            relay_endpoint: "relay.example:8787".into(),
            drawn_by: Some(format!("SHA256:{}", "L".repeat(43))),
        }
    }

    async fn offered(script: &ScriptedBackend) -> Result<PairingOffer, HostHubFailure> {
        let turns = HostTurns::default();
        turns.note("build", choices());
        HostHub(script)
            .pairing_offer(account(), pairing(), &turns)
            .await
    }

    /// Why no code was drawn. The offer itself is never printed: it holds a
    /// credential.
    async fn refused(script: &ScriptedBackend) -> HostHubFailure {
        offered(script).await.err().expect("no code is drawn")
    }

    /// The Host as it is turned on, up to the choices it is told.
    fn turned_on() -> ScriptedBackend {
        ScriptedBackend::default()
            .then(
                "phone_hub.status",
                Ok(host_at("absent", false, link(false))),
            )
            .then("phone_hub.enable", Ok(host_at("hosted", true, link(false))))
    }

    /// The code is the Host's, and names the account this computer reached it
    /// as, this computer, and the person's name for the Host. The Host hears
    /// the person's choices first: no phone is paired where what they turned off
    /// would still alert.
    #[tokio::test]
    async fn a_phone_pairs_with_the_host_by_its_own_code() {
        let fingerprint = format!("SHA256:{}", "H".repeat(43));
        let script = turned_on()
            .then("phone_hub.alert_rules", Ok(json!({ "schemaVersion": 1 })))
            .then("phone_hub.status", Ok(host_at("hosted", true, link(false))))
            .then("phone_hub.status", Ok(host_at("hosted", true, link(true))))
            .then(
                "phone_hub.draw_code",
                Ok(json!({
                    "deviceId": "device_1", "secret": "S".repeat(43), "serverId": "server-9",
                    "fingerprint": fingerprint, "relayEndpoint": "relay.kept:8787",
                    "boxLabel": "What the Host calls itself", "redeemableForMs": 300_000,
                })),
            );
        let offer = offered(&script).await.unwrap();

        assert_eq!(offer.device_id, "device_1");
        assert_eq!(offer.redeemable_for_ms, 300_000);
        assert!(offer.payload.starts_with("dure-hub:5?"));
        let read = dure_phone_hub::pairing::decode(&offer.payload).expect("the phone reads it");
        assert_eq!(read.box_label, "Build box");
        assert_eq!(read.fingerprint, fingerprint);
        assert_eq!(
            (read.relay_endpoint.as_deref(), read.server_id.as_deref()),
            (Some("relay.kept:8787"), Some("server-9")),
            "the relay the Host registered with"
        );
        assert!(!read.server_key_v1);
        assert_eq!(read.direct_pairing_payload, None);
        assert_eq!(read.host.machine, Some(account().machine));
        assert_eq!(read.host.drawn_by, pairing().drawn_by);

        let asked = script.asked.lock().unwrap();
        assert_eq!(
            asked[1].1,
            json!({ "schemaVersion": 1, "relayEndpoint": "relay.example:8787", "host": true })
        );
        assert_eq!(asked[2].0, "phone_hub.alert_rules");
        assert_eq!(asked[2].1["agentMessages"], false);
    }

    /// Pairing takes a while before it tells the Host anything. What the person
    /// changes meanwhile holds there too, although the window already counts that
    /// choice as told.
    #[tokio::test]
    async fn a_choice_made_while_a_phone_pairs_is_the_one_the_host_hears() {
        struct ChoosesMeanwhile<'a>(&'a ScriptedBackend, &'a HostTurns);
        impl PhoneHubRequests for ChoosesMeanwhile<'_> {
            async fn request(
                &self,
                operation: &'static str,
                body: Value,
            ) -> Result<Value, BackendHubError> {
                if operation == "phone_hub.enable" {
                    self.1.note("build", choice("newer"));
                }
                self.0.request(operation, body).await
            }
        }
        let script = turned_on().then("phone_hub.alert_rules", Err(BackendHubError::NotHosted));
        let turns = HostTurns::default();
        turns.note("build", choices());
        let hub = HostHub(ChoosesMeanwhile(&script, &turns));
        let offer = hub.pairing_offer(account(), pairing(), &turns).await;
        assert!(offer.is_err());
        let asked = script.asked.lock().unwrap();
        assert_eq!(asked[2].1["agentMessages"], true);
    }

    /// No code is drawn on a Host that doesn't know the person's choices, and
    /// an older one is not even turned on.
    #[tokio::test]
    async fn no_code_is_drawn_where_the_host_is_not_ready_for_a_phone() {
        let untold = turned_on().then("phone_hub.alert_rules", Err(BackendHubError::NotHosted));
        assert_eq!(refused(&untold).await.code, "phone_hub_not_hosted");

        let mut older = host_status(None);
        older["features"] = json!(["host.v1"]);
        let older = ScriptedBackend::default().then("phone_hub.status", Ok(older));
        assert_eq!(refused(&older).await.code, "phone_hub_unsupported");
        assert_eq!(older.operations(), ["phone_hub.status"]);
    }

    /// What keeps a Host's backend from hosting is for the app on that computer.
    /// This one drops it: what it passes on is as from a Host that gave none.
    #[tokio::test]
    async fn what_keeps_a_host_from_hosting_goes_no_further_than_this_app() {
        use dure_phone_hub::app_host::CannotHost;
        let told = BackendHubError::CannotHost(CannotHost::Lock {
            file: "/home/dure_runner/.dure/phone-hub.lock".into(),
            reason: "Permission denied".into(),
        });
        let plain = HostHubFailure::from(BackendHubError::NotHosted);
        let asked = || ScriptedBackend::default().then("phone_hub.status", Err(told.clone()));
        let listed = HostHub(&asked()).phones().await.unwrap_err();
        assert_eq!(listed.to_string(), plain.message);
        assert_eq!(HostHubFailure::from(listed), plain);
        assert_eq!(refused(&asked()).await, plain);
    }

    /// A phone of an app's hub has keys on servers too, which only that app
    /// takes back, so it is not removed past the app.
    #[tokio::test]
    async fn only_the_host_s_own_hub_loses_a_phone_or_a_code() {
        for answer in [
            Ok(host_at("hosted", false, link(true))),
            Err(BackendHubError::Unsupported),
        ] {
            let script = ScriptedBackend::default()
                .then("phone_hub.status", answer.clone())
                .then("phone_hub.status", answer);
            assert!(HostHub(&script).remove_phone("device_1").await.is_err());
            assert!(HostHub(&script).withdraw_code("device_1").await.is_err());
            assert_eq!(
                script.operations(),
                ["phone_hub.status", "phone_hub.status"]
            );
        }
        for own in [host_at("hosted", true, link(true)), host_without_mutes()] {
            let script = ScriptedBackend::default()
                .then("phone_hub.status", Ok(own))
                .then("phone_hub.revoke", Ok(json!({ "revoked": true })));
            assert_eq!(HostHub(&script).remove_phone("device_1").await, Ok(true));
        }
    }

    #[tokio::test]
    async fn an_answer_about_a_phone_is_signed_for_the_hosts_own_hub() {
        let answer = |server_id: String| async move {
            assert_eq!(server_id, "server-1");
            Ok(SignedAnswer {
                at_ms: 7,
                key: "key".into(),
                signature: "signature".into(),
            })
        };
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_at("hosted", true, link(true))))
            .then("phone_hub.phone_answers", Ok(json!({ "schemaVersion": 1 })));
        let told = HostHub(&script)
            .decide_answers("device_1", true, answer)
            .await;
        assert_eq!(told, Ok(()));
        assert_eq!(
            script.asked.lock().unwrap()[1].1,
            json!({
                "schemaVersion": 1,
                "deviceId": "device_1",
                "allow": true,
                "atMs": 7,
                "key": "key",
                "signature": "signature",
            })
        );
        // A hub that is an app's is told nothing, and nothing is signed for it.
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_at("hosted", false, link(true))));
        let refused = HostHub(&script)
            .decide_answers("device_1", true, |_| async { panic!("signed") })
            .await;
        assert_eq!(refused.unwrap_err().code, "host_hub_not_its_own");
        // Not signed, nothing is sent.
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_at("hosted", true, link(true))));
        let unpinned = HostHubFailure::new("backend_scope_mismatch", "");
        let refused = HostHub(&script)
            .decide_answers("device_1", true, |_| async { Err(unpinned) })
            .await;
        assert_eq!(refused.unwrap_err().code, "backend_scope_mismatch");
        assert_eq!(script.operations(), ["phone_hub.status"]);
    }

    /// Its hub's trouble doesn't keep the backend's ID from being pinned.
    #[tokio::test]
    async fn a_host_goes_by_its_backends_id_and_its_hubs() {
        let backend = (server_ids::BACKEND, "data".to_owned());
        let phones = (server_ids::PHONES, "server-1".to_owned());
        let hosted = || Ok(host_at("hosted", true, link(true)));
        let broken = || Err(BackendHubError::failed("phone_hub_identity_broken", ""));
        let scope = || Ok(json!({ "schemaVersion": 1, "scopeId": "data" }));
        for (scope, status, pinned, whole) in [
            (
                scope(),
                hosted(),
                vec![backend.clone(), phones.clone()],
                true,
            ),
            (scope(), broken(), vec![backend], false),
            (
                Err(BackendHubError::Unsupported),
                hosted(),
                vec![phones],
                true,
            ),
        ] {
            let script = ScriptedBackend::default()
                .then("backend.scope", scope)
                .then("phone_hub.status", status);
            let seen = Mutex::new(Vec::new());
            let each = |id| {
                seen.lock().unwrap().push(id);
                Ok(())
            };
            assert_eq!(HostHub(&script).each_id(each).await.is_ok(), whole);
            assert_eq!(seen.into_inner().unwrap(), pinned);
        }
    }

    /// The Dure app runs on that machine: its hub is the app's.
    #[tokio::test]
    async fn a_host_whose_app_pairs_its_phones_says_so() {
        let refusal = BackendHubError::Failed {
            code: "phone_hub_home_used_by_app".into(),
            message: "used by an app".into(),
        };
        let script = ScriptedBackend::default()
            .then(
                "phone_hub.status",
                Ok(host_at("absent", false, link(false))),
            )
            .then("phone_hub.enable", Err(refusal));
        assert_eq!(refused(&script).await.code, "phone_hub_home_used_by_app");
    }
}
