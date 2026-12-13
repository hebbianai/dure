//! The phones paired with this app: pairing, the device list, revoking and
//! alerts (#1246, design v2 4.5).
//!
//! Each is one flow, whichever hub serves the phones. The hub this app hosts
//! and the hub its Dure backend hosts are two [`PhoneHost`]s, and the route the
//! host task publishes picks one ([`serving`]). So the order that keeps a
//! phone's grants in step stays in one place: the SSH invite is started after
//! the hub registers the phone and rolled back with it, and a phone's server
//! keys are removed before its hub token.

use super::backend_hub::{BackendHub, PhoneHubRequests};
use crate::mobile_pairing::PairingRevokeFailure;
use dure_phone_hub::app_host::Route;
use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::identity::DeviceToken;
use dure_phone_hub::pairing;
use dure_phone_hub::push::PushEvent;
use dure_phone_hub::relay_dial::RelayStatus;
use serde::Serialize;
use std::future::Future;
use std::time::Duration;

pub(super) const DEFAULT_RELAY_ENDPOINT: &str = "dure-relay.fly.dev:8787";
const RELAY_REGISTRATION_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(50);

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
    fn register(&self, label: String) -> impl Future<Output = Result<Registration, String>> + Send;
    /// Remove a phone and close its connections; `false` when it was not
    /// paired.
    fn revoke(&self, device_id: &str) -> impl Future<Output = Result<bool, String>> + Send;
    fn devices(&self) -> impl Future<Output = Result<Vec<PairedDevice>, String>> + Send;
    fn alert(
        &self,
        event: PushEvent,
        provider: Option<&str>,
    ) -> impl Future<Output = Result<(), String>> + Send;
}

/// A phone a hub has just registered.
pub(super) struct Registration {
    pub device: DeviceToken,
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
    /// Remove the device's keys from every server. The servers it could not
    /// reach are returned, and with `forget_unreachable` their records go too.
    fn revoke(
        &self,
        device_id: &str,
        forget_unreachable: bool,
    ) -> impl Future<Output = Result<Vec<PairingRevokeFailure>, String>> + Send;
}

/// The two hubs a route can pick, and the SSH side every pairing shares.
/// The app's are [`AppHubs`]; tests script them.
pub(super) trait Hubs: Sync {
    fn in_app(&self) -> impl PhoneHost + '_;
    fn backend(&self) -> Result<impl PhoneHost + '_, String>;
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
    /// It holds the device token: never log it.
    pub payload: String,
    /// The device just registered. The screen removes it with this id when
    /// the person closes the window without scanning.
    pub device_id: String,
}

pub(super) struct PairingRequest {
    pub device_label: String,
    pub advertised_address: String,
    pub relay_endpoint: String,
}

/// The outcome of removing a device. While a server still holds its keys,
/// the hub token and the retry record stay.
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

pub(super) async fn devices(
    hubs: &impl Hubs,
    route: Route,
) -> Result<Vec<PairedDevice>, String> {
    on_route!(hubs, route, |host| PhoneHost::devices(host).await)
}

pub(super) async fn revoke_device(
    hubs: &impl Hubs,
    route: Route,
    device_id: &str,
    forget_unreachable: bool,
) -> Result<HubDeviceRevokeOutcome, String> {
    on_route!(hubs, route, |host| {
        revoke(host, &hubs.invites(), device_id, forget_unreachable).await
    })
}

/// Send one agent's alert to the phones. A failed alert, and one raised
/// while the phone connection moves, is logged and dropped: nobody waits on
/// it, and the next alert goes on as usual.
pub(super) async fn alert(
    hubs: &impl Hubs,
    route: Route,
    event: PushEvent,
    provider: Option<&str>,
) {
    let sent: Result<(), String> = async {
        on_route!(hubs, route, |host| PhoneHost::alert(host, event, provider)
            .await)
    }
    .await;
    if let Err(error) = sent {
        eprintln!("[hub] A phone alert was not sent: {error}");
    }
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

    // The hub registers the device first. Its id names this pairing, and the
    // SSH invite records the same id, so one removal later reaches both.
    let registration = host.register(request.device_label).await?;
    let device_id = registration.device.device_id.clone();
    let direct = match invites.start(&address, &device_id).await {
        Ok(payload) => payload,
        Err(error) => {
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
        &registration.fingerprint,
        &registration.device,
        &registration.box_label,
        relay
            .as_ref()
            .map(|(endpoint, server_id)| (endpoint.as_str(), server_id.as_str())),
        &direct,
    );
    Ok(PairingOffer {
        payload: pairing::encode(&offer),
        device_id,
    })
}

async fn registered(host: &impl PhoneHost) -> Result<RelayStatus, String> {
    let deadline = tokio::time::Instant::now() + RELAY_REGISTRATION_TIMEOUT;
    loop {
        let relay = host.relay().await?;
        if relay.registered {
            return Ok(relay);
        }
        if let Some(detail) = relay.detail.as_deref() {
            return Err(format!("Could not register with the relay: {detail}"));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(
                "Relay registration timed out. Check the network and try again".to_string(),
            );
        }
        // ponytail: one pairing action waits on one relay; add a notification
        // channel only if concurrent pairing becomes a measured requirement.
        tokio::time::sleep(RELAY_STATUS_POLL_INTERVAL).await;
    }
}

/// Remove a device: its keys on the person's servers first. In the other
/// order a failure would leave only the name gone and the servers' forced
/// command keys live, with nothing on this computer left to name them. On a
/// failure nothing is removed, and the same button works once the server is
/// back.
async fn revoke(
    host: &impl PhoneHost,
    invites: &impl SshInvites,
    device_id: &str,
    forget_unreachable: bool,
) -> Result<HubDeviceRevokeOutcome, String> {
    let failures = invites.revoke(device_id, forget_unreachable).await?;
    if !failures.is_empty() && !forget_unreachable {
        return Ok(HubDeviceRevokeOutcome {
            revoked: false,
            failures,
        });
    }
    let revoked = host.revoke(device_id).await?;
    Ok(HubDeviceRevokeOutcome { revoked, failures })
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

    async fn register(&self, label: String) -> Result<Registration, String> {
        let pairing = self.pair(&label).await.map_err(|error| error.to_string())?;
        Ok(Registration {
            device: DeviceToken {
                device_id: pairing.device_id,
                label,
                token: pairing.token,
                push: None,
                registered: false,
            },
            fingerprint: pairing.fingerprint,
            box_label: pairing.box_label,
        })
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

    async fn alert(&self, event: PushEvent, provider: Option<&str>) -> Result<(), String> {
        BackendHub::alert(self, &event, provider)
            .await
            .map_err(|error| error.to_string())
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

    fn invites(&self) -> impl SshInvites + '_ {
        AppInvites(self.0.clone())
    }
}

struct AppInvites(tauri::AppHandle);

impl SshInvites for AppInvites {
    async fn start(&self, address: &str, device_id: &str) -> Result<String, String> {
        crate::mobile_pairing::mobile_pairing_start(
            self.0.clone(),
            crate::mobile_pairing::PairingStartRequest {
                address: address.to_string(),
                port: 0,
                ttl_seconds: 300,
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
}

#[cfg(test)]
#[path = "phones_tests.rs"]
mod tests;
