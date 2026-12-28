//! Whether New should ask the person to let a repository's tasks use the cloud
//! (#4429). A read, asked after a start that stayed here for want of that yes,
//! so the start never waits for it. The app's window asks and keeps the answer.
use super::*;
use hmux_local_platform::processor_load::ProcessorLoad;

pub(crate) const CLOUD_OFFER: &str = "agent_spawn.cloud_offer";

/// Takes what `agent_spawn.choose_place` takes. The offer is null, or names
/// the repository and whether another cloud has the person's yes already.
pub(crate) async fn cloud_offer(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let busy = ProcessorLoad::read().level() == "critical";
    cloud_offer_when(state, body, busy).await
}

pub(crate) async fn cloud_offer_when(
    state: &ServiceState,
    body: &Value,
    busy: bool,
) -> Result<Value, BackendDispatchError> {
    let request = destination::parse(body)?;
    let offer = tokio::time::timeout(CHOOSE_PLACE_CHECKS, offer(state, &request, busy)).await;
    Ok(json!({ "schemaVersion": 1, "offer": offer.unwrap_or(Ok(None))? }))
}

async fn offer(
    state: &ServiceState,
    request: &destination::Request,
    busy: bool,
) -> Result<Option<Value>, BackendDispatchError> {
    let provider = &request.provider_id;
    let Some(repository) = cloud_choice::repository(state, &request.place).await? else {
        return Ok(None);
    };
    let allowed = cloud_choice::clouds(state, &repository);
    let names = |clouds: &[String]| clouds.iter().any(|cloud| cloud == provider.as_str());
    let also = !allowed.is_empty();
    // A yes for another cloud is asked about once, whether busy or not.
    if names(&allowed) || !(busy || also) {
        return Ok(None);
    }
    // An answer that can't be read may be a no.
    let home = state.credential_profiles.dure_home();
    match dure_provider_profile::cloud_use_declined(home, &repository) {
        Ok(declined) if !names(&declined) => {}
        _ => return Ok(None),
    }
    let Some(resolved) = place::lookup(state, &request.place).await? else {
        return Ok(None);
    };
    let worked = (state.store)
        .ran_in_cloud(provider, &resolved.project.projection().id)
        .await
        .map_err(crate::agent_spawn_support::store_error)?;
    if !worked || !destination::suits(state, request).await? {
        return Ok(None);
    }
    Ok(Some(json!({ "repository": repository, "also": also })))
}
