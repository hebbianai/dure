//! The phones paired with this app: pairing, the device list, revoking and
//! alerts (#1246, design v2 4.5).
//!
//! Each is one flow, whichever hub serves the phones. The hub this app hosts
//! and the hub its Dure backend hosts are two [`PhoneHost`]s, and the route the
//! host task publishes picks one ([`serving`]). So the order that keeps a
//! phone's grants in step stays in one place: the SSH invite is started after
//! the hub names the phone's device and rolled back with it, and a phone's
//! server keys are removed before its hub token.
//!
//! # Two kinds of code
//!
//! A one-time code registers the phone that redeems it (`pairing_codes.rs` in
//! `dure-phone-hub`). Phone apps from before them need the other kind, which
//! holds the token of a device registered when the code is drawn. It is also
//! what a backend from before them draws. It goes once the phone release that
//! redeems codes is out (#1407).

use super::backend_hub::{BackendHub, BackendPairing, PhoneHubRequests};
use super::host_hub::{HostHub, OnHost};
use super::open_codes::OpenCodes;
use crate::mobile_pairing::PairingRevokeFailure;
use dure_hub_protocol::push::{PushId, PushKind};
use dure_hub_protocol::redemption::KnownAs;
use dure_phone_hub::app_host::Route;
use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::pairing::{self, OfferGrant};
use dure_phone_hub::pairing_codes::{CODE_LIFETIME, Withdrawal};
use dure_phone_hub::push::{PushEvent, ServiceInUse};
use dure_phone_hub::relay_dial::RelayStatus;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::task::Poll;
use std::time::Duration;

pub(super) const DEFAULT_RELAY_ENDPOINT: &str = "dure-relay.fly.dev:8787";
const RELAY_REGISTRATION_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long a Host has to say whether a phone has an alert from it. Past it
/// this computer sends its own: a duplicate is better than a missed approval.
const HOST_TOLD_WITHIN: Duration = Duration::from_secs(2);
/// How long a removal waits for the servers it asks, all at once. One that is off
/// fails sooner and says why. A request to a server's backend may take minutes,
/// so one that is reached and hangs would hold the removal up that long.
pub(super) const SERVERS_LEFT_WITHIN: Duration = Duration::from_secs(20);

pub(super) const NO_ADDRESS: &str =
    "Could not find a network address the phone can use to reach this computer";
const MOVING: &str = "The phone connection is moving to the Dure backend. Try again in a moment";

/// A hub that serves this app's phones.
pub(super) trait PhoneHost: Send + Sync {
    /// The address and port a pairing QR names. The hub this app hosts
    /// starts its listener on `advertised` first if it is off. The backend's
    /// hub has no listener, and phones only ever dial the relay, so its QR
    /// names `advertised` with port 0.
    fn endpoint(
        &self,
        advertised: &str,
    ) -> impl Future<Output = Result<(String, u16), String>> + Send;
    fn relay(&self) -> impl Future<Output = Result<RelayStatus, String>> + Send;
    /// Register with `endpoint` again. It drops every phone for a moment.
    fn dial_relay(&self, endpoint: &str) -> impl Future<Output = Result<(), String>> + Send;
    /// Register a phone now and return its token.
    fn register(&self, label: String) -> impl Future<Output = Result<Granted, String>> + Send;
    /// Draw a one-time code. `None` when this hub cannot.
    fn draw_code(
        &self,
        label: String,
    ) -> impl Future<Output = Result<Option<Granted>, String>> + Send;
    /// Take back the one-time code drawn for `device_id`, unless a phone has
    /// redeemed it.
    fn withdraw_code(
        &self,
        device_id: &str,
    ) -> impl Future<Output = Result<Withdrawal, String>> + Send;
    /// Remove a phone and close its connections, or take back the code drawn
    /// for it; `false` when there was neither.
    fn revoke(&self, device_id: &str) -> impl Future<Output = Result<bool, String>> + Send;
    fn devices(&self) -> impl Future<Output = Result<Vec<PairedDevice>, String>> + Send;
    /// The certificate its phones pin, by fingerprint. None while it has none.
    fn certificate(&self) -> impl Future<Output = Result<Option<String>, String>> + Send;
    /// Alert the phones, but those in `told_by_host`, by device id.
    fn alert(
        &self,
        event: PushEvent,
        provider: Option<&str>,
        told_by_host: &[String],
    ) -> impl Future<Output = Result<(), String>> + Send;
    /// The push service its alerts go to now. None when it does not say,
    /// as a backend from before #660.
    fn push_service_in_use(
        &self,
    ) -> impl Future<Output = Result<Option<ServiceInUse>, String>> + Send;
    /// Whether phones can reach it now: it ends a moment after its last phone,
    /// and pairing one turns it on (#2485).
    fn is_on(&self) -> impl Future<Output = Result<bool, String>> + Send;
}

/// What a hub lets one phone in with.
pub(super) struct Granted {
    /// The phone's device: registered already, or once it redeems the code.
    pub device_id: String,
    pub grant: OfferGrant,
    /// How long the hub takes a one-time code from now. None for a token.
    pub redeemable_for: Option<Duration>,
    /// The certificate the phone pins.
    pub fingerprint: String,
    pub box_label: String,
}

/// The SSH side of a pairing: a phone gets keys on the person's servers too,
/// under the same device id.
pub(super) trait SshInvites: Sync {
    /// Start the invite and return its payload for the QR.
    fn start(
        &self,
        address: &str,
        device_id: &str,
    ) -> impl Future<Output = Result<String, String>> + Send;
    /// Remove the keys of the device's phone from every server. The servers it
    /// could not reach are returned, and with `forget_unreachable` their
    /// records go too.
    fn revoke(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> impl Future<Output = Result<Vec<PairingRevokeFailure>, String>> + Send;
    /// Take back the device's invite: end it if it still waits, and remove the
    /// keys it gave. What another device of the same phone has stays. The
    /// servers it could not reach are returned, as from [`Self::revoke`].
    fn take_back(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> impl Future<Output = Result<Vec<PairingRevokeFailure>, String>> + Send;
    /// Write down that a one-time code was drawn for the device, before its
    /// invite starts ([`OpenCodes`]).
    fn open_code(&self, device_id: &str) -> Result<(), String>;
    /// The code is settled: a phone redeemed it, or its invite is taken back.
    fn close_code(&self, device_id: &str) -> Result<(), String>;
}

/// The two hubs a route can pick, the Hosts' own hubs, and the SSH side every
/// pairing shares. The app's are [`AppHubs`]; tests script them.
pub(super) trait Hubs: Sync {
    fn in_app(&self) -> impl PhoneHost + '_;
    fn backend(&self) -> Result<impl PhoneHost + '_, String>;
    /// The hub of the Host the backend profile `profile_id` reaches.
    fn host(&self, profile_id: &str) -> HostHub<impl PhoneHubRequests + '_>;
    fn invites(&self) -> impl SshInvites + '_;
}

/// Which hub serves the phones on a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Serving {
    InApp,
    Backend,
}

/// The one place a route picks a hub. While the identity moves, neither
/// serves: a pairing, a revoke or an alert then would write to the home it
/// is leaving, or reach a hub that has not started.
fn serving(route: Route) -> Result<Serving, &'static str> {
    match route {
        Route::InApp => Ok(Serving::InApp),
        Route::Backend => Ok(Serving::Backend),
        Route::Moving => Err(MOVING),
    }
}

/// Run `$body` with `$host` bound to the hub [`serving`] picks for `$route`.
/// `$body` calls [`PhoneHost`] methods by the trait's name: `BackendHub`'s
/// own methods of the same names answer its typed errors.
macro_rules! on_route {
    ($hubs:expr, $route:expr, |$host:ident| $body:expr) => {
        match serving($route) {
            Ok(Serving::InApp) => {
                let $host = &$hubs.in_app();
                $body
            }
            Ok(Serving::Backend) => {
                let $host = &$hubs.backend()?;
                $body
            }
            Err(refusal) => Err(refusal.to_string()),
        }
    };
}

/// What the screen turns into a QR.
#[derive(Serialize)]
pub struct PairingOffer {
    /// The string the QR is made from. It goes to `mobile_pairing_qr` as is.
    ///
    /// It holds a credential: never log it.
    pub payload: String,
    /// The phone's device. The screen removes it, or takes the code back, with
    /// this id. Until a phone redeems a one-time code it is not on the list.
    pub device_id: String,
    /// How long a one-time code is good for. Absent for the other kind, whose
    /// device is on the list already.
    pub redeemable_for_ms: Option<u64>,
}

pub(super) struct PairingRequest {
    pub device_label: String,
    pub advertised_address: String,
    pub relay_endpoint: String,
    /// Draw a one-time code if the hub can.
    pub one_time: bool,
}

/// What became of a code the screen took back.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CodeWithdrawal {
    pub outcome: Withdrawal,
    /// Servers that may still hold a key from the code's SSH invite.
    pub failures: Vec<PairingRevokeFailure>,
}

/// The outcome of removing a device. While a server still holds its keys or
/// its own hub still holds the phone, the hub token and the retry record stay.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubDeviceRevokeOutcome {
    pub revoked: bool,
    pub failures: Vec<PairingRevokeFailure>,
}

pub(super) async fn pairing_offer(
    hubs: &impl Hubs,
    route: Route,
    request: PairingRequest,
) -> Result<PairingOffer, String> {
    on_route!(hubs, route, |host| offer(host, &hubs.invites(), request)
        .await)
}

/// Take back the one-time code drawn for `device_id`, unless a phone has
/// redeemed it: drawing another code must never remove a phone. Its SSH invite
/// is [`settle_code`]'s.
pub(super) async fn withdraw_code(
    hubs: &impl Hubs,
    route: Route,
    device_id: &str,
) -> Result<Withdrawal, String> {
    on_route!(hubs, route, |host| PhoneHost::withdraw_code(
        host, device_id
    )
    .await)
}

/// Settle the SSH side of a code [`withdraw_code`] answered for.
///
/// The SSH invite in the same QR works without the code. Whoever used only the
/// invite has keys on the person's servers and is on no list, so a code nobody
/// redeemed, also one the hub has dropped since, takes those keys back. The
/// answer is final, so this needs no route, and a server that is off holds up
/// nothing else.
pub(super) async fn settle_code(
    invites: &impl SshInvites,
    device_id: &str,
    outcome: Withdrawal,
    forget_unreachable: bool,
) -> Result<CodeWithdrawal, String> {
    let failures = match outcome {
        Withdrawal::Redeemed => Vec::new(),
        Withdrawal::Withdrawn | Withdrawal::Gone => {
            invites.take_back(device_id, forget_unreachable).await?
        }
    };
    if failures.is_empty() || forget_unreachable {
        invites.close_code(device_id)?;
    } else {
        eprintln!(
            "[hub] An unused pairing code's SSH keys stay on {} server(s)",
            failures.len()
        );
    }
    Ok(CodeWithdrawal { outcome, failures })
}

/// The longest wait between two tries to take a code back. Each one asks every
/// server the invite reached, and one of them may be gone for good.
const LONGEST_TAKE_BACK_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Take a code back with `attempt` after `wait`, and then `again` and again,
/// more and more rarely, until nothing of it is left. The screen does it sooner
/// when it can; a window that went away, a hub that did not answer and a server
/// that is off are all made good here.
pub(super) async fn take_back_until_done<F>(
    wait: Duration,
    mut again: Duration,
    attempt: impl Fn() -> F,
) where
    F: Future<Output = Result<CodeWithdrawal, String>>,
{
    tokio::time::sleep(wait).await;
    loop {
        match attempt().await {
            Ok(taken) if taken.failures.is_empty() => return,
            Ok(_) => {}
            Err(error) => eprintln!("[hub] Could not take back a pairing code: {error}"),
        }
        tokio::time::sleep(again).await;
        again = (again * 2).min(LONGEST_TAKE_BACK_WAIT);
    }
}

pub(super) async fn devices(
    hubs: &impl Hubs,
    route: Route,
) -> Result<Vec<PairedDevice>, String> {
    on_route!(hubs, route, |host| PhoneHost::devices(host).await)
}

/// Remove a device from this computer. `left` are the servers that may still let
/// it in ([`leave_servers`]).
pub(super) async fn revoke_device(
    hubs: &impl Hubs,
    route: Route,
    device_id: &str,
    left: Vec<PairingRevokeFailure>,
    forget_unreachable: bool,
) -> Result<HubDeviceRevokeOutcome, String> {
    on_route!(hubs, route, |host| {
        revoke(host, &hubs.invites(), device_id, left, forget_unreachable).await
    })
}

/// A server whose own hub may hold a phone of this computer too (#2247).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskedServer {
    /// The backend profile that reaches it.
    profile_id: String,
    /// The person's name for it.
    name: String,
    /// Something says that it holds the phone: its list when that was last read,
    /// or the phone. One that nothing is known of is asked too, and holds
    /// nothing up if it can't answer.
    holds: bool,
    /// The phone's id there, as the phone says.
    held_as: Option<String>,
}

/// Remove the phone `device_id` of this computer, `computer` by its
/// certificate, from each of `servers`, and return those that may still let it
/// in. A server removes only what it has on record as this phone of this
/// computer: the phone's own word never costs another one its pairing.
///
/// They are asked together, each has `within` to answer, and they need no route:
/// one that is off holds up the person who waits for it, and no other phone.
pub(super) async fn leave_servers(
    hubs: &impl Hubs,
    computer: Option<&str>,
    device_id: &str,
    servers: &[AskedServer],
    within: Duration,
) -> Vec<PairingRevokeFailure> {
    // A computer without one never drew a server's code.
    let Some(computer) = computer else {
        return Vec::new();
    };
    let phone = KnownAs {
        computer: computer.to_owned(),
        device_id: device_id.to_owned(),
    };
    let phone = &phone;
    let asks = servers.iter().map(|server| async move {
        let host = hubs.host(&server.profile_id);
        let asked = host.forget(phone, server.held_as.as_deref());
        let failure = match tokio::time::timeout(within, asked).await {
            Ok(answer) => answer.err()?.to_string(),
            Err(_) => format!("No answer within {} seconds", within.as_secs()),
        };
        if !server.holds {
            eprintln!("[hub] Could not ask a server about a removed phone: {failure}");
            return None;
        }
        Some(PairingRevokeFailure {
            name: server.name.clone(),
            failure,
        })
    });
    together(asks).await.into_iter().flatten().collect()
}

/// Run `asks` at the same time and answer them in their order.
async fn together<F: Future>(asks: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut asks: Vec<_> = asks.map(|ask| (Box::pin(ask), None)).collect();
    std::future::poll_fn(|context| {
        let mut waits = false;
        for (ask, answer) in asks.iter_mut().filter(|(_, answer)| answer.is_none()) {
            match ask.as_mut().poll(context) {
                Poll::Ready(value) => *answer = Some(value),
                Poll::Pending => waits = true,
            }
        }
        if waits {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    asks.into_iter().filter_map(|(_, answer)| answer).collect()
}

/// The certificate of the hub that serves this app's phones: who a phone says
/// it is here when it redeems a Host's code (#2247). None while there is none.
pub(super) async fn certificate(
    hubs: &impl Hubs,
    route: Route,
) -> Result<Option<String>, String> {
    on_route!(hubs, route, |host| PhoneHost::certificate(host).await)
}

/// The push service the serving hub's alerts go to, for Settings.
pub(super) async fn push_service_in_use(
    hubs: &impl Hubs,
    route: Route,
) -> Result<Option<ServiceInUse>, String> {
    on_route!(hubs, route, |host| PhoneHost::push_service_in_use(host).await)
}

/// Whether the phone connection is on, for Settings.
pub(super) async fn connection_on(hubs: &impl Hubs, route: Route) -> Result<bool, String> {
    on_route!(hubs, route, |host| PhoneHost::is_on(host).await)
}

/// Send one agent's alert to the phones, but those that have it from the Host
/// the agent runs on already ([`told_by_host`]). A failed alert, and one
/// raised while the phone connection moves, is logged and dropped: nobody
/// waits on it, and the next alert goes on as usual.
pub(super) async fn alert(
    hubs: &impl Hubs,
    route: Route,
    event: PushEvent,
    provider: Option<&str>,
    on_host: Option<&OnHost>,
) {
    let asked = AskedAlert {
        kind: event.kind(),
        event_id: event.event_id(),
        key: event.session_id().map(PushId::as_str),
    };
    let told = told_by_host(hubs, route, on_host, asked).await;
    let sent: Result<(), String> = async {
        on_route!(hubs, route, |host| PhoneHost::alert(
            host, event, provider, &told
        )
        .await)
    }
    .await;
    if let Err(error) = sent {
        eprintln!("[hub] A phone alert was not sent: {error}");
    }
}

/// The alert a Host is asked about.
pub(super) struct AskedAlert<'a> {
    pub kind: PushKind,
    /// The id both hubs give it.
    pub event_id: &'a str,
    /// The phones' key for the agent it is about.
    pub key: Option<&'a str>,
}

/// The phones that have `alert` from the phone hub of the Host its agent runs
/// on, by their device ids here (#2247).
///
/// Only a phone that said it holds that Host, and that takes such an alert
/// from here, is asked about, and the Host is not reached while there is none.
/// The Host answers for each by the id the phone has there. Without an answer
/// in time there are none, and the computer alerts them all.
pub(super) async fn told_by_host(
    hubs: &impl Hubs,
    route: Route,
    on_host: Option<&OnHost>,
    alert: AskedAlert<'_>,
) -> Vec<String> {
    let Some(on_host) = on_host else {
        return Vec::new();
    };
    let phones = devices(hubs, route).await.unwrap_or_default();
    let (here, there): (Vec<String>, Vec<String>) = phones
        .into_iter()
        .filter(|phone| phone.alerts.is_none_or(|alerts| alerts.may_take(alert.kind)))
        .filter_map(|phone| {
            let held = phone
                .held_hosts
                .into_iter()
                .find(|held| held.box_id == on_host.box_id)?;
            Some((phone.device_id, held.device_id))
        })
        .unzip();
    if there.is_empty() {
        return Vec::new();
    }
    let host = hubs.host(&on_host.profile_id);
    let asked = host.told(alert.event_id, alert.key, &there);
    let Ok(Ok(told)) = tokio::time::timeout(HOST_TOLD_WITHIN, asked).await else {
        return Vec::new();
    };
    here.into_iter()
        .zip(there)
        .filter(|(_, there)| told.contains(there))
        .map(|(here, _)| here)
        .collect()
}

/// One complete pairing offer. A QR is never returned before the relay
/// reaches the hub.
async fn offer(
    host: &impl PhoneHost,
    invites: &impl SshInvites,
    request: PairingRequest,
) -> Result<PairingOffer, String> {
    let (address, port) = host.endpoint(&request.advertised_address).await?;
    let relay_endpoint = match request.relay_endpoint.trim() {
        "" => DEFAULT_RELAY_ENDPOINT,
        endpoint => endpoint,
    };
    // Registering again drops every phone, so only when the link is not
    // already registering here.
    let relay = host.relay().await?;
    if !relay.running || relay.endpoint.as_deref() != Some(relay_endpoint) || relay.detail.is_some()
    {
        host.dial_relay(relay_endpoint).await?;
    }
    let relay = registered(host).await?;

    let drawn = if request.one_time {
        remove_abandoned(host, invites).await;
        host.draw_code(request.device_label.clone()).await?
    } else {
        None
    };
    // The hub names the device first. Its id names this pairing, and the SSH
    // invite records the same id, so one removal later reaches both.
    let granted = match drawn {
        Some(code) => code,
        None => host.register(request.device_label).await?,
    };
    let device_id = granted.device_id;
    let one_time = matches!(granted.grant, OfferGrant::Secret(_));
    let started = async {
        if one_time {
            invites.open_code(&device_id)?;
        }
        invites.start(&address, &device_id).await
    };
    let direct = match started.await {
        Ok(payload) => payload,
        Err(error) => {
            if one_time {
                // Nobody saw its QR. If this fails, the next start settles it.
                let _ = invites.close_code(&device_id);
            }
            // Without a QR nobody can use the device; left in the list it
            // would be a ghost the person has to remove.
            if let Err(cleanup) = host.revoke(&device_id).await {
                eprintln!("[hub] Could not remove the unused device again: {cleanup}");
            }
            return Err(error);
        }
    };
    let relay = match (relay.registered, relay.endpoint, relay.server_id) {
        (true, Some(endpoint), Some(server_id)) => Some((endpoint, server_id)),
        _ => None,
    };
    let offer = pairing::offer_for(
        &address,
        port,
        &granted.fingerprint,
        granted.grant,
        &granted.box_label,
        relay
            .as_ref()
            .map(|(endpoint, server_id)| (endpoint.as_str(), server_id.as_str())),
        &direct,
    );
    Ok(PairingOffer {
        payload: pairing::encode(&offer),
        device_id,
        redeemable_for_ms: granted
            .redeemable_for
            .map(|left| u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
    })
}

/// Remove the devices whose phone redeemed a code long ago and never came
/// back: the answer was lost and the phone gave up, so nobody holds the token.
/// A code can be drawn whether or not this works.
async fn remove_abandoned(host: &impl PhoneHost, invites: &impl SshInvites) {
    // Without a clock nothing is old.
    let now_ms = crate::dure_backend_transport::now_ms()
        .ok()
        .and_then(|now| u64::try_from(now).ok())
        .unwrap_or_default();
    let devices = match host.devices().await {
        Ok(devices) => devices,
        Err(error) => {
            eprintln!("[hub] Could not look for abandoned devices: {error}");
            return;
        }
    };
    for device in devices.iter().filter(|device| device.is_abandoned(now_ms)) {
        // Asked again just before: a phone back after a week may have
        // connected since the list was read.
        let still = host.devices().await.is_ok_and(|now| {
            now.iter()
                .any(|again| again.device_id == device.device_id && again.is_abandoned(now_ms))
        });
        if !still {
            continue;
        }
        // Only this pairing's keys: the phone may have paired again since,
        // under another device.
        let removed = match invites.take_back(&device.device_id, false).await {
            Ok(failures) if failures.is_empty() => host.revoke(&device.device_id).await.map(drop),
            Ok(failures) => Err(format!("{} server(s) keep its key", failures.len())),
            Err(error) => Err(error),
        };
        if let Err(error) = removed {
            eprintln!("[hub] Could not remove an abandoned device: {error}");
        }
    }
}

async fn registered(host: &impl PhoneHost) -> Result<RelayStatus, String> {
    registered_by(RELAY_STATUS_POLL_INTERVAL, LastFailure::IsNew, || {
        host.relay()
    })
    .await
}

/// What a relay link's last failure means to whoever waits for it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LastFailure {
    /// The link was started for this, so it failed now.
    IsNew,
    /// A link that ran already tries again by itself, and keeps saying why it
    /// failed before. That counts only when the time is up.
    MayBeOld,
}

/// Wait until the hub whose relay link `relay` reads has registered, reading
/// it again after each `pause`.
pub(super) async fn registered_by<F, E>(
    pause: Duration,
    last_failure: LastFailure,
    relay: impl Fn() -> F,
) -> Result<RelayStatus, E>
where
    F: Future<Output = Result<RelayStatus, E>>,
    E: From<String>,
{
    registered_within(RELAY_REGISTRATION_TIMEOUT, pause, last_failure, relay).await
}

async fn registered_within<F, E>(
    limit: Duration,
    pause: Duration,
    last_failure: LastFailure,
    relay: impl Fn() -> F,
) -> Result<RelayStatus, E>
where
    F: Future<Output = Result<RelayStatus, E>>,
    E: From<String>,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let relay = relay().await?;
        if relay.registered {
            return Ok(relay);
        }
        let late = tokio::time::Instant::now() >= deadline;
        if let Some(detail) = relay.detail.as_deref() {
            if late || last_failure == LastFailure::IsNew {
                return Err(format!("Could not register with the relay: {detail}").into());
            }
        }
        if late {
            return Err(
                "Relay registration timed out. Check the network and try again"
                    .to_string()
                    .into(),
            );
        }
        // ponytail: one pairing action waits on one relay; add a notification
        // channel only if concurrent pairing becomes a measured requirement.
        tokio::time::sleep(pause).await;
    }
}

/// Remove a device: what the person's servers hold of it first, its place at
/// their own hubs and its keys. In the other order a failure would leave only
/// the name gone and the servers' forced command keys live, with nothing on
/// this computer left to name them. While a server may let it in, also one in
/// `left`, it stays listed here, and the same button works once the server is
/// back.
async fn revoke(
    host: &impl PhoneHost,
    invites: &impl SshInvites,
    device_id: &str,
    left: Vec<PairingRevokeFailure>,
    forget_unreachable: bool,
) -> Result<HubDeviceRevokeOutcome, String> {
    let mut failures = left;
    failures.extend(invites.revoke(device_id, forget_unreachable).await?);
    if !failures.is_empty() && !forget_unreachable {
        return Ok(HubDeviceRevokeOutcome {
            revoked: false,
            failures,
        });
    }
    let revoked = host.revoke(device_id).await?;
    // Its invite may still wait, and nothing could name a key it gave now.
    match invites.take_back(device_id, false).await {
        Ok(left) if left.is_empty() => {}
        Ok(left) => eprintln!("[hub] {} server(s) keep a removed device's key", left.len()),
        Err(error) => eprintln!("[hub] Could not end a removed device's invite: {error}"),
    }
    Ok(HubDeviceRevokeOutcome { revoked, failures })
}

impl From<BackendPairing> for Granted {
    fn from(pairing: BackendPairing) -> Self {
        Self {
            device_id: pairing.device_id,
            redeemable_for: match pairing.grant {
                OfferGrant::Secret(_) => Some(
                    pairing
                        .redeemable_for_ms
                        .map_or(CODE_LIFETIME, Duration::from_millis),
                ),
                OfferGrant::Token(_) => None,
            },
            grant: pairing.grant,
            fingerprint: pairing.fingerprint,
            box_label: pairing.box_label,
        }
    }
}

impl<R: PhoneHubRequests> PhoneHost for BackendHub<R> {
    async fn endpoint(&self, advertised: &str) -> Result<(String, u16), String> {
        match advertised.trim() {
            "" => Err(NO_ADDRESS.to_string()),
            address => Ok((address.to_string(), 0)),
        }
    }

    async fn relay(&self) -> Result<RelayStatus, String> {
        self.status()
            .await
            .map(|status| status.relay)
            .map_err(|error| error.to_string())
    }

    async fn dial_relay(&self, endpoint: &str) -> Result<(), String> {
        self.enable(endpoint)
            .await
            .map(drop)
            .map_err(|error| error.to_string())
    }

    async fn register(&self, label: String) -> Result<Granted, String> {
        self.pair(&label)
            .await
            .map(Granted::from)
            .map_err(|error| error.to_string())
    }

    async fn draw_code(&self, label: String) -> Result<Option<Granted>, String> {
        BackendHub::draw_code(self, &label)
            .await
            .map(|code| code.map(Granted::from))
            .map_err(|error| error.to_string())
    }

    async fn withdraw_code(&self, device_id: &str) -> Result<Withdrawal, String> {
        BackendHub::withdraw_code(self, device_id)
            .await
            .map_err(|error| error.to_string())
    }

    async fn revoke(&self, device_id: &str) -> Result<bool, String> {
        BackendHub::revoke(self, device_id)
            .await
            .map_err(|error| error.to_string())
    }

    async fn devices(&self) -> Result<Vec<PairedDevice>, String> {
        BackendHub::devices(self)
            .await
            .map_err(|error| error.to_string())
    }

    async fn certificate(&self) -> Result<Option<String>, String> {
        BackendHub::certificate(self)
            .await
            .map_err(|error| error.to_string())
    }

    async fn alert(
        &self,
        event: PushEvent,
        provider: Option<&str>,
        told_by_host: &[String],
    ) -> Result<(), String> {
        BackendHub::alert(self, &event, provider, told_by_host)
            .await
            .map_err(|error| error.to_string())
    }

    async fn push_service_in_use(&self) -> Result<Option<ServiceInUse>, String> {
        self.status()
            .await
            .map(|status| status.push_service)
            .map_err(|error| error.to_string())
    }

    async fn is_on(&self) -> Result<bool, String> {
        self.relay().await.map(|relay| relay.running)
    }
}

/// This app's hubs, and the SSH invites its `hmux pair` starts and removes.
pub(super) struct AppHubs<'a>(pub &'a tauri::AppHandle);

impl Hubs for AppHubs<'_> {
    fn in_app(&self) -> impl PhoneHost + '_ {
        super::commands::InAppHub::new(self.0)
    }

    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        BackendHub::local(self.0)
    }

    fn host(&self, profile_id: &str) -> HostHub<impl PhoneHubRequests + '_> {
        HostHub::on(self.0, profile_id)
    }

    fn invites(&self) -> impl SshInvites + '_ {
        AppInvites(self.0.clone())
    }
}

pub(super) struct AppInvites(pub tauri::AppHandle);

impl SshInvites for AppInvites {
    async fn start(&self, address: &str, device_id: &str) -> Result<String, String> {
        crate::mobile_pairing::mobile_pairing_start(
            self.0.clone(),
            crate::mobile_pairing::PairingStartRequest {
                address: address.to_string(),
                port: 0,
                ttl_seconds: CODE_LIFETIME.as_secs(),
                inventory: None,
                remote_only: true,
                device_id: Some(device_id.to_string()),
            },
        )
        .await
        .map(|started| started.payload)
    }

    async fn revoke(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        let (app, device_id) = (self.0.clone(), device_id.to_string());
        // It reaches each server over SSH in turn.
        tauri::async_runtime::spawn_blocking(move || {
            crate::mobile_pairing::revoke_ssh_pairing(&app, &device_id, forget_unreachable)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    async fn take_back(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, String> {
        let (app, device_id) = (self.0.clone(), device_id.to_string());
        // As above.
        tauri::async_runtime::spawn_blocking(move || {
            crate::mobile_pairing::take_back_ssh_invite(&app, &device_id, forget_unreachable)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    fn open_code(&self, device_id: &str) -> Result<(), String> {
        open_codes(&self.0)?.add(device_id)
    }

    fn close_code(&self, device_id: &str) -> Result<(), String> {
        open_codes(&self.0)?.remove(device_id)
    }
}

/// The codes this app drew and has not settled.
pub(super) fn open_codes(app: &tauri::AppHandle) -> Result<OpenCodes, String> {
    Ok(OpenCodes::new(&super::commands::hub_root(app)?))
}

#[cfg(test)]
#[path = "phones_tests.rs"]
mod tests;
