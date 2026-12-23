//! What Settings asks of a full Host's own phone hub (#2247): its phones, a
//! code to pair one, taking a code back and removing a phone. Each is one
//! request or flow of [`HostHub`] over the Host's backend profile.

use super::backend_hub::BackendHubError;
use super::commands::{hub_root, shown_server_name, HubState};
use super::host;
use super::host_account::HostAccount;
use super::host_hub::{AlertChoices, HostHub, HostHubFailure, HostPairingRequest, HostPhones};
use super::phone_answers::{DrawnPhones, ListedPhone};
use super::phones::{self, PairingOffer, DEFAULT_RELAY_ENDPOINT};
use super::server_ids;
use dure_phone_hub::pairing_codes::Withdrawal;
use tauri::Manager as _;

/// The phone hub of the Host the backend profile `profile_id` reaches, as it
/// is now. Asking turns nothing on.
#[tauri::command]
pub async fn hub_host_phones(
    app: tauri::AppHandle,
    profile_id: String,
) -> Result<HostPhones<ListedPhone>, HostHubFailure> {
    let phones = HostHub::on(&app, &profile_id).phones().await?;
    let drawn = drawn_phones(&app)?;
    Ok(phones.listed_by(|devices| drawn.listed(devices)))
}

fn drawn_phones(app: &tauri::AppHandle) -> Result<DrawnPhones, HostHubFailure> {
    let app_data = hub_root(app).map_err(computer_not_ready)?;
    Ok(DrawnPhones::new(&app_data))
}

fn computer_not_ready(why: String) -> HostHubFailure {
    HostHubFailure::new("host_hub_computer_not_ready", why)
}

/// Draw a code a phone pairs with that Host by, turning its hub on first
/// where it is off. `host_label` is the person's name for the Host, and
/// `choices` what they chose to hear of its agents.
///
/// The code holds a credential: never log it.
#[tauri::command]
pub async fn hub_host_pairing_offer(
    app: tauri::AppHandle,
    profile_id: String,
    device_label: String,
    host_label: String,
    relay_endpoint: String,
    choices: AlertChoices,
) -> Result<PairingOffer, HostHubFailure> {
    let turns = &app.state::<HubState>().host_turns;
    // Now, not when the Host is told: the person may mute an agent meanwhile.
    turns.note(&profile_id, choices);
    let pairing = HostPairingRequest {
        device_label,
        host_label: shown_server_name(&host_label),
        relay_endpoint: match relay_endpoint.trim() {
            "" => DEFAULT_RELAY_ENDPOINT.to_owned(),
            endpoint => endpoint.to_owned(),
        },
        drawn_by: own_certificate(&app)
            .await
            .map_err(computer_not_ready)?,
        profile_id,
    };
    let machine = app
        .state::<crate::dure_backend_transport::DureBackendTransportState>()
        .one_machine(&pairing.profile_id)
        .await
        .map_err(|error| HostHubFailure::from(BackendHubError::from_transport(&error)))?;
    let hub = HostHub::through(&machine);
    let profile_id = pairing.profile_id.clone();
    let offer = hub
        .pairing_offer(HostAccount::reached_by(&machine)?, pairing, turns)
        .await?;
    // Its hub goes by an ID from its first code on. Not pinned, no answer is
    // signed for it until the person confirms it.
    let pinned = async {
        let ids = hub.server_id().await?.map(|id| (server_ids::PHONES, id));
        let app_data = hub_root(&app).map_err(computer_not_ready)?;
        server_ids::pin_at_set_up(&app_data, (&profile_id, &machine), ids.as_slice())
    };
    if let Err(failure) = pinned.await {
        eprintln!("[hub] a server's ID was not pinned: {}", failure.message);
    }
    // Not written down, the phone is only warned about.
    if let Err(error) = drawn_phones(&app)
        .map_err(|failure| failure.message)
        .and_then(|drawn| drawn.add(&offer.device_id))
    {
        eprintln!("[hub] {error}");
    }
    Ok(offer)
}

/// This computer's own hub, by its certificate; none while it has no
/// identity. A phone paired here says by it who it is here, and removing it
/// here finds it on the Host only so. So without an answer no code is drawn.
pub(super) async fn own_certificate(app: &tauri::AppHandle) -> Result<Option<String>, String> {
    let asked = app.clone();
    host::task(app)?
        .inside(
            move |route| async move { phones::certificate(&phones::AppHubs(&asked), route).await },
        )
        .await
}

/// Take back the code drawn for `device_id` on that Host, unless a phone has
/// redeemed it.
#[tauri::command]
pub async fn hub_host_code_withdraw(
    app: tauri::AppHandle,
    profile_id: String,
    device_id: String,
) -> Result<Withdrawal, HostHubFailure> {
    Ok(HostHub::on(&app, &profile_id)
        .withdraw_code(&device_id)
        .await?)
}

/// Remove a phone from that Host's hub. `false` when it was not paired.
#[tauri::command]
pub async fn hub_host_phone_remove(
    app: tauri::AppHandle,
    profile_id: String,
    device_id: String,
) -> Result<bool, HostHubFailure> {
    Ok(HostHub::on(&app, &profile_id)
        .remove_phone(&device_id)
        .await?)
}
