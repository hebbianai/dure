//! The home owner's host operations on the team organizations this backend
//! hosts (team contract D0, section 6), inside the phone hub's one
//! capability: create, seal, list, freeze, unfreeze and delete, as the
//! feature `team_host.v1`. Freezing and deleting only take away, so they need
//! no key; the seal and the unfreeze give, so each is a command an owner's
//! device signed with the person there, decided by the rules.
//!
//! Members reach an organization through the hub, under the team's own name
//! at the relay. So the hub decides the route: a home that is hosted here
//! and not a copy, whose relay is on, and whose team name exists. Creating
//! the first organization makes that name.

use dure_phone_hub::identity;
use dure_team::host::{Founding, FoundingName, Newcomer, Route};
use dure_team::id::{ClientId, DeviceKind, KeystoreClass, OrgId};
use dure_team::identity::{Attestation, PublicKey};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Choice, HomeState, Hosting, PhoneHubService, Versioned, hosted, parse, storage_failure,
    switch_not_kept,
};
use crate::BackendDispatchError;
use crate::team::{self, Listed, SignedCommand, State, TeamHost, TeamHostError};

pub(super) const CREATE: &str = "phone_hub.team_create";
pub(super) const SEAL: &str = "phone_hub.team_seal";
pub(super) const LIST: &str = "phone_hub.team_list";
pub(super) const PROTECT: &str = "phone_hub.team_protect";
pub(super) const FREEZE: &str = "phone_hub.team_freeze";
pub(super) const UNFREEZE: &str = "phone_hub.team_unfreeze";
pub(super) const DELETE: &str = "phone_hub.team_delete";

/// The host operations on team organizations.
pub(super) const OPERATIONS: [&str; 7] = [CREATE, SEAL, LIST, PROTECT, FREEZE, UNFREEZE, DELETE];

/// How members reach this host, while the hub gives them a way.
pub(super) fn route(state: &HomeState) -> Option<Route> {
    let HomeState::Hosted(identity) = state else {
        return None;
    };
    if identity.copied {
        return None;
    }
    let relay = identity.record.as_ref()?.relay_endpoint.clone()?;
    let server_id = identity::load_team_server_id(&identity.directory).ok()?;
    Some(Route { server_id, relay })
}

pub(super) async fn dispatch(
    hosting: &mut Hosting,
    service: &PhoneHubService,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    if operation == PROTECT {
        return protect(hosting, service, parse(body)?).await;
    }
    // What gives waits for the switch; what takes away never does (D0 6).
    if [CREATE, SEAL, UNFREEZE].contains(&operation) && !hosting.switch.on() {
        return Err(BackendDispatchError::from("team_link_off"));
    }
    // The backend can change between the desktop's status and its next
    // call. Check which host it meant here, under the same lock. Older
    // callers may manage either host, but can only found in the trial.
    let mut request = body.clone();
    let required = match request.as_object_mut().and_then(|o| o.remove("protected")) {
        Some(Value::Bool(protected)) => Some(protected),
        Some(_) => return Err(BackendDispatchError::from("phone_hub_request_invalid")),
        None if operation == CREATE => Some(false),
        None => None,
    };
    if required.is_some_and(|protected| protected != hosting.team.protected()) {
        return Err(BackendDispatchError::from("phone_hub_request_invalid"));
    }
    let body = &request;
    match operation {
        CREATE => create(hosting, parse(body)?).await,
        SEAL => {
            let (organization, signed) = signed(parse(body)?)?;
            let sealed = hosting.team.seal(&organization, signed).await;
            Ok(replied(sealed.map_err(team_error)?))
        }
        FREEZE => {
            let request: FreezeRequest = parse(body)?;
            let frozen = hosting.team.freeze(&request.organization_id).await;
            frozen.map_err(team_error)?;
            Ok(json!({ "schemaVersion": 1 }))
        }
        UNFREEZE => {
            let (organization, signed) = signed(parse(body)?)?;
            let unfrozen = hosting.team.unfreeze(&organization, signed).await;
            Ok(replied(unfrozen.map_err(team_error)?))
        }
        LIST => {
            super::expect_schema(body)?;
            let listed = hosting.team.list().await.map_err(team_error)?;
            let failed = hosting.team_faults.organizations();
            let organizations: Vec<Value> = listed
                .iter()
                .map(|listed| listed_json(listed, &failed))
                .collect();
            Ok(json!({ "schemaVersion": 1, "organizations": organizations }))
        }
        DELETE => {
            let request: DeleteRequest = parse(body)?;
            let deleted = hosting.team.delete(&request.organization_id).await;
            deleted.map_err(team_error)?;
            Ok(json!({ "schemaVersion": 1 }))
        }
        _ => Err(BackendDispatchError::from("phone_hub_operation_unknown")),
    }
}

/// Retire the trial host, including any connections already admitted. The
/// hub holds its lock throughout. On a storage failure the old host stays
/// closed, and another call can finish the switch. Repeated calls leave
/// the new host's members connected.
async fn protect(
    hosting: &mut Hosting,
    service: &PhoneHubService,
    request: ProtectRequest,
) -> Result<Value, BackendDispatchError> {
    if hosting.switch.offered.is_none() {
        return Err(BackendDispatchError::from("team_link_not_offered"));
    }
    if hosting.team.needs_protection() || hosting.switch.choice == Choice::Trial {
        hosting.stop_team_link().await;
        hosting.team.close().await;
        // Persist the protected choice first. A stop before the directory
        // is made must leave an older host off and a current one unable
        // to serve the trial stores.
        if hosting.switch.choice == Choice::Trial {
            service
                .switch
                .choose(&hosting.lock, Choice::Protected)
                .map_err(switch_not_kept)?;
            hosting.switch.choice = Choice::Protected;
        }
        let home = service.team.protect().map_err(storage_failure)?;
        let host = TeamHost::open(home, &hosting.lock, team::system_clock());
        hosting.team = std::sync::Arc::new(host);
    }
    let names = if request.list_trial {
        let trial = service.team.clone();
        tokio::task::spawn_blocking(move || trial.trial_names())
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let organizations: Vec<Value> = names
        .into_iter()
        .map(|(id, name)| json!({ "organizationId": id, "name": name }))
        .collect();
    Ok(json!({ "schemaVersion": 1, "organizations": organizations }))
}

/// Founds an organization unsealed, with the team's name at the relay made
/// if it is not yet.
async fn create(
    hosting: &mut Hosting,
    request: CreateRequest,
) -> Result<Value, BackendDispatchError> {
    let identity = hosted(hosting)?;
    if identity.copied {
        return Err(BackendDispatchError::from("phone_hub_home_copied"));
    }
    let relay = identity
        .record
        .as_ref()
        .and_then(|record| record.relay_endpoint.clone())
        .ok_or_else(|| BackendDispatchError::from("team_route_unavailable"))?;
    let server_id = identity::load_or_create_team_server_id(&identity.directory)
        .map_err(|error| storage_failure(crate::ControlPlaneError::Message(error.to_string())))?;
    let fingerprint = identity.certificate.fingerprint();
    let route = Route {
        server_id: server_id.clone(),
        relay: relay.clone(),
    };
    hosting.team.set_route(Some(route)).await;
    let founding = Founding {
        name: request.name,
        root: Newcomer {
            display_name: request.display_name,
            person_key: request.person_key,
            device_key: request.device_key,
            device_kind: request.device_kind,
            keystore_class: request.keystore_class,
        },
    };
    let created = hosting.team.create(request.client_id, founding).await;
    Ok(match created.map_err(team_error)? {
        Ok(created) => json!({
            "schemaVersion": 1,
            "organizationId": created.organization,
            "principal": created.principal,
            "device": created.device,
            "handle": created.handle,
            "host": { "serverId": server_id, "fingerprint": fingerprint, "relay": relay },
        }),
        Err(refusal) => refused(&refusal),
    })
}

/// What the rules refused, which is an answer and not a failure.
fn refused(refusal: &dure_team::host::Refusal) -> Value {
    json!({ "schemaVersion": 1, "refused": refusal })
}

/// The command a request carries, as the device that signed it sent it.
fn signed(request: SignedRequest) -> Result<(OrgId, SignedCommand), BackendDispatchError> {
    let command = request.command.into_bytes();
    let signed =
        SignedCommand::read(request.client_id, command, request.attestation).map_err(|not| {
            BackendDispatchError::from(format!("phone_hub_request_invalid: {}", not.0))
        })?;
    Ok((request.organization_id, signed))
}

/// What the rules decided of a signed command: its reply, or the refusal.
fn replied(decided: Result<dure_team::host::Reply, dure_team::host::Refusal>) -> Value {
    match decided {
        Ok(reply) => json!({ "schemaVersion": 1, "reply": reply }),
        Err(refusal) => refused(&refusal),
    }
}

/// One organization hosted here as the owner is shown it. `failed` are those
/// whose store failed to judge a member's hello since one was last let in:
/// to a member that is a connection that keeps getting lost.
fn listed_json(listed: &Listed, failed: &[String]) -> Value {
    let (state, detail) = match &listed.state {
        State::Unsealed => ("unsealed", None),
        State::Active => ("active", None),
        State::Frozen { .. } => ("frozen", None),
        State::Unavailable(why) => ("unavailable", Some(why.clone())),
    };
    let mut row = json!({
        "organizationId": listed.organization,
        "name": listed.name,
        "state": state,
        "detail": detail,
        "storeFailed": failed.iter().any(|id| id == listed.organization.as_str()),
    });
    if listed.agent_questions {
        row["agentQuestions"] = json!(true);
    }
    // The freeze an owner's unfreeze answers.
    if let State::Frozen { freeze } = listed.state {
        row["freeze"] = json!(freeze);
    }
    row
}

fn team_error(error: TeamHostError) -> BackendDispatchError {
    BackendDispatchError::from(match error {
        TeamHostError::Unknown => "team_organization_unknown".to_string(),
        TeamHostError::Unavailable(why) => format!("team_organization_unavailable: {why}"),
        TeamHostError::Unopened(error) => format!("team_organization_unavailable: {error}"),
        TeamHostError::Unfounded => {
            "team_organization_unavailable: no organization is stored here".to_string()
        }
        TeamHostError::NotThe(what) => {
            format!("phone_hub_request_invalid: the command is no {what}")
        }
        TeamHostError::Closed => "phone_hub_not_hosted".to_string(),
        TeamHostError::NoRoute => "team_route_unavailable".to_string(),
        TeamHostError::TooMany => "team_host_full".to_string(),
        TeamHostError::Store(error) => format!("team_storage_failed: {error}"),
        TeamHostError::Storage(error) => format!("team_storage_failed: {error}"),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateRequest {
    schema_version: u16,
    client_id: ClientId,
    name: FoundingName,
    display_name: String,
    person_key: PublicKey,
    device_key: PublicKey,
    device_kind: DeviceKind,
    keystore_class: KeystoreClass,
}

/// A command an owner's device signed, which the local socket carries: the
/// seal and the unfreeze (D0 6).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignedRequest {
    schema_version: u16,
    organization_id: OrgId,
    client_id: ClientId,
    /// The text of a command frame, exactly as the device signed it.
    command: String,
    attestation: Attestation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FreezeRequest {
    schema_version: u16,
    organization_id: OrgId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtectRequest {
    schema_version: u16,
    /// Only Settings asks for names. A status refresh reads no trial store.
    #[serde(default)]
    list_trial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteRequest {
    schema_version: u16,
    organization_id: OrgId,
}

impl Versioned for CreateRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for SignedRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for ProtectRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for FreezeRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

impl Versioned for DeleteRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner is shown which organization's store failed to judge a
    /// member's hello; one the faults name but that is no longer hosted is
    /// not listed, as nothing lists it.
    #[test]
    fn the_owner_sees_which_store_failed() {
        let listed = |id: &str| Listed {
            organization: OrgId::new(id).unwrap(),
            name: Some("Harbor".to_string()),
            agent_questions: false,
            state: State::Active,
        };
        let failed = vec!["org-harbor".to_string(), "org-gone".to_string()];
        let harbor = listed_json(&listed("org-harbor"), &failed);
        assert!(harbor.get("agentQuestions").is_none());
        assert_eq!(harbor["storeFailed"], json!(true));
        assert_eq!(harbor["state"], json!("active"));
        let fine = listed_json(&listed("org-cove"), &failed);
        assert_eq!(fine["storeFailed"], json!(false));
    }

    #[test]
    fn the_owner_is_told_when_the_host_limits_invitations() {
        let listed = Listed {
            organization: OrgId::new("org-questions").unwrap(),
            name: Some("Harbor".to_string()),
            agent_questions: true,
            state: State::Active,
        };
        assert_eq!(listed_json(&listed, &[])["agentQuestions"], true);
    }
}
