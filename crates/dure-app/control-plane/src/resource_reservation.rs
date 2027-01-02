//! Control-plane adapter for named shared-resource reservations, standing UTC
//! blackout windows, and owner-set holder precedence (`resource_reservation.v1`, #5694).

use dure_app::{
    AgentIdV1, DomainStoreErrorV1, RESOURCE_RESERVATION_BLACKOUT_PUT_OPERATION,
    RESOURCE_RESERVATION_BLACKOUT_REMOVE_OPERATION, RESOURCE_RESERVATION_LIST_OPERATION,
    RESOURCE_RESERVATION_PRECEDENCE_REMOVE_OPERATION,
    RESOURCE_RESERVATION_PRECEDENCE_SET_OPERATION, RESOURCE_RESERVATION_RELEASE_OPERATION,
    RESOURCE_RESERVATION_RESERVE_OPERATION, RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
    ResourceBlackoutPutRequestV1, ResourcePrecedenceSetRequestV1, ResourceReservationRequestV1,
    WeekdayV1,
};
use dure_app_sqlite::{ReservationCaller, ResourceReleaseOutcome, ResourceReleaseTarget};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, ServiceState, agent_process, now_ms};

pub(crate) const RESERVE: &str = RESOURCE_RESERVATION_RESERVE_OPERATION;
pub(crate) const RELEASE: &str = RESOURCE_RESERVATION_RELEASE_OPERATION;
pub(crate) const LIST: &str = RESOURCE_RESERVATION_LIST_OPERATION;
pub(crate) const BLACKOUT_PUT: &str = RESOURCE_RESERVATION_BLACKOUT_PUT_OPERATION;
pub(crate) const BLACKOUT_REMOVE: &str = RESOURCE_RESERVATION_BLACKOUT_REMOVE_OPERATION;
pub(crate) const PRECEDENCE_SET: &str = RESOURCE_RESERVATION_PRECEDENCE_SET_OPERATION;
pub(crate) const PRECEDENCE_REMOVE: &str = RESOURCE_RESERVATION_PRECEDENCE_REMOVE_OPERATION;

const SSH_GATEWAY_CAPABILITY: &str = "backend.transport.ssh_gateway";

pub(crate) fn needs_peer(operation: &str) -> bool {
    matches!(
        operation,
        RESERVE | RELEASE | BLACKOUT_PUT | BLACKOUT_REMOVE | PRECEDENCE_SET | PRECEDENCE_REMOVE
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReserveBody {
    schema_version: u16,
    resource: String,
    holder: String,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
    #[serde(default)]
    starts_at_ms: Option<i64>,
    #[serde(default)]
    ends_at_ms: Option<i64>,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default = "default_true")]
    preempt: bool,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReleaseBody {
    schema_version: u16,
    #[serde(default)]
    reservation_id: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    holder: Option<String>,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
    #[serde(default)]
    resource: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BlackoutPutBody {
    schema_version: u16,
    #[serde(default)]
    blackout_id: Option<String>,
    resource: String,
    #[serde(default)]
    days_of_week: Vec<WeekdayV1>,
    start_minute_utc: u16,
    end_minute_utc: u16,
    #[serde(default)]
    override_min_precedence: Option<i32>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BlackoutRemoveBody {
    schema_version: u16,
    blackout_id: String,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrecedenceSetBody {
    schema_version: u16,
    resource: String,
    holder: String,
    precedence: i32,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrecedenceRemoveBody {
    schema_version: u16,
    resource: String,
    holder: String,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

fn default_true() -> bool {
    true
}

fn request_invalid(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal("request_invalid").with_message(detail)
}

fn refused_with_reason(reason_code: &str, detail: &str) -> BackendDispatchError {
    BackendDispatchError {
        details: Some(json!({ "reasonCode": reason_code })),
        ..BackendDispatchError::terminal("backend_operation_unavailable").with_message(detail)
    }
}

fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body.clone()).map_err(|error| request_invalid(&error.to_string()))
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { field, reason } => {
            request_invalid(&format!("{field} {reason}"))
        }
        _ => "backend_operation_failed".into(),
    }
}

fn make_id(prefix: &str) -> Result<String, BackendDispatchError> {
    let mut random = [0_u8; 8];
    getrandom::fill(&mut random)
        .map_err(|_| BackendDispatchError::from("backend_operation_failed"))?;
    Ok(format!("{prefix}-{:016x}", u64::from_be_bytes(random)))
}

enum OwnedCaller {
    Owner,
    VerifiedAgent(AgentIdV1),
    VerifiedSession(String),
    Unverified { via_ssh: bool },
}

impl OwnedCaller {
    fn as_store_caller(&self) -> ReservationCaller<'_> {
        match self {
            Self::Owner => ReservationCaller::Owner,
            Self::VerifiedAgent(agent_id) => ReservationCaller::VerifiedAgent(agent_id),
            Self::VerifiedSession(session_id) => ReservationCaller::VerifiedSession(session_id),
            Self::Unverified { .. } => ReservationCaller::Unverified,
        }
    }

    fn require_owner(&self, detail: &str) -> Result<(), BackendDispatchError> {
        match self {
            Self::Owner => Ok(()),
            Self::Unverified { via_ssh: true } => Err(refused_with_reason(
                "local_host_required",
                "Standing blackouts and resource precedence must be configured locally on the backend host.",
            )),
            _ => Err(refused_with_reason("owner_required", detail)),
        }
    }
}

/// Resolves caller authority strictly from OS peer inspection. Fails closed to
/// `Unverified` for gateway peers (`via_gateway`), persistent connections
/// (`peer == None`), or unreadable process trees. Local agents and sessions are
/// identified via OS peer inspection before honoring client-supplied
/// `SSH_GATEWAY_CAPABILITY` so a demoted local agent can never downgrade to
/// `Unverified` even for `--check`, and an unauthenticated `CallerAgentClaimV1`
/// is never promoted into `VerifiedAgent` or `Owner`.
async fn resolve_caller(
    state: &ServiceState,
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
    required_capabilities: &[String],
    claim: Option<&CallerAgentClaimV1>,
) -> Result<OwnedCaller, BackendDispatchError> {
    if let Some(claim) = claim
        && !claim.is_valid()
    {
        return Err(request_invalid("caller claim is invalid"));
    }
    if via_gateway {
        return Ok(OwnedCaller::Unverified { via_ssh: true });
    }
    let Some(peer) = peer else {
        return Ok(OwnedCaller::Unverified { via_ssh: false });
    };
    let has_ssh_cap = required_capabilities
        .iter()
        .any(|cap| cap == SSH_GATEWAY_CAPABILITY);
    match agent_process::checked_caller(state, peer).await {
        Ok(Some(agent_id)) => Ok(OwnedCaller::VerifiedAgent(agent_id)),
        Ok(None) => {
            if has_ssh_cap {
                return Ok(OwnedCaller::Unverified { via_ssh: true });
            }
            if claim.is_some() {
                return Ok(OwnedCaller::Unverified { via_ssh: false });
            }
            Ok(OwnedCaller::Owner)
        }
        Err(_) => {
            if claim.is_none_or(|c| c.agent_id.is_none())
                && let Ok(sessions) = agent_process::calling_hmux_session(state, peer).await
                && let Some((workspace_id, session_id)) = sessions.first()
            {
                let mut all_unowned = true;
                for (ws, sess) in &sessions {
                    if !crate::agent_runtime_session_lookup::session_owners(
                        state,
                        sess,
                        Some(ws),
                        1,
                    )
                    .await
                    .is_some_and(|owners| owners.is_empty())
                    {
                        all_unowned = false;
                        break;
                    }
                }
                let parents: Vec<dure_app::AgentSpawnParentV1> = sessions
                    .iter()
                    .map(|(ws, sess)| dure_app::AgentSpawnParentV1 {
                        session_id: sess.clone(),
                        workspace_id: ws.clone(),
                    })
                    .collect();
                if all_unowned
                    && state
                        .store
                        .recorded_session_agents(&parents)
                        .await
                        .is_ok_and(|recorded| recorded.is_empty())
                {
                    return Ok(OwnedCaller::VerifiedSession(format!(
                        "{workspace_id}:{session_id}"
                    )));
                }
            }
            Ok(OwnedCaller::Unverified {
                via_ssh: has_ssh_cap,
            })
        }
    }
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    required_capabilities: &[String],
    peer: Option<&agent_process::Peer>,
    via_gateway: bool,
) -> Result<Value, BackendDispatchError> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(BackendDispatchError::terminal(
            "backend_operation_unsupported",
        ));
    }
    match operation {
        RESERVE => {
            let parsed: ReserveBody = parse(body)?;
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            if !parsed.dry_run {
                match caller {
                    OwnedCaller::Unverified { via_ssh: true } => {
                        return Err(refused_with_reason(
                            "local_host_required",
                            "Creating reservations requires a verified local caller on the backend host (use --check or dure reservations over SSH).",
                        ));
                    }
                    OwnedCaller::Unverified { via_ssh: false } => {
                        return Err(refused_with_reason(
                            "caller_verification_required",
                            "Could not verify the local calling process for this reservation; run directly on the host without a persistent connection.",
                        ));
                    }
                    OwnedCaller::Owner
                    | OwnedCaller::VerifiedAgent(_)
                    | OwnedCaller::VerifiedSession(_) => {}
                }
            }
            let request = ResourceReservationRequestV1 {
                schema_version: parsed.schema_version,
                resource: parsed.resource,
                holder: parsed.holder,
                starts_at_ms: parsed.starts_at_ms,
                ends_at_ms: parsed.ends_at_ms,
                duration_ms: parsed.duration_ms,
                dry_run: parsed.dry_run,
                preempt: parsed.preempt,
                note: parsed.note,
            };
            let new_id = make_id("res")?;
            let receipt = state
                .store
                .reserve_resource(&request, &caller.as_store_caller(), &new_id, now)
                .await
                .map_err(store_error)?;
            serde_json::to_value(receipt).map_err(|_| "backend_operation_failed".into())
        }
        RELEASE => {
            let parsed: ReleaseBody = parse(body)?;
            if parsed.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let target = match (&parsed.reservation_id, &parsed.resource) {
                (Some(id), None) if !parsed.all && parsed.holder.is_none() => {
                    ResourceReleaseTarget::ById(id.as_str())
                }
                (None, Some(resource)) if !(parsed.all && parsed.holder.is_some()) => {
                    ResourceReleaseTarget::ByResource {
                        resource: resource.as_str(),
                        holder: parsed.holder.as_deref(),
                        all: parsed.all,
                    }
                }
                _ => {
                    return Err(request_invalid(
                        "specify either reservationId or resource (with optional holder or all)",
                    ));
                }
            };
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            if matches!(caller, OwnedCaller::Unverified { via_ssh: true }) {
                return Err(refused_with_reason(
                    "local_host_required",
                    "Releasing reservations requires a verified local caller on the backend host.",
                ));
            }
            let outcome = state
                .store
                .release_resource_reservations(target, &caller.as_store_caller(), now)
                .await
                .map_err(store_error)?;
            match outcome {
                ResourceReleaseOutcome::Released(released) => Ok(json!({
                    "schemaVersion": RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    "released": released,
                })),
                ResourceReleaseOutcome::Forbidden => Err(refused_with_reason(
                    "owner_or_holder_required",
                    "Only the local owner or the reservation holder can release this reservation.",
                )),
                ResourceReleaseOutcome::HolderOrAllRequired => Err(refused_with_reason(
                    "holder_or_all_required",
                    "Specify --holder NAME, --all, or a reservation ID to release.",
                )),
            }
        }
        LIST => {
            let parsed: ListBody = parse(body)?;
            if parsed.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let listed = state
                .store
                .list_resource_reservations(parsed.resource.as_deref(), now)
                .await
                .map_err(store_error)?;
            serde_json::to_value(listed).map_err(|_| "backend_operation_failed".into())
        }
        BLACKOUT_PUT => {
            let parsed: BlackoutPutBody = parse(body)?;
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            caller.require_owner(
                "Only the local owner can add or change standing blackout windows.",
            )?;
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let request = ResourceBlackoutPutRequestV1 {
                schema_version: parsed.schema_version,
                blackout_id: parsed.blackout_id,
                resource: parsed.resource,
                days_of_week: parsed.days_of_week,
                start_minute_utc: parsed.start_minute_utc,
                end_minute_utc: parsed.end_minute_utc,
                override_min_precedence: parsed.override_min_precedence,
                label: parsed.label,
            };
            let generated_id = make_id("blk")?;
            let blackout = state
                .store
                .put_resource_blackout(&request, &generated_id, now)
                .await
                .map_err(store_error)?;
            Ok(json!({
                "schemaVersion": RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                "blackout": blackout,
            }))
        }
        BLACKOUT_REMOVE => {
            let parsed: BlackoutRemoveBody = parse(body)?;
            if parsed.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            caller.require_owner("Only the local owner can remove standing blackout windows.")?;
            let removed = state
                .store
                .remove_resource_blackout(&parsed.blackout_id)
                .await
                .map_err(store_error)?;
            Ok(json!({
                "schemaVersion": RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                "removed": removed,
            }))
        }
        PRECEDENCE_SET => {
            let parsed: PrecedenceSetBody = parse(body)?;
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            caller.require_owner(
                "Only the local owner can set resource precedence; an agent cannot change precedence.",
            )?;
            let now = now_ms().map_err(|_| "backend_clock_invalid")?;
            let request = ResourcePrecedenceSetRequestV1 {
                schema_version: parsed.schema_version,
                resource: parsed.resource,
                holder: parsed.holder,
                precedence: parsed.precedence,
                note: parsed.note,
            };
            let rule = state
                .store
                .set_resource_precedence(&request, now)
                .await
                .map_err(store_error)?;
            Ok(json!({
                "schemaVersion": RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                "rule": rule,
            }))
        }
        PRECEDENCE_REMOVE => {
            let parsed: PrecedenceRemoveBody = parse(body)?;
            if parsed.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
                return Err(request_invalid("unsupported schemaVersion"));
            }
            let caller = resolve_caller(
                state,
                peer,
                via_gateway,
                required_capabilities,
                parsed.caller.as_ref(),
            )
            .await?;
            caller.require_owner(
                "Only the local owner can remove resource precedence; an agent cannot change precedence.",
            )?;
            let removed = state
                .store
                .remove_resource_precedence(&parsed.resource, &parsed.holder)
                .await
                .map_err(store_error)?;
            Ok(json!({
                "schemaVersion": RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                "removed": removed,
            }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}
