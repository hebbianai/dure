use hmux_client::{
    CreatedManagedSession, ExactSessionProbeResult, ManagedCreateOutcome, SessionClass,
    SessionDescriptor, SessionHealth, SessionInspection, SessionLifecycle, SessionSelector,
};
use serde::{Deserialize, Serialize};

use super::observer::{project_agent_runtime_state, ObserverAgentRuntimeState};
use super::retirement::{project_policy, SessionRetirementPolicySummary};
use super::validate_identifier;

/// What only the platform's runtime manager knows about a session: how this
/// app reaches its Host, and the evidence about a Host that stopped
/// answering. Every rule that turns these facts into a summary lives here, so
/// each platform supplies facts and never its own projection.
pub(crate) trait SessionPlatform {
    /// How this app talks to the session's Host.
    fn client_selection(&self, session: &SessionDescriptor) -> ClientSelectionKind;

    /// The class of a Host whose bounded probe answered.
    fn healthy(&self, session: &SessionDescriptor) -> ProbeHealth;

    /// Whether the manifest's Host process certainly no longer exists. Asked
    /// only about a stale transport; a live pid may be reused, so only death
    /// is evidence.
    fn host_process_definitely_dead(&self, session: &SessionDescriptor) -> bool;

    /// Whether a complete native socket census of the exact live Host found
    /// no owner. Asked only about a stale managed transport.
    fn host_socket_owner_absent(&self, session: &SessionDescriptor) -> bool;
}

/// How this app reaches a session's Host. Only the Unix runtime manager
/// reaches older Hosts through a version-matched CLI, so Windows never
/// selects the other kinds.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClientSelectionKind {
    DirectRust,
    ExternalCliRequired,
    Unavailable,
}

/// The health a summary names. The compatible-older classes come only from
/// the Unix runtime manager's build census and version-matched CLI.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeHealth {
    CurrentHealthy,
    CompatibleOldHealthy,
    CompatibleOldReadOnly,
    StaleTransport,
    IncompatibleProtocol,
    ExternalCliFailed,
    Exited,
    GenerationChanged,
    Unprobed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session_id: String,
    pub session_name: Option<String>,
    pub workspace_id: String,
    pub session_class: &'static str,
    pub lifecycle: &'static str,
    pub manifest_lifecycle: &'static str,
    pub health: &'static str,
    pub host_build_version: String,
    pub client_selection: ClientSelectionKind,
    pub input_allowed: bool,
    pub detach_only: bool,
    pub diagnostic: Option<SessionDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SessionFailureSummary>,
    pub runtime_host: Option<String>,
    /// manifest의 host 프로세스가 확정적으로 죽었을 때만 `Some(false)`.
    ///
    /// 죽음 방향만 결정적이다: pid에 kill(0)이 ESRCH면 그 pid의 프로세스는
    /// 존재하지 않는다. 살아 있는 pid는 재사용(다른 프로세스)일 수 있어 아무
    /// 주장도 하지 않는다(None) — 파괴적 UI가 "살아 있음"을 근거로 삼지
    /// 못하게 하는 비대칭이다. stale_transport(응답 없음)에서만 계산한다.
    pub host_process_alive: Option<bool>,
    /// A complete native socket census of the exact live Host found no owner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_socket_owner_absent: Option<bool>,
    pub terminal_epoch: String,
    /// Durable destructive-action authority captured from one exact manifest
    /// generation. Product retries persist this with their runtime binding;
    /// they must never reconstruct it from a later catalog row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_fence: Option<ManagedStopFence>,
    pub output_seq: String,
    pub capabilities: Vec<String>,
    pub retirement_policy: Option<SessionRetirementPolicySummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFailureSummary {
    pub correlation_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub terminal_epoch: String,
    pub code: String,
    pub phase: String,
    pub summary: String,
    pub exit_kind: String,
    pub exit_code: Option<i32>,
    pub occurred_unix_ms: String,
    pub retry_posture: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDiagnostic {
    pub code: &'static str,
    pub message: &'static str,
    pub retry: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedStopFence {
    pub runner_principal: String,
    pub runner_instance: String,
    pub channel_epoch: String,
    pub host_instance_id: String,
    pub terminal_epoch: String,
}

impl ManagedStopFence {
    /// The complete generation fence of one exact manifest.
    pub(crate) fn of(session: &SessionDescriptor) -> Self {
        Self {
            runner_principal: session.runner_principal.clone(),
            runner_instance: session.runner_instance.clone(),
            channel_epoch: session.channel_epoch.clone(),
            host_instance_id: session.host_instance_id.clone(),
            terminal_epoch: session.terminal_epoch.clone(),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_identifier("managed stop runner principal", &self.runner_principal)?;
        validate_identifier("managed stop runner instance", &self.runner_instance)?;
        validate_identifier("managed stop channel epoch", &self.channel_epoch)?;
        validate_identifier("managed stop host instance id", &self.host_instance_id)?;
        validate_identifier("managed stop terminal epoch", &self.terminal_epoch)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExactSessionTarget {
    pub session_id: String,
    pub workspace_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ExactSessionInspectionResult {
    Found {
        session: Box<SessionSummary>,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent_runtime_state: Option<Box<ObserverAgentRuntimeState>>,
    },
    NotFound {
        session_id: String,
        workspace_id: String,
    },
    LookupFailed {
        session_id: String,
        workspace_id: String,
        error_code: String,
    },
    Unprobed {
        session_id: String,
        workspace_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedCreateSummary {
    pub session: SessionSummary,
    pub idempotency_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_generation: Option<u64>,
    pub outcome: &'static str,
    pub initial_prompt_accepted: bool,
}

/// What the app asked for beside a managed create, echoed in its summary.
pub(crate) struct ManagedCreateEcho {
    pub(crate) cwd: Option<String>,
    pub(crate) credential_id: Option<String>,
    pub(crate) credential_generation: Option<u64>,
    pub(crate) initial_prompt_accepted: bool,
}

pub(crate) fn project_managed_create(
    platform: &impl SessionPlatform,
    created: CreatedManagedSession,
    echo: ManagedCreateEcho,
) -> Result<ManagedCreateSummary, String> {
    let idempotency_key = created.receipt().idempotency_key().to_string();
    let descriptor = created.session().descriptor().clone();
    if descriptor.session_class != SessionClass::Managed {
        return Err("managed Hmux runtime returned a standalone session".to_string());
    }
    Ok(ManagedCreateSummary {
        session: project_session(platform, descriptor),
        idempotency_key,
        cwd: echo.cwd,
        credential_id: echo.credential_id,
        credential_generation: echo.credential_generation,
        outcome: match created.receipt().outcome() {
            ManagedCreateOutcome::Created => "created",
            ManagedCreateOutcome::Reused => "reused",
        },
        initial_prompt_accepted: echo.initial_prompt_accepted,
    })
}

/// A manifest read without a probe: ready reads as the platform's healthy
/// class, exited as exited.
pub(crate) fn project_session(
    platform: &impl SessionPlatform,
    session: SessionDescriptor,
) -> SessionSummary {
    let health = match session.lifecycle {
        SessionLifecycle::Ready => platform.healthy(&session),
        SessionLifecycle::Exited => ProbeHealth::Exited,
    };
    project_session_with_health(platform, session, health)
}

/// A Host this app has just verified, projected without another probe. Only
/// the Unix runtime manager has such callers (census, rehost, upgrade).
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn project_known_healthy_session(
    platform: &impl SessionPlatform,
    session: SessionDescriptor,
) -> SessionSummary {
    let health = platform.healthy(&session);
    project_session_with_health(platform, session, health)
}

/// A session as `hmux_client` classified it after a bounded probe.
pub(crate) fn project_inspection(
    platform: &impl SessionPlatform,
    inspection: SessionInspection,
) -> SessionSummary {
    let health = match inspection.health {
        SessionHealth::Healthy => platform.healthy(&inspection.descriptor),
        SessionHealth::StaleTransport => ProbeHealth::StaleTransport,
        SessionHealth::IncompatibleProtocol => ProbeHealth::IncompatibleProtocol,
        SessionHealth::Exited => ProbeHealth::Exited,
        SessionHealth::GenerationChanged => ProbeHealth::GenerationChanged,
        SessionHealth::Unprobed => ProbeHealth::Unprobed,
    };
    project_session_with_health(platform, inspection.descriptor, health)
}

pub(crate) fn project_exact_session_inspection(
    platform: &impl SessionPlatform,
    result: ExactSessionProbeResult,
) -> ExactSessionInspectionResult {
    match result {
        ExactSessionProbeResult::Inspection(mut inspection) => {
            let agent_runtime_state = inspection
                .agent_runtime_state
                .take()
                .map(project_agent_runtime_state)
                .map(Box::new);
            ExactSessionInspectionResult::Found {
                session: Box::new(project_inspection(platform, *inspection)),
                agent_runtime_state,
            }
        }
        ExactSessionProbeResult::NotFound(selector) => {
            let (session_id, workspace_id) = exact_selector_identity(selector);
            ExactSessionInspectionResult::NotFound {
                session_id,
                workspace_id,
            }
        }
        ExactSessionProbeResult::LookupFailed {
            selector,
            error_code,
        } => {
            let (session_id, workspace_id) = exact_selector_identity(selector);
            ExactSessionInspectionResult::LookupFailed {
                session_id,
                workspace_id,
                error_code,
            }
        }
        ExactSessionProbeResult::Unprobed(selector) => {
            let (session_id, workspace_id) = exact_selector_identity(selector);
            ExactSessionInspectionResult::Unprobed {
                session_id,
                workspace_id,
            }
        }
    }
}

fn exact_selector_identity(selector: SessionSelector) -> (String, String) {
    (
        selector.session_id,
        selector
            .workspace_id
            .expect("validated exact discovery selector requires workspace id"),
    )
}

pub(crate) fn project_session_with_health(
    platform: &impl SessionPlatform,
    session: SessionDescriptor,
    health: ProbeHealth,
) -> SessionSummary {
    let manifest_lifecycle = match session.lifecycle {
        SessionLifecycle::Ready => "ready",
        SessionLifecycle::Exited => "exited",
    };
    let (lifecycle, health_name, input_allowed, detach_only, diagnostic) =
        health_projection(health);
    let client_selection = platform.client_selection(&session);
    // stale_transport는 "응답 없음"일 뿐 죽음의 증거가 아니라서 프론트가
    // 아무 동작도 내놓지 못한다(fail-closed). manifest pid가 확정적으로
    // 죽었으면 그 증거를 실어 준다 — 2026-07-31 실측: 목록 절반(25개)이
    // host가 죽은 stale 세션인데 전부 "안전한 작업 없음"에 머물렀다.
    let stale = health == ProbeHealth::StaleTransport;
    let host_process_alive =
        (stale && platform.host_process_definitely_dead(&session)).then_some(false);
    let managed = session.session_class == SessionClass::Managed;
    let stop_fence = managed.then(|| ManagedStopFence::of(&session));
    let host_socket_owner_absent =
        (stale && managed && platform.host_socket_owner_absent(&session)).then_some(true);
    SessionSummary {
        session_id: session.session_id,
        session_name: session.session_name,
        workspace_id: session.workspace_id,
        session_class: match session.session_class {
            SessionClass::Managed => "managed",
            SessionClass::Standalone => "standalone",
        },
        lifecycle,
        manifest_lifecycle,
        health: health_name,
        host_build_version: session.host_build_version,
        client_selection,
        input_allowed,
        detach_only,
        diagnostic,
        failure: session.failure.map(|failure| SessionFailureSummary {
            correlation_id: failure.correlation_id,
            session_id: failure.session_id,
            workspace_id: failure.workspace_id,
            terminal_epoch: failure.terminal_epoch,
            code: failure.code,
            phase: failure.phase,
            summary: failure.summary,
            exit_kind: failure.exit_kind,
            exit_code: failure.exit_code,
            occurred_unix_ms: failure.occurred_unix_ms,
            retry_posture: failure.retry_posture,
        }),
        runtime_host: session.runtime_host,
        host_process_alive,
        host_socket_owner_absent,
        terminal_epoch: session.terminal_epoch,
        stop_fence,
        output_seq: session.output_seq,
        capabilities: session.capabilities,
        retirement_policy: session.retirement_policy.map(project_policy),
    }
}

fn health_projection(
    health: ProbeHealth,
) -> (
    &'static str,
    &'static str,
    bool,
    bool,
    Option<SessionDiagnostic>,
) {
    match health {
        ProbeHealth::CurrentHealthy => ("ready", "current_healthy", true, false, None),
        ProbeHealth::CompatibleOldHealthy => ("ready", "compatible_old_healthy", true, false, None),
        ProbeHealth::CompatibleOldReadOnly => (
            "ready",
            "compatible_old_healthy",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_version_matched_client_read_only",
                message: "A version-matched CLI verified the Host, but live input is not bridged.",
                retry: "detach_only",
            }),
        ),
        ProbeHealth::StaleTransport => (
            "unavailable",
            "stale_transport",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_stale_transport",
                message: "The manifest is ready but the bounded Hmux handshake failed.",
                retry: "detach_only",
            }),
        ),
        ProbeHealth::IncompatibleProtocol => (
            "unavailable",
            "incompatible_protocol",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_incompatible_protocol",
                message: "The live Hmux Host rejected the direct client protocol.",
                retry: "version_matched_client_required",
            }),
        ),
        ProbeHealth::ExternalCliFailed => (
            "unavailable",
            "incompatible_protocol",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_external_cli_bridge_failed",
                message: "The explicit version-matched health bridge failed.",
                retry: "version_matched_client_required",
            }),
        ),
        ProbeHealth::Exited => ("exited", "exited", false, true, None),
        ProbeHealth::GenerationChanged => (
            "unavailable",
            "generation_changed",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_session_generation_changed",
                message: "The session generation changed while its health was being verified.",
                retry: "refresh_session_census",
            }),
        ),
        ProbeHealth::Unprobed => (
            "unavailable",
            "unprobed",
            false,
            true,
            Some(SessionDiagnostic {
                code: "hmux_health_unprobed",
                message: "The session was not probed before the bounded census deadline.",
                retry: "refresh_session_census",
            }),
        ),
    }
}
