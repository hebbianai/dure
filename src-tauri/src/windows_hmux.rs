use dure_app::provider_credential_environment_policy_v1;
use hmux_client::{
    inspect_local_sessions, inspect_local_sessions_exact_isolated, ClientError,
    ConnectionInterrupt, ConnectionRecord, CreatedManagedSession, CreatedStandaloneSession,
    ExactDiscoveryWorker, LocalSessionCatalog, ManagedCreateChainStopReceiptV2,
    ManagedCreateReconcileRequest, ManagedCreateRequest, ManagedSessionStopper, ManagedStopRequest,
    PermissionMode, ProviderConversationIdentitySeed, ProviderStateEnvironment, SessionClass,
    SessionDescriptor, SessionRetirementPolicy, SessionSelector, TerminalDefaultColors,
    TerminalEnvironment, TerminalSurfaceAccess, TerminalSurfaceAttachment,
    TerminalSurfaceDetachHandle, TerminalUpstreamHandles,
    MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tauri::ipc::{CommandArg, CommandItem, InvokeBody, InvokeError, Response};
use tauri::{Manager, Runtime, State, WebviewWindow, Window, WindowEvent};

use crate::hmux::wire::retirement::{
    preserved_receipt, project_receipt, PaneAttachmentStatus, PaneDepartureReceipt,
};
use crate::hmux::wire::session::{
    project_exact_session_inspection, project_inspection, project_managed_create, project_session,
    ClientSelectionKind, ExactSessionInspectionResult, ExactSessionTarget, ManagedCreateEcho,
    ManagedCreateSummary, ManagedStopFence, ProbeHealth, SessionPlatform, SessionSummary,
};
use crate::hmux::wire::stream::{
    encode_closed_pull_record, encode_control_pull_record, encode_initial_records,
    StructuredTerminalAttachFailure, StructuredTerminalAttachReceipt,
};
use crate::hmux::wire::validate_identifier;
use crate::hmux_input_contract::{
    input_fence, input_selector, send_command_input, send_fresh_agent_prompt,
    HmuxCommandInputReceipt, HmuxCommandInputRequest, HmuxInitialAgentPromptReceipt,
    HmuxInitialAgentPromptRequest, HmuxInputFailure,
};
use crate::managed_create_resolution::{
    project_checkout_advance, ManagedCreateAdvanceCommandResolution,
};
use crate::structured_terminal_access::{
    RequestedTerminalSurfaceAccess, StructuredTerminalDelivery,
};
use crate::windows_managed_provider_launch::{
    apply_terminal_environment, command_processor, prepare_windows_managed_provider_command,
    resolve_windows_command, windows_command_line,
};

const EXACT_DISCOVERY_WORKERS: usize = 4;
const EXACT_DISCOVERY_BUDGET: Duration = Duration::from_secs(4);
const LIST_DISCOVERY_BUDGET: Duration = Duration::from_secs(4);
const SURFACE_DETACH_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_INPUT_TIMEOUT: Duration = Duration::from_secs(10);
const PROVIDER_VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const PROVIDER_VERSION_OUTPUT_LIMIT: usize = 8 * 1024;
const APP_STANDALONE_RETIREMENT_GRACE_MS: u64 = 2_000;

/// The Windows runtime manager, as the facts a session projection asks of
/// it. This build reaches every Host through the direct client and keeps no
/// build, process or socket census, so a projection claims only what the
/// direct probe proved.
struct WindowsRuntime;

impl SessionPlatform for WindowsRuntime {
    fn client_selection(&self, _session: &SessionDescriptor) -> ClientSelectionKind {
        ClientSelectionKind::DirectRust
    }

    fn healthy(&self, _session: &SessionDescriptor) -> ProbeHealth {
        ProbeHealth::CurrentHealthy
    }

    fn host_process_definitely_dead(&self, _session: &SessionDescriptor) -> bool {
        false
    }

    fn host_socket_owner_absent(&self, _session: &SessionDescriptor) -> bool {
        false
    }
}

fn project_windows_managed_create(
    created: CreatedManagedSession,
    cwd: &Path,
    credential_id: Option<String>,
    credential_generation: Option<u64>,
    initial_prompt_accepted: bool,
) -> Result<ManagedCreateSummary, String> {
    project_managed_create(
        &WindowsRuntime,
        created,
        ManagedCreateEcho {
            cwd: Some(cwd.to_string_lossy().into_owned()),
            credential_id,
            credential_generation,
            initial_prompt_accepted,
        },
    )
}

pub(crate) use crate::standalone_create_request::AppStandaloneCreateRequest as WindowsStandaloneCreateRequest;

type WindowsManagedCreatePayload = crate::managed_create_resolution::ManagedCreateCommandPayload;

struct PreparedWindowsManagedCreate {
    request: ManagedCreateRequest,
    replace_current: bool,
    cwd: PathBuf,
    credential_id: Option<String>,
    credential_generation: Option<u64>,
    initial_prompt_accepted: bool,
}

fn prepare_windows_managed_create(
    request: WindowsManagedCreatePayload,
) -> Result<PreparedWindowsManagedCreate, String> {
    let WindowsManagedCreatePayload {
        replace_current,
        idempotency_key,
        session_id,
        workspace_id,
        provider_id,
        conversation_id,
        permission_mode,
        credential_id,
        credential_directory,
        credential_generation,
        cwd,
        command,
        initial_prompt,
        rows,
        columns,
        terminal_env,
        terminal_default_colors,
    } = request;
    let (credential_id, credential_generation) = if replace_current {
        // Windows has no credential-overlay consumer yet. An old credential
        // projection must not reject exact Resume before Hmux can attempt the
        // replacement; the current provider-default profile is launchable.
        (None, None)
    } else {
        reject_unimplemented_credential_overlay(
            credential_id.as_deref(),
            credential_directory.as_deref(),
            credential_generation,
        )?;
        (credential_id, credential_generation)
    };
    if command.trim().is_empty() {
        return Err("managed provider command must not be empty".to_string());
    }
    let cwd = if replace_current && conversation_id.is_some() {
        crate::working_directory::resolve_exact_resume_cwd(&cwd)
            .map_err(|error| format!("resolve managed Hmux cwd failed: {error}"))?
    } else {
        canonical_directory(&cwd, "managed Hmux cwd")?
    };
    let terminal_environment = terminal_env.unwrap_or_default();
    terminal_environment
        .validate()
        .map_err(|error| error.to_string())?;
    let (provider_command, initial_prompt_accepted) = prepare_windows_managed_provider_command(
        &provider_id,
        permission_mode,
        conversation_id.as_deref(),
        &command,
        initial_prompt.as_deref(),
        &cwd,
        &terminal_environment,
    )?;
    let mut create = ManagedCreateRequest::new(
        &idempotency_key,
        session_id,
        workspace_id,
        &provider_id,
        permission_mode,
        &cwd,
        provider_command,
        rows,
        columns,
    )
    .and_then(|create| {
        create.with_required_managed_stop_request_version(
            MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
        )
    })
    .and_then(|create| create.with_terminal_environment(terminal_environment))
    .and_then(|create| create.with_terminal_default_colors(terminal_default_colors))
    .map_err(|error| error.to_string())?;
    create = with_default_provider_state_environment(create)?;
    if let Some(conversation_id) = conversation_id.as_deref() {
        let identity = ProviderConversationIdentitySeed::new(&provider_id, conversation_id)
            .map_err(|error| error.to_string())?;
        create = create
            .with_conversation_identity(identity)
            .map_err(|error| error.to_string())?;
    }
    Ok(PreparedWindowsManagedCreate {
        request: create,
        replace_current,
        cwd,
        credential_id,
        credential_generation,
        initial_prompt_accepted,
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowsManagedShellCreatePayload {
    idempotency_key: String,
    session_id: String,
    workspace_id: String,
    cwd: String,
    rows: u16,
    columns: u16,
    /// `TerminalEnvironment`'s `Debug` shows the variables by name alone.
    terminal_env: Option<TerminalEnvironment>,
    terminal_default_colors: TerminalDefaultColors,
}

pub(crate) struct WindowsManagedShellCreateCommand(WindowsManagedShellCreatePayload);

impl<'de, R: Runtime> CommandArg<'de, R> for WindowsManagedShellCreateCommand {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        deserialize_flat_command(command).map(Self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowsProviderPreflight {
    provider: String,
    command: String,
    ready: bool,
    status: &'static str,
    /// Can quote a shell's or a CLI's own output, and the app shows it.
    #[serde(serialize_with = "dure_team::redact::serialize_redacted")]
    message: String,
    shell: String,
    cwd: String,
    environment_source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolved_path: Option<String>,
    symlink_chain: Vec<String>,
    executable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    version_timeout_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    inherited_no_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_no_color: Option<String>,
    recovery_requires_user_approval: bool,
    suggested_recovery: Vec<String>,
}

struct SurfacePullState {
    initial_records: VecDeque<Vec<u8>>,
    surface: Option<TerminalSurfaceAttachment>,
}

/// The page of a window as it asks for an attachment.
struct AskingPage {
    window_label: String,
    webview_instance_id: String,
    /// How many pages of the window had ended by then.
    pages_ended: u64,
}

struct WindowsSurface {
    window_label: String,
    webview_instance_id: String,
    surface_id: String,
    session: SessionDescriptor,
    delivery: StructuredTerminalDelivery,
    pull: Mutex<SurfacePullState>,
    upstream: TerminalUpstreamHandles,
    departure: TerminalSurfaceDetachHandle,
    interrupt: ConnectionInterrupt,
    active_pull: AtomicBool,
    stopping: AtomicBool,
    ended: AtomicBool,
}

impl WindowsSurface {
    /// Whether this is the pane `surface_id` as the window `window_label`
    /// shows it. A pane that moves between windows is in both for a moment.
    fn shows(&self, window_label: &str, surface_id: &str) -> bool {
        self.window_label == window_label && self.surface_id == surface_id
    }
}

struct PullLease<'a>(&'a AtomicBool);

impl Drop for PullLease<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl WindowsSurface {
    fn enter_pull(&self) -> Result<PullLease<'_>, String> {
        if self.stopping.load(Ordering::Acquire) {
            return Err("hmux_structured_pull_retired: attachment is retired".to_string());
        }
        self.active_pull
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                "hmux_structured_pull_concurrent: one record request is already active".to_string()
            })?;
        if self.stopping.load(Ordering::Acquire) {
            self.active_pull.store(false, Ordering::Release);
            return Err("hmux_structured_pull_retired: attachment is retired".to_string());
        }
        Ok(PullLease(&self.active_pull))
    }

    fn next_record(&self) -> Result<Vec<u8>, String> {
        let _lease = self.enter_pull()?;
        if self.ended.load(Ordering::Acquire) {
            return Err("hmux_structured_pull_ended: terminal stream ended".to_string());
        }
        let mut pull = self
            .pull
            .lock()
            .map_err(|_| "Windows Hmux structured terminal pull state poisoned".to_string())?;
        if let Some(record) = pull.initial_records.pop_front() {
            return Ok(record);
        }
        let surface = pull.surface.as_mut().ok_or_else(|| {
            "hmux_structured_pull_retired: terminal surface is detached".to_string()
        })?;
        match self.delivery.read(surface) {
            Ok(ConnectionRecord::TerminalState(record)) => Ok(record),
            Ok(ConnectionRecord::Control(body)) => {
                let record = encode_control_pull_record(body.as_ref())?;
                if record.terminal {
                    self.ended.store(true, Ordering::Release);
                }
                Ok(record.encoded)
            }
            Err(_) if self.stopping.load(Ordering::Acquire) => {
                Err("hmux_structured_pull_retired: attachment is retired".to_string())
            }
            Err(error) => {
                self.ended.store(true, Ordering::Release);
                Ok(encode_closed_pull_record(&error).encoded)
            }
        }
    }

    fn stop_confirmed(&self) -> Result<(), String> {
        self.stopping.store(true, Ordering::Release);
        let departure = self
            .departure
            .begin_detach()
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", error.code()));
        if departure.is_err() {
            self.interrupt.interrupt();
        }
        let mut pull = self
            .pull
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let detached = pull
            .surface
            .take()
            .map(|surface| {
                if departure.is_ok() {
                    surface.detach_confirmed(SURFACE_DETACH_TIMEOUT)
                } else {
                    surface.detach()
                }
                .map_err(|error| format!("{}: {error}", error.code()))
            })
            .transpose();
        pull.initial_records.clear();
        departure?;
        detached.map(|_| ())
    }
}

pub(crate) struct WindowsHmuxState {
    runtime_override: Option<PathBuf>,
    discovery_override: Option<PathBuf>,
    operations: Mutex<()>,
    surfaces: Mutex<HashMap<String, Arc<WindowsSurface>>>,
    /// How many pages of each window have ended (`end_page`).
    pages_ended: Mutex<HashMap<String, u64>>,
    pending_standalone: Mutex<HashMap<String, CreatedStandaloneSession>>,
}

impl Default for WindowsHmuxState {
    fn default() -> Self {
        Self {
            runtime_override: None,
            discovery_override: None,
            operations: Mutex::new(()),
            surfaces: Mutex::new(HashMap::new()),
            pages_ended: Mutex::new(HashMap::new()),
            pending_standalone: Mutex::new(HashMap::new()),
        }
    }
}

/// Keeps the terminals that the app's windows attach, until they detach them
/// or close.
pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(Arc::new(WindowsHmuxState::default()))
        .on_window_event(end_closed_window)
}

/// A window that closes need not detach its terminals first. One left attached
/// would hold the terminal at that window's size in every other window.
fn end_closed_window<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if matches!(event, WindowEvent::Destroyed) {
        window
            .state::<Arc<WindowsHmuxState>>()
            .end_page(window.label());
    }
}

impl WindowsHmuxState {
    #[cfg(test)]
    fn with_paths(runtime: PathBuf, discovery_root: PathBuf) -> Self {
        Self {
            runtime_override: Some(runtime),
            discovery_override: Some(discovery_root),
            ..Self::default()
        }
    }

    pub(crate) fn runtime(&self) -> Result<PathBuf, String> {
        if let Some(runtime) = self.runtime_override.as_ref() {
            return validate_runtime(runtime, "test runtime override");
        }
        for variable in [
            "HMUX_RUNTIME",
            "HEBBIAN_HMUX_RUNTIME",
            "DURE_HMUX_RUNTIME_BIN",
        ] {
            if let Some(value) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
                return validate_runtime(&PathBuf::from(value), variable);
            }
        }
        let current_executable = std::env::current_exe()
            .map_err(|error| format!("resolve current Windows executable failed: {error}"))?;
        let executable_directory = current_executable
            .parent()
            .ok_or_else(|| "current Windows executable has no containing directory".to_string())?;
        let candidates = [
            executable_directory.join("hmux-runtime.exe"),
            executable_directory.join("hmux-runtime-x86_64-pc-windows-msvc.exe"),
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("binaries/hmux-runtime-x86_64-pc-windows-msvc.exe"),
        ];
        for candidate in candidates {
            if candidate.is_file() {
                return candidate.canonicalize().map_err(|error| {
                    format!("resolve bundled Windows Hmux runtime failed: {error}")
                });
            }
        }
        Err("hmux_windows_runtime_unavailable: bundled hmux-runtime.exe was not found".to_string())
    }

    fn catalog(&self) -> Result<LocalSessionCatalog, String> {
        match self.discovery_override.as_ref() {
            Some(root) => Ok(LocalSessionCatalog::new(root)),
            None => LocalSessionCatalog::from_environment().map_err(client_message),
        }
    }

    fn list_sessions(&self) -> Result<Vec<SessionSummary>, String> {
        let catalog = self.catalog()?;
        let descriptors = catalog.list().map_err(client_message)?;
        Ok(inspect_local_sessions(
            &catalog,
            descriptors,
            EXACT_DISCOVERY_WORKERS,
            LIST_DISCOVERY_BUDGET,
        )
        .into_iter()
        .map(|inspection| project_inspection(&WindowsRuntime, inspection))
        .collect())
    }

    fn inspect_sessions_exact(
        &self,
        targets: Vec<ExactSessionTarget>,
    ) -> Result<Vec<ExactSessionInspectionResult>, String> {
        let selectors = targets
            .into_iter()
            .map(|target| {
                validate_identifier("session id", &target.session_id)?;
                validate_identifier("workspace id", &target.workspace_id)?;
                Ok(SessionSelector::new(
                    target.session_id,
                    Some(target.workspace_id),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let catalog = self.catalog()?;
        let worker = ExactDiscoveryWorker::new(self.runtime()?);
        inspect_local_sessions_exact_isolated(
            &catalog,
            &worker,
            selectors,
            EXACT_DISCOVERY_WORKERS,
            EXACT_DISCOVERY_BUDGET,
        )
        .map(|results| {
            results
                .into_iter()
                .map(|result| project_exact_session_inspection(&WindowsRuntime, result))
                .collect()
        })
        .map_err(|error| error.to_string())
    }

    fn create_standalone(
        &self,
        request: WindowsStandaloneCreateRequest,
    ) -> Result<SessionSummary, String> {
        let command = match request.command_line.as_deref().map(str::trim) {
            Some("") => return Err("standalone command line must be non-empty".to_string()),
            Some(command) => windows_command_line(command),
            None => Vec::new(),
        };
        let (operation, create) = request.prepare(command)?;
        let create = create.with_retirement_policy(
            SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 {
                grace_period_ms: APP_STANDALONE_RETIREMENT_GRACE_MS,
            },
        ).map_err(|error| error.to_string())?;
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        let catalog = self.catalog()?;
        let created = crate::session_checkout::create_standalone(
            self.runtime()?, Some(catalog.discovery_root().to_path_buf()), operation, create,
        )?;
        let descriptor = created.session().descriptor().clone();
        if descriptor.session_class != SessionClass::Standalone {
            return Err("Windows Hmux runtime returned a managed session".to_string());
        }
        self.pending_standalone
            .lock()
            .map_err(|_| "Windows Hmux pending create registry poisoned".to_string())?
            .insert(descriptor.session_id.clone(), created);
        Ok(project_session(&WindowsRuntime, descriptor))
    }

    fn advance_managed_create(
        &self,
        request: WindowsManagedCreatePayload,
    ) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
        let prepared = prepare_windows_managed_create(request)?;
        self.advance_managed_create_request(
            prepared.request,
            prepared.replace_current,
            prepared.cwd,
            prepared.credential_id,
            prepared.credential_generation,
            prepared.initial_prompt_accepted,
        )
    }

    fn create_managed_shell(
        &self,
        request: WindowsManagedShellCreatePayload,
    ) -> Result<ManagedCreateSummary, String> {
        let WindowsManagedShellCreatePayload {
            idempotency_key,
            session_id,
            workspace_id,
            cwd,
            rows,
            columns,
            terminal_env,
            terminal_default_colors,
        } = request;
        let cwd = canonical_directory(&cwd, "managed Hmux shell cwd")?;
        let terminal_environment = terminal_env.unwrap_or_default();
        terminal_environment
            .validate()
            .map_err(|error| error.to_string())?;
        let create = ManagedCreateRequest::new(
            &idempotency_key,
            session_id,
            workspace_id,
            "local-shell",
            PermissionMode::Default,
            &cwd,
            vec![command_processor().to_string_lossy().into_owned()],
            rows,
            columns,
        )
        .and_then(|create| {
            // The managed shell carries no provider-conversation authority;
            // its complete generation fence remains the lifecycle contract.
            create.with_required_managed_stop_request_version(
                MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
            )
        })
        .and_then(|create| create.with_terminal_environment(terminal_environment))
        .and_then(|create| create.with_terminal_default_colors(terminal_default_colors))
        .map_err(|error| error.to_string())?;
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        let created = crate::session_checkout::create(
            self.runtime()?,
            Some(self.catalog()?.discovery_root().to_path_buf()),
            create,
        )?;
        project_windows_managed_create(created, &cwd, None, None, false)
    }

    fn advance_managed_create_request(
        &self,
        request: ManagedCreateRequest,
        replace_current: bool,
        cwd: PathBuf,
        credential_id: Option<String>,
        credential_generation: Option<u64>,
        initial_prompt_accepted: bool,
    ) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        let catalog = self.catalog()?;
        let runtime = self.runtime()?;
        let resolution = project_checkout_advance(crate::session_checkout::advance(
            runtime,
            Some(catalog.discovery_root().to_path_buf()),
            request,
            replace_current,
            false,
            |_| {},
        ))?;
        match resolution {
            ManagedCreateAdvanceCommandResolution::Current { receipt: created } => {
                Ok(ManagedCreateAdvanceCommandResolution::Current {
                    receipt: project_windows_managed_create(
                        created,
                        &cwd,
                        credential_id,
                        credential_generation,
                        initial_prompt_accepted,
                    )?,
                })
            }
            ManagedCreateAdvanceCommandResolution::Advanced { receipt: created } => {
                Ok(ManagedCreateAdvanceCommandResolution::Advanced {
                    receipt: project_windows_managed_create(
                        created,
                        &cwd,
                        credential_id,
                        credential_generation,
                        initial_prompt_accepted,
                    )?,
                })
            }
            ManagedCreateAdvanceCommandResolution::RetrySame {
                reason,
                code,
                message,
            } => Ok(ManagedCreateAdvanceCommandResolution::RetrySame {
                reason,
                code,
                message,
            }),
            ManagedCreateAdvanceCommandResolution::Rejected { code, message } => {
                Ok(ManagedCreateAdvanceCommandResolution::Rejected { code, message })
            }
        }
    }

    /// How many pages of the window `window_label` have ended.
    fn pages_ended(&self, window_label: &str) -> u64 {
        let pages = self
            .pages_ended
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pages.get(window_label).copied().unwrap_or(0)
    }

    /// The page of the window `window_label` as it asks for an attachment.
    fn asking_page(&self, window_label: &str, webview_instance_id: String) -> AskingPage {
        AskingPage {
            window_label: window_label.to_owned(),
            webview_instance_id,
            pages_ended: self.pages_ended(window_label),
        }
    }

    /// Ends what the page of the window `window_label` attached, and says how
    /// many terminals that was. A page whose web process ended detaches
    /// nothing itself, and the page loaded in its place attaches the same
    /// panes again. An attach that had started for the ended page is not
    /// registered after this; one the app had taken but not yet started still
    /// can be, and then stays until the window's page ends again. The Host
    /// hears of each one on its own thread: a detach waits for its answer.
    pub(crate) fn end_page(&self, window_label: &str) -> usize {
        *self
            .pages_ended
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(window_label.to_owned())
            .or_default() += 1;
        let mut ended = Vec::new();
        self.surfaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|_, surface| {
                let stays = surface.window_label != window_label;
                if !stays {
                    ended.push(Arc::clone(surface));
                }
                stays
            });
        let count = ended.len();
        for surface in ended {
            std::thread::spawn(move || {
                let _ = surface.stop_confirmed();
            });
        }
        count
    }

    fn attach_structured_terminal(
        &self,
        page: AskingPage,
        observer_id: String,
        surface_id: String,
        session_id: String,
        workspace_id: Option<String>,
        access: RequestedTerminalSurfaceAccess,
    ) -> Result<StructuredTerminalAttachReceipt, StructuredTerminalAttachFailure> {
        validate_identifier("observer id", &observer_id).map_err(|error| {
            StructuredTerminalAttachFailure::adapter("hmux_structured_attach_invalid", error)
        })?;
        validate_identifier("webview instance id", &page.webview_instance_id).map_err(|error| {
            StructuredTerminalAttachFailure::adapter("hmux_structured_attach_invalid", error)
        })?;
        validate_identifier("surface id", &surface_id).map_err(|error| {
            StructuredTerminalAttachFailure::adapter("hmux_structured_attach_invalid", error)
        })?;
        validate_identifier("session id", &session_id).map_err(|error| {
            StructuredTerminalAttachFailure::adapter("hmux_structured_attach_invalid", error)
        })?;
        if let Some(workspace_id) = workspace_id.as_deref() {
            validate_identifier("workspace id", workspace_id).map_err(|error| {
                StructuredTerminalAttachFailure::adapter("hmux_structured_attach_invalid", error)
            })?;
        }
        let _operation = self.operations.lock().map_err(|_| {
            StructuredTerminalAttachFailure::adapter(
                "hmux_structured_registry_failed",
                "Windows Hmux operation lock poisoned",
            )
        })?;
        {
            let surfaces = self.surfaces.lock().map_err(|_| {
                StructuredTerminalAttachFailure::adapter(
                    "hmux_structured_registry_failed",
                    "Windows Hmux structured terminal registry poisoned",
                )
            })?;
            if surfaces.contains_key(&observer_id)
                || surfaces
                    .values()
                    .any(|surface| surface.shows(&page.window_label, &surface_id))
            {
                return Err(StructuredTerminalAttachFailure::adapter(
                    "hmux_structured_attach_conflict",
                    "observer or surface is already attached",
                ));
            }
        }
        let pending_session = self
            .pending_standalone
            .lock()
            .map_err(|_| {
                StructuredTerminalAttachFailure::adapter(
                    "hmux_structured_registry_failed",
                    "Windows Hmux pending create registry poisoned",
                )
            })?
            .get(&session_id)
            .filter(|created| {
                workspace_id.as_deref().is_none_or(|workspace_id| {
                    created.session().descriptor().workspace_id.as_str() == workspace_id
                })
            })
            .map(|created| created.session().clone());
        let session = match pending_session {
            Some(session) => session,
            None => {
                let catalog = self.catalog().map_err(|error| {
                    StructuredTerminalAttachFailure::adapter("hmux_catalog_failed", error)
                })?;
                let selector = SessionSelector::new(session_id, workspace_id);
                let discovered = catalog
                    .open(&selector)
                    .map_err(StructuredTerminalAttachFailure::from)?;
                match discovered.descriptor().session_class {
                    SessionClass::Standalone => Ok(discovered),
                    SessionClass::Managed => catalog.open_current_managed(&selector),
                }
                .map_err(StructuredTerminalAttachFailure::from)?
            }
        };
        let descriptor = session.descriptor().clone();
        let connection = session
            .connect_with_options(TerminalSurfaceAttachment::connection_options(
                access.surface_access(),
                None,
            ))
            .map_err(StructuredTerminalAttachFailure::from)?;
        let surface = TerminalSurfaceAttachment::from_connection(connection)
            .map_err(StructuredTerminalAttachFailure::from)?;
        let frame = surface.current_frame().clone();
        let selected_capabilities = surface.selected_capabilities().to_vec();
        let delivery = access.delivery(&page.webview_instance_id);
        // Windows binds no provider credentials to a conversation yet, so it
        // observes nothing before the identity record is encoded.
        let initial_records = encode_initial_records(&surface, &delivery, |_| {}).map_err(|error| {
            StructuredTerminalAttachFailure::adapter(
                "hmux_structured_record_encoding_failed",
                error,
            )
        })?;
        let initial_delivery_record_count = initial_records.len();
        let attached = Arc::new(WindowsSurface {
            window_label: page.window_label,
            webview_instance_id: page.webview_instance_id,
            surface_id,
            session: descriptor.clone(),
            delivery,
            upstream: surface.upstream_handles(),
            departure: surface.detach_handle(),
            interrupt: surface
                .interrupt_handle()
                .map_err(StructuredTerminalAttachFailure::from)?,
            pull: Mutex::new(SurfacePullState {
                initial_records,
                surface: Some(surface),
            }),
            active_pull: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let mut surfaces = self.surfaces.lock().map_err(|_| {
            StructuredTerminalAttachFailure::adapter(
                "hmux_structured_registry_failed",
                "Windows Hmux structured terminal registry poisoned",
            )
        })?;
        if surfaces.contains_key(&observer_id)
            || surfaces
                .values()
                .any(|surface| surface.shows(&attached.window_label, &attached.surface_id))
            || self.pages_ended(&attached.window_label) != page.pages_ended
        {
            drop(surfaces);
            let _ = attached.stop_confirmed();
            return Err(StructuredTerminalAttachFailure::adapter(
                "hmux_structured_attach_conflict",
                "observer or surface was attached concurrently, or the page that asked has ended",
            ));
        }
        surfaces.insert(observer_id, attached);
        self.pending_standalone
            .lock()
            .map_err(|_| {
                StructuredTerminalAttachFailure::adapter(
                    "hmux_structured_registry_failed",
                    "Windows Hmux pending create registry poisoned",
                )
            })?
            .remove(&descriptor.session_id);
        Ok(StructuredTerminalAttachReceipt {
            terminal_epoch: frame.terminal_epoch().to_string(),
            through_output_seq: frame.through_output_seq().to_string(),
            state_revision: frame.state_revision().to_string(),
            initial_delivery_record_count,
            selected_capabilities,
            backend_command_us: None,
            max_cells: None,
            session: Some(project_session(&WindowsRuntime, descriptor)),
        })
    }

    fn next_structured_terminal_record(
        &self,
        observer_id: &str,
        webview_instance_id: &str,
    ) -> Result<Vec<u8>, String> {
        validate_identifier("observer id", observer_id)?;
        validate_identifier("webview instance id", webview_instance_id)?;
        let surface = self.surface(observer_id)?;
        if surface.webview_instance_id != webview_instance_id {
            return Err(
                "hmux_structured_pull_retired: attachment belongs to another WebView generation"
                    .to_string(),
            );
        }
        surface.next_record()
    }

    fn structured_terminal_upstream(
        &self,
        observer_id: &str,
        record: Vec<u8>,
    ) -> Result<String, String> {
        validate_identifier("observer id", observer_id)?;
        let surface = self.surface(observer_id)?;
        if surface.stopping.load(Ordering::Acquire) || surface.ended.load(Ordering::Acquire) {
            return Err("hmux_structured_upstream_retired: attachment is retired".to_string());
        }
        surface.delivery.expect_answer();
        surface
            .upstream
            .send_envelope(&record)
            .map(|record_id| record_id.to_string())
            .map_err(client_message)
    }

    fn set_structured_terminal_background(
        &self,
        observer_id: &str,
        background: bool,
    ) -> Result<(), String> {
        validate_identifier("observer id", observer_id)?;
        let surfaces = self
            .surfaces
            .lock()
            .map_err(|_| "Windows Hmux structured terminal registry poisoned".to_string())?;
        if let Some(surface) = surfaces.get(observer_id) {
            surface.delivery.set_background(background);
        }
        Ok(())
    }

    fn detach_structured_terminal(&self, observer_id: &str) -> Result<(), String> {
        validate_identifier("observer id", observer_id)?;
        let surface = self
            .surfaces
            .lock()
            .map_err(|_| "Windows Hmux structured terminal registry poisoned".to_string())?
            .remove(observer_id);
        match surface {
            Some(surface) => surface.stop_confirmed(),
            None => Ok(()),
        }
    }

    fn surface(&self, observer_id: &str) -> Result<Arc<WindowsSurface>, String> {
        self.surfaces
            .lock()
            .map_err(|_| "Windows Hmux structured terminal registry poisoned".to_string())?
            .get(observer_id)
            .cloned()
            .ok_or_else(|| "hmux_structured_pull_retired: attachment is not registered".to_string())
    }

    fn abandon_unpresented_creation(
        &self,
        session_id: String,
        workspace_id: String,
    ) -> Result<PaneDepartureReceipt, String> {
        validate_identifier("session id", &session_id)?;
        validate_identifier("workspace id", &workspace_id)?;
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        let created = self
            .pending_standalone
            .lock()
            .map_err(|_| "Windows Hmux pending create registry poisoned".to_string())?
            .remove(&session_id);
        let Some(created) = created else {
            return Ok(preserved_receipt("creation_authority_unavailable", None));
        };
        if created.session().descriptor().workspace_id != workspace_id {
            self.pending_standalone
                .lock()
                .map_err(|_| "Windows Hmux pending create registry poisoned".to_string())?
                .insert(session_id, created);
            return Ok(preserved_receipt("generation_changed", None));
        }
        let policy = created.session().descriptor().retirement_policy;
        Ok(match created.abandon_unpresented_creation() {
            Ok(receipt) => project_receipt(receipt, policy),
            Err(error) => preserved_receipt(error.code(), policy),
        })
    }

    fn pane_attachment_status(
        &self,
        owner_id: String,
        session_id: String,
        workspace_id: String,
    ) -> Result<PaneAttachmentStatus, String> {
        validate_identifier("pane owner id", &owner_id)?;
        validate_identifier("session id", &session_id)?;
        validate_identifier("workspace id", &workspace_id)?;
        let observer_attached = self
            .surfaces
            .lock()
            .map_err(|_| "Windows Hmux structured terminal registry poisoned".to_string())?
            .values()
            .any(|surface| {
                surface_matches_pane(surface, &owner_id, &session_id, &workspace_id)
                    && !surface.stopping.load(Ordering::Acquire)
                    && !surface.ended.load(Ordering::Acquire)
            });
        Ok(PaneAttachmentStatus {
            owner_id,
            session_id,
            workspace_id,
            state: if observer_attached {
                "attached"
            } else {
                "detached"
            },
            observer_attached,
            controller_attached: false,
        })
    }

    fn depart_pane_gracefully(
        &self,
        owner_id: String,
        session_id: String,
        workspace_id: String,
    ) -> Result<PaneDepartureReceipt, String> {
        validate_identifier("pane owner id", &owner_id)?;
        validate_identifier("session id", &session_id)?;
        validate_identifier("workspace id", &workspace_id)?;
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        // Two windows can hold a pane that moves, and it leaves both.
        let mut attached = Vec::new();
        self.surfaces
            .lock()
            .map_err(|_| "Windows Hmux structured terminal registry poisoned".to_string())?
            .retain(|_, surface| {
                let leaves = surface_matches_pane(surface, &owner_id, &session_id, &workspace_id);
                if leaves {
                    attached.push(Arc::clone(surface));
                }
                !leaves
            });
        let Some(attached_generation) = attached.first().map(|surface| surface.session.clone())
        else {
            return Ok(preserved_receipt("not_attached", None));
        };
        let unconfirmed = attached
            .iter()
            .filter(|surface| surface.stop_confirmed().is_err())
            .count();
        if unconfirmed > 0 {
            return Ok(preserved_receipt(
                "observer_detach_ack_unavailable",
                attached_generation.retirement_policy,
            ));
        }
        let catalog = self.catalog()?;
        let selector = SessionSelector::new(session_id, Some(workspace_id));
        let session = match catalog.open(&selector) {
            Ok(session) => session,
            Err(error) if error.is_session_absent() => {
                return Ok(preserved_receipt("session_absent", None));
            }
            Err(error) => {
                return Ok(preserved_receipt(
                    error.code(),
                    attached_generation.retirement_policy,
                ));
            }
        };
        let policy = session.descriptor().retirement_policy;
        if !attached_generation.same_generation(session.descriptor()) {
            return Ok(preserved_receipt("generation_changed", policy));
        }
        Ok(match session.depart_gracefully() {
            Ok(receipt) => project_receipt(receipt, policy),
            Err(error) => preserved_receipt(error.code(), policy),
        })
    }

    fn command_input(
        &self,
        request: HmuxCommandInputRequest,
    ) -> Result<HmuxCommandInputReceipt, HmuxInputFailure> {
        let mut surface = self.command_input_writer(
            &request.session_id,
            &request.workspace_id,
            request.expected_fence.as_ref(),
        )?;
        let projected = send_command_input(
            &mut surface,
            request.text,
            request.submit,
            request.draft_guard_wait_ms,
            COMMAND_INPUT_TIMEOUT,
        )?;
        let _ = surface.detach();
        Ok(projected)
    }

    fn initial_agent_prompt(
        &self,
        request: HmuxInitialAgentPromptRequest,
    ) -> Result<HmuxInitialAgentPromptReceipt, HmuxInputFailure> {
        let (catalog, selector) = self.input_target(&request.session_id, &request.workspace_id)?;
        let provider_id = catalog
            .find(&selector)
            .map_err(HmuxInputFailure::from_client)?
            .provider_id;
        let fence = input_fence(
            &request.session_id,
            &request.workspace_id,
            &request.expected_fence,
        )?;
        let mut surface = TerminalSurfaceAttachment::connect_local_agent_prompt(&catalog, &fence)
            .map_err(HmuxInputFailure::from_client)?;
        let projected = send_fresh_agent_prompt(
            &mut surface,
            dure_provider_adapter::NativeProviderLaunch::Direct,
            &provider_id,
            request.prompt,
            COMMAND_INPUT_TIMEOUT,
        )?;
        let _ = surface.detach();
        Ok(projected)
    }

    fn command_input_writer(
        &self,
        session_id: &str,
        workspace_id: &str,
        expected_fence: Option<&ManagedStopFence>,
    ) -> Result<TerminalSurfaceAttachment, HmuxInputFailure> {
        let (catalog, selector) = self.input_target(session_id, workspace_id)?;
        let descriptor = catalog
            .find(&selector)
            .map_err(HmuxInputFailure::from_client)?;
        let session = match descriptor.session_class {
            SessionClass::Managed => {
                let expected = expected_fence.ok_or_else(|| {
                    HmuxInputFailure::not_written(
                        "hmux_expected_generation_required",
                        "managed command input requires a complete generation fence",
                    )
                })?;
                let fence = input_fence(session_id, workspace_id, expected)?;
                catalog
                    .open_current_managed_for_mutation(&selector, &fence)
                    .map_err(HmuxInputFailure::from_client)?
            }
            SessionClass::Standalone => {
                if expected_fence.is_some() {
                    return Err(HmuxInputFailure::not_written(
                        "hmux_command_input_fence_invalid",
                        "standalone command input must not carry a managed fence",
                    ));
                }
                catalog
                    .open(&selector)
                    .map_err(HmuxInputFailure::from_client)?
            }
        };
        let connection = session
            .connect_with_options(TerminalSurfaceAttachment::connection_options(
                TerminalSurfaceAccess::Writer,
                None,
            ))
            .map_err(HmuxInputFailure::from_client)?;
        TerminalSurfaceAttachment::from_connection(connection)
            .map_err(HmuxInputFailure::from_client)
    }

    fn input_target(
        &self,
        session_id: &str,
        workspace_id: &str,
    ) -> Result<(LocalSessionCatalog, SessionSelector), HmuxInputFailure> {
        let selector = input_selector(session_id, workspace_id)?;
        let catalog = self
            .catalog()
            .map_err(|message| HmuxInputFailure::not_written("hmux_catalog_failed", message))?;
        Ok((catalog, selector))
    }

    fn terminate_standalone(&self, session_id: &str, workspace_id: &str) -> Result<(), String> {
        validate_identifier("session id", session_id)?;
        validate_identifier("workspace id", workspace_id)?;
        let catalog = self.catalog()?;
        let session = match catalog.open(&SessionSelector::new(
            session_id,
            Some(workspace_id.to_string()),
        )) {
            Ok(session) => session,
            Err(error) if error.is_session_absent() => return Ok(()),
            Err(error) => return Err(client_message(error)),
        };
        session
            .terminate_standalone(&catalog, Duration::from_secs(5))
            .map_err(client_message)
    }

    fn terminate_exact(
        &self,
        session_id: &str,
        workspace_id: &str,
        terminal_epoch: &str,
        session_class: SessionClass,
    ) -> Result<crate::hmux_exact_termination::ExactSessionTerminationReceipt, String> {
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        let catalog = self.catalog()?;
        crate::hmux_exact_termination::terminate_exact_session(
            &catalog,
            session_id,
            workspace_id,
            terminal_epoch,
            session_class,
            Duration::from_secs(5),
            |descriptor, stop_id| {
                let receipt = self.stop_managed_locked(
                    stop_id,
                    descriptor.session_id.clone(),
                    descriptor.workspace_id.clone(),
                    ManagedStopFence::of(descriptor),
                )?;
                Ok(receipt.outcome())
            },
        )
    }

    fn stop_managed(
        &self,
        stop_id: String,
        session_id: String,
        workspace_id: String,
        expected_fence: ManagedStopFence,
    ) -> Result<hmux_client::ManagedStopReceipt, String> {
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        self.stop_managed_locked(stop_id, session_id, workspace_id, expected_fence)
    }

    fn stop_managed_locked(
        &self,
        stop_id: String,
        session_id: String,
        workspace_id: String,
        expected_fence: ManagedStopFence,
    ) -> Result<hmux_client::ManagedStopReceipt, String> {
        validate_identifier("managed stop id", &stop_id)?;
        validate_identifier("session id", &session_id)?;
        validate_identifier("workspace id", &workspace_id)?;
        expected_fence.validate()?;
        let channel_epoch = expected_fence
            .channel_epoch
            .parse::<u64>()
            .map_err(|_| "managed stop channel epoch is invalid".to_string())?;
        let runtime = self.runtime()?;
        let working_directory = runtime
            .parent()
            .ok_or_else(|| "Windows Hmux runtime has no containing directory".to_string())?;
        let catalog = self.catalog()?;
        let request = ManagedStopRequest::new(stop_id, session_id, workspace_id)
            .and_then(|request| {
                request.with_expected_fence(
                    expected_fence.runner_principal,
                    expected_fence.runner_instance,
                    channel_epoch,
                    expected_fence.host_instance_id,
                    expected_fence.terminal_epoch,
                )
            })
            .map_err(|error| error.to_string())?;
        ManagedSessionStopper::new(&runtime, working_directory)
            .with_discovery_root(catalog.discovery_root())
            .stop(request)
            .map_err(client_message)
    }

    fn stop_managed_create_chain_v2(
        &self,
        idempotency_key: String,
        session_id: String,
        workspace_id: String,
    ) -> Result<ManagedCreateChainStopReceiptV2, String> {
        let root = ManagedCreateReconcileRequest::new(
            idempotency_key,
            session_id,
            workspace_id,
        )
        .map_err(|error| error.to_string())?;
        let runtime = self.runtime()?;
        let catalog = self.catalog()?;
        let _operation = self
            .operations
            .lock()
            .map_err(|_| "Windows Hmux operation lock poisoned".to_string())?;
        crate::session_checkout::close(
            runtime,
            Some(catalog.discovery_root().to_path_buf()),
            root,
        )
    }
}

fn deserialize_flat_command<T, R>(command: CommandItem<'_, R>) -> Result<T, InvokeError>
where
    T: serde::de::DeserializeOwned,
    R: Runtime,
{
    match command.message.payload() {
        InvokeBody::Json(value) => {
            serde_json::from_value(value.clone()).map_err(InvokeError::from_error)
        }
        InvokeBody::Raw(_) => Err(InvokeError::from(
            "Windows Hmux command requires a JSON payload".to_string(),
        )),
    }
}

fn surface_matches_pane(
    surface: &WindowsSurface,
    owner_id: &str,
    session_id: &str,
    workspace_id: &str,
) -> bool {
    let owner_matches = surface.surface_id == owner_id
        || surface.surface_id.strip_suffix("-view") == Some(owner_id);
    owner_matches
        && surface.session.session_id == session_id
        && surface.session.workspace_id == workspace_id
}

fn run_provider_preflight(
    provider: String,
    command: String,
    cwd: String,
    terminal_env: Option<BTreeMap<String, Option<String>>>,
) -> Result<WindowsProviderPreflight, String> {
    validate_provider_token("provider id", &provider)?;
    validate_provider_token("provider command", &command)?;
    let cwd = canonical_directory(&cwd, "provider preflight cwd")?;
    let terminal_environment = TerminalEnvironment::new(terminal_env.unwrap_or_default())
        .map_err(|error| error.to_string())?;
    let shell = command_processor();
    let inherited_no_color = std::env::var("NO_COLOR").ok();
    let effective_no_color = terminal_environment
        .values()
        .get("NO_COLOR")
        .cloned()
        .unwrap_or_else(|| inherited_no_color.clone());
    let path = std::env::var("PATH").ok();
    let mut result = WindowsProviderPreflight {
        provider: provider.clone(),
        command: command.clone(),
        ready: false,
        status: "not_found",
        message: format!("{command} was not found in the Windows process PATH"),
        shell: shell.to_string_lossy().into_owned(),
        cwd: cwd.to_string_lossy().into_owned(),
        environment_source: "login_shell",
        path,
        command_path: None,
        resolved_path: None,
        symlink_chain: Vec::new(),
        executable: false,
        version: None,
        version_timeout_ms: PROVIDER_VERSION_TIMEOUT.as_millis() as u64,
        inherited_no_color,
        effective_no_color,
        recovery_requires_user_approval: true,
        suggested_recovery: vec![
            "Install the provider CLI for this Windows user or add it to PATH, then retry."
                .to_string(),
        ],
    };
    let resolved_command = match resolve_windows_command(&command, &cwd, &terminal_environment) {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return Ok(result),
        Err(crate::provider_preflight::CommandFailure::Timeout) => {
            result.status = "environment_timeout";
            result.message = "Windows provider PATH lookup timed out".to_string();
            return Ok(result);
        }
        Err(crate::provider_preflight::CommandFailure::Failed(message)) => {
            result.status = "environment_failed";
            result.message = message;
            return Ok(result);
        }
    };
    result.command_path = Some(
        resolved_command
            .command_path
            .to_string_lossy()
            .into_owned(),
    );
    result.resolved_path = Some(
        resolved_command
            .resolved_path
            .to_string_lossy()
            .into_owned(),
    );
    result.executable = true;

    let mut version = provider_version_command(&resolved_command.resolved_path, &shell);
    version.current_dir(&cwd);
    apply_terminal_environment(&mut version, &terminal_environment);
    match crate::provider_preflight::run_command(
        &mut version,
        PROVIDER_VERSION_TIMEOUT,
        PROVIDER_VERSION_OUTPUT_LIMIT,
    ) {
        Ok(output) if output.status.success() => {
            let version = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("version reported without text")
                .to_string();
            result.ready = true;
            result.status = "ready";
            result.message = format!("{provider} provider is ready");
            result.version = Some(version);
            result.recovery_requires_user_approval = false;
            result.suggested_recovery.clear();
        }
        Ok(output) => {
            result.status = "version_failed";
            result.message = format!(
                "{} --version exited with code {}",
                resolved_command.resolved_path.display(),
                output.status.code().unwrap_or(-1)
            );
            result.suggested_recovery = vec![
                "Inspect or reinstall the reported executable only after user approval."
                    .to_string(),
            ];
        }
        Err(crate::provider_preflight::CommandFailure::Timeout) => {
            result.status = "version_timeout";
            result.message = format!(
                "{} --version exceeded the {} ms timeout",
                resolved_command.resolved_path.display(),
                PROVIDER_VERSION_TIMEOUT.as_millis()
            );
            result.suggested_recovery = vec![
                "Run the reported executable's --version command manually and inspect why it blocks."
                    .to_string(),
            ];
        }
        Err(crate::provider_preflight::CommandFailure::Failed(message)) => {
            result.status = "version_failed";
            result.message = message;
            result.suggested_recovery = vec![
                "Inspect or reinstall the reported executable only after user approval."
                    .to_string(),
            ];
        }
    }
    Ok(result)
}

fn provider_version_command(executable: &Path, shell: &Path) -> Command {
    let extension = executable
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
        let mut command = Command::new(shell);
        command
            .arg("/D")
            .arg("/Q")
            .arg("/C")
            .arg(executable)
            .arg("--version");
        command
    } else {
        let mut command = Command::new(executable);
        command.arg("--version");
        command
    }
}

#[tauri::command]
pub(crate) async fn provider_preflight(
    provider: String,
    command: String,
    cwd: String,
    terminal_env: Option<BTreeMap<String, Option<String>>>,
) -> Result<WindowsProviderPreflight, String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_provider_preflight(provider, command, cwd, terminal_env)
    })
    .await
    .map_err(|error| format!("Windows provider preflight task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_list_sessions(
    state: State<'_, Arc<WindowsHmuxState>>,
) -> Result<Vec<SessionSummary>, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.list_sessions())
        .await
        .map_err(|error| format!("list Windows Hmux sessions task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_inspect_sessions_exact(
    state: State<'_, Arc<WindowsHmuxState>>,
    targets: Vec<ExactSessionTarget>,
) -> Result<Vec<ExactSessionInspectionResult>, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.inspect_sessions_exact(targets))
        .await
        .map_err(|error| format!("inspect exact Windows Hmux sessions task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_standalone_create(
    state: State<'_, Arc<WindowsHmuxState>>,
    request: WindowsStandaloneCreateRequest,
) -> Result<SessionSummary, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.create_standalone(request))
        .await
        .map_err(|error| format!("create standalone Windows Hmux session task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_standalone_abandon_unpresented(
    state: State<'_, Arc<WindowsHmuxState>>,
    session_id: String,
    workspace_id: String,
) -> Result<PaneDepartureReceipt, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.abandon_unpresented_creation(session_id, workspace_id)
    })
    .await
    .map_err(|error| format!("abandon standalone Windows Hmux session task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_pane_depart_gracefully(
    state: State<'_, Arc<WindowsHmuxState>>,
    owner_id: String,
    session_id: String,
    workspace_id: String,
) -> Result<PaneDepartureReceipt, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.depart_pane_gracefully(owner_id, session_id, workspace_id)
    })
    .await
    .map_err(|error| format!("depart Windows Hmux pane task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_pane_attachment_status(
    state: State<'_, Arc<WindowsHmuxState>>,
    owner_id: String,
    session_id: String,
    workspace_id: String,
) -> Result<PaneAttachmentStatus, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.pane_attachment_status(owner_id, session_id, workspace_id)
    })
    .await
    .map_err(|error| format!("inspect Windows Hmux pane attachment task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_managed_create_advance_v1(
    state: State<'_, Arc<WindowsHmuxState>>,
    request: WindowsManagedCreatePayload,
    broker_timing: Option<bool>,
) -> Result<ManagedCreateAdvanceCommandResolution<ManagedCreateSummary>, String> {
    if broker_timing == Some(true) {
        return Ok(ManagedCreateAdvanceCommandResolution::Rejected {
            code: "managed_broker_timing_unavailable".into(),
            message: "Managed broker timing is unavailable on Windows".into(),
        });
    }
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.advance_managed_create(request))
        .await
        .map_err(|error| format!("create managed Windows Hmux session task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_managed_shell_create(
    state: State<'_, Arc<WindowsHmuxState>>,
    payload: WindowsManagedShellCreateCommand,
) -> Result<ManagedCreateSummary, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.create_managed_shell(payload.0))
        .await
        .map_err(|error| format!("create managed Windows Hmux shell task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_structured_terminal_attach(
    window: WebviewWindow,
    observer_id: String,
    webview_instance_id: String,
    surface_id: String,
    session_id: String,
    workspace_id: Option<String>,
    access: RequestedTerminalSurfaceAccess,
) -> Result<StructuredTerminalAttachReceipt, StructuredTerminalAttachFailure> {
    let state = Arc::clone(window.state::<Arc<WindowsHmuxState>>().inner());
    let page = state.asking_page(window.label(), webview_instance_id);
    tauri::async_runtime::spawn_blocking(move || {
        state.attach_structured_terminal(
            page,
            observer_id,
            surface_id,
            session_id,
            workspace_id,
            access,
        )
    })
    .await
    .map_err(|error| {
        StructuredTerminalAttachFailure::adapter(
            "hmux_structured_attach_task_failed",
            format!("attach Windows structured terminal task failed: {error}"),
        )
    })?
}

#[tauri::command]
pub(crate) async fn hmux_structured_terminal_next(
    state: State<'_, Arc<WindowsHmuxState>>,
    observer_id: String,
    webview_instance_id: String,
) -> Result<Response, String> {
    let state = Arc::clone(state.inner());
    let record = tauri::async_runtime::spawn_blocking(move || {
        state.next_structured_terminal_record(&observer_id, &webview_instance_id)
    })
    .await
    .map_err(|error| format!("read Windows structured terminal task failed: {error}"))??;
    Ok(Response::new(record))
}

#[tauri::command]
pub(crate) async fn hmux_structured_terminal_detach(
    state: State<'_, Arc<WindowsHmuxState>>,
    observer_id: String,
) -> Result<(), String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.detach_structured_terminal(&observer_id))
        .await
        .map_err(|error| format!("detach Windows structured terminal task failed: {error}"))?
}

#[tauri::command]
pub(crate) fn hmux_structured_terminal_upstream(
    state: State<'_, Arc<WindowsHmuxState>>,
    observer_id: String,
    record: Vec<u8>,
) -> Result<String, String> {
    state.structured_terminal_upstream(&observer_id, record)
}

/// Says whether the person works in another pane, which paces this one's
/// frames. A retired observer is no error: its pane is being replaced.
#[tauri::command]
pub(crate) fn hmux_structured_terminal_set_background(
    state: State<'_, Arc<WindowsHmuxState>>,
    observer_id: String,
    background: bool,
) -> Result<(), String> {
    state.set_structured_terminal_background(&observer_id, background)
}

#[tauri::command]
pub(crate) async fn hmux_command_input(
    state: State<'_, Arc<WindowsHmuxState>>,
    request: HmuxCommandInputRequest,
) -> Result<HmuxCommandInputReceipt, HmuxInputFailure> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.command_input(request))
        .await
        .map_err(|error| {
            HmuxInputFailure::unknown("hmux_command_input_task_failed", error.to_string())
        })?
}

#[tauri::command]
pub(crate) async fn hmux_initial_agent_prompt(
    state: State<'_, Arc<WindowsHmuxState>>,
    request: HmuxInitialAgentPromptRequest,
) -> Result<HmuxInitialAgentPromptReceipt, HmuxInputFailure> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || state.initial_agent_prompt(request))
        .await
        .map_err(|error| {
            HmuxInputFailure::unknown(
                "hmux_initial_agent_prompt_task_failed",
                error.to_string(),
            )
        })?
}

#[tauri::command]
pub(crate) async fn hmux_standalone_terminate(
    state: State<'_, Arc<WindowsHmuxState>>,
    session_id: String,
    workspace_id: String,
) -> Result<(), String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.terminate_standalone(&session_id, &workspace_id)
    })
    .await
    .map_err(|error| format!("terminate standalone Windows Hmux task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_session_terminate_exact(
    state: State<'_, Arc<WindowsHmuxState>>,
    session_id: String,
    workspace_id: String,
    terminal_epoch: String,
    session_class: SessionClass,
) -> Result<crate::hmux_exact_termination::ExactSessionTerminationReceipt, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.terminate_exact(&session_id, &workspace_id, &terminal_epoch, session_class)
    })
    .await
    .map_err(|error| format!("terminate exact Windows Hmux task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_managed_stop(
    state: State<'_, Arc<WindowsHmuxState>>,
    stop_id: String,
    session_id: String,
    workspace_id: String,
    expected_fence: ManagedStopFence,
) -> Result<hmux_client::ManagedStopReceipt, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.stop_managed(stop_id, session_id, workspace_id, expected_fence)
    })
    .await
    .map_err(|error| format!("stop managed Windows Hmux task failed: {error}"))?
}

#[tauri::command]
pub(crate) async fn hmux_managed_create_chain_stop_v2(
    state: State<'_, Arc<WindowsHmuxState>>,
    idempotency_key: String,
    session_id: String,
    workspace_id: String,
) -> Result<ManagedCreateChainStopReceiptV2, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        state.stop_managed_create_chain_v2(idempotency_key, session_id, workspace_id)
    })
    .await
    .map_err(|error| format!("stop managed Windows Hmux create chain task failed: {error}"))?
}

fn validate_runtime(path: &Path, source: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() || !path.is_file() {
        return Err(format!(
            "hmux_windows_runtime_invalid: {source} must name an absolute runtime executable"
        ));
    }
    path.canonicalize()
        .map_err(|error| format!("resolve Windows Hmux runtime failed: {error}"))
}

fn canonical_directory(path: &str, label: &str) -> Result<PathBuf, String> {
    let path =
        std::fs::canonicalize(path).map_err(|error| format!("resolve {label} failed: {error}"))?;
    if !path.is_dir() {
        return Err(format!("{label} must be a directory"));
    }
    Ok(path)
}

fn reject_unimplemented_credential_overlay(
    credential_id: Option<&str>,
    credential_directory: Option<&str>,
    credential_generation: Option<u64>,
) -> Result<(), String> {
    if credential_id.is_some() || credential_directory.is_some() || credential_generation.is_some()
    {
        return Err(
            "windows_credential_overlay_unsupported: native Windows credential profiles are not implemented"
                .to_string(),
        );
    }
    Ok(())
}

fn with_default_provider_state_environment(
    request: ManagedCreateRequest,
) -> Result<ManagedCreateRequest, String> {
    let Some(policy) = provider_credential_environment_policy_v1(request.provider_id()) else {
        return Ok(request);
    };
    let environment = ProviderStateEnvironment::from_mutations(
        BTreeMap::new(),
        policy
            .state_roots()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    )
    .map_err(|error| error.to_string())?;
    request
        .with_provider_state_environment(environment)
        .map_err(|error| error.to_string())
}

fn validate_provider_token(label: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(format!("{label} is invalid"));
    }
    Ok(())
}

fn client_message(error: ClientError) -> String {
    format!("{}: {error}", error.code())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;
    use terminal_state_protocol::{
        decode_record, encode_record_for_minor, input_intent, input_receipt, resize_receipt,
        terminal_state_record, InputIntent, ResizeInputIntent, TerminalStateRecord,
        TextInputIntent, ENVELOPE_MAGIC,
    };

    #[test]
    fn a_page_that_ends_counts_for_its_own_window() {
        let state = WindowsHmuxState::default();
        let asked = state.asking_page("main", "page-1".to_string());

        assert_eq!(state.end_page("another-window"), 0);
        assert_eq!(state.pages_ended("main"), asked.pages_ended);

        assert_eq!(state.end_page("main"), 0);
        assert_eq!(state.pages_ended("main"), asked.pages_ended + 1);
        let next_page = state.asking_page("main", "page-2".to_string());
        assert_eq!(next_page.pages_ended, asked.pages_ended + 1);
    }

    #[test]
    fn a_window_that_closes_ends_what_its_page_attached() {
        use crate::full_window::test_support;
        let app = test_support::app(configure(tauri::test::mock_builder()));
        let torn_out = test_support::window(&app, "win-1-0");
        let torn_out = torn_out.as_ref().window();
        let state = app.state::<Arc<WindowsHmuxState>>();

        end_closed_window(&torn_out, &WindowEvent::Focused(false));
        assert_eq!(state.pages_ended("win-1-0"), 0);
        end_closed_window(&torn_out, &WindowEvent::Destroyed);
        assert_eq!(state.pages_ended("win-1-0"), 1);
        assert_eq!(state.pages_ended("main"), 0);
    }

    #[test]
    fn managed_create_projects_default_provider_state_authority() {
        for (provider_id, state_roots) in [
            ("codex", &["CODEX_HOME", "CODEX_SQLITE_HOME"][..]),
            ("claude", &["CLAUDE_CONFIG_DIR", "ANTHROPIC_CONFIG_DIR"][..]),
            ("kimi", &["KIMI_CODE_HOME"][..]),
        ] {
            let request = ManagedCreateRequest::new(
                "windows-default-profile",
                "session-default-profile",
                "workspace-default-profile",
                provider_id,
                PermissionMode::Default,
                r"C:\work",
                vec![provider_id.to_string()],
                24,
                80,
            )
            .unwrap();
            let request = with_default_provider_state_environment(request).unwrap();

            assert!(request.provider_state_environment().values().is_empty());
            assert_eq!(
                request.provider_state_environment().removals().len(),
                state_roots.len()
            );
            let serialized = serde_json::to_value(&request).unwrap();
            let mutations = serialized["providerStateEnvironment"].as_object().unwrap();
            assert_eq!(mutations.len(), state_roots.len());
            for state_root in state_roots {
                assert_eq!(mutations.get(*state_root), Some(&serde_json::Value::Null));
            }
        }

        let unknown = ManagedCreateRequest::new(
            "windows-unknown-profile",
            "session-unknown-profile",
            "workspace-unknown-profile",
            "custom-provider",
            PermissionMode::Default,
            r"C:\work",
            vec!["custom-provider".to_string()],
            24,
            80,
        )
        .unwrap();
        let unknown = with_default_provider_state_environment(unknown).unwrap();
        assert!(unknown.provider_state_environment().is_empty());
        assert!(serde_json::to_value(unknown).unwrap()["providerStateEnvironment"].is_null());
    }

    /// Runs the ignored test `entry` of this module in a process of its own,
    /// with a home and an application home under `root`. Ending or creating a
    /// session opens the application database, which a process opens once,
    /// where its environment says: without this, in the home of whoever runs
    /// the tests.
    fn run_in_a_home_of_its_own(entry: &str, root: &Path) {
        let entry = format!("windows_hmux::tests::{entry}");
        // Into a file, not a pipe: the wait is then for the child alone, not
        // for every process that inherited its output.
        let said = root.join("said.txt");
        let output = std::fs::File::create(&said).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", entry.as_str(), "--ignored", "--nocapture"])
            .env("DURE_QA_WINDOWS_HMUX_ROOT", root)
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("DURE_HOME", root.join("application"))
            .env("HMUX_DISCOVERY_ROOT", root.join("discovery"))
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "{}",
            std::fs::read_to_string(&said).unwrap_or_default()
        );
        assert!(root
            .join("application/backend/application-state.sqlite3")
            .is_file());
    }

    #[test]
    fn exact_absent_replay_waits_for_an_in_flight_create() {
        let fixture = tempfile::tempdir().unwrap();
        run_in_a_home_of_its_own("exact_absent_replay_process", fixture.path());
    }

    #[test]
    #[ignore = "child process entry point for the isolated replay test"]
    fn exact_absent_replay_process() {
        let root = PathBuf::from(std::env::var_os("DURE_QA_WINDOWS_HMUX_ROOT").unwrap());
        let state = Arc::new(WindowsHmuxState::with_paths(
            root.join("unused-runtime.exe"),
            root.join("discovery"),
        ));
        let create_operation = state.operations.lock().unwrap();
        let state_for_termination = Arc::clone(&state);
        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (result_sender, result_receiver) = mpsc::sync_channel(1);
        let termination = std::thread::spawn(move || {
            started_sender.send(()).unwrap();
            let result = state_for_termination.terminate_exact(
                "session-during-create",
                "workspace-during-create",
                "terminal-during-create",
                SessionClass::Standalone,
            );
            result_sender.send(result).unwrap();
        });

        started_receiver.recv().unwrap();
        assert_eq!(
            result_receiver.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        drop(create_operation);

        let receipt = result_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt.outcome,
            crate::hmux_exact_termination::ExactSessionTerminationOutcome::AlreadyExited
        );
        termination.join().unwrap();
    }

    struct NativeSessionCleanup {
        state: Arc<WindowsHmuxState>,
        observer_ids: Vec<String>,
        idempotency_key: String,
        session_id: String,
        workspace_id: String,
        terminal_epoch: String,
        ended: bool,
    }

    impl Drop for NativeSessionCleanup {
        fn drop(&mut self) {
            for observer_id in &self.observer_ids {
                let _ = self.state.detach_structured_terminal(observer_id);
            }
            if self.ended {
                return;
            }
            // The test failed. A shell that is not live yet has no exact end,
            // so its create is stopped, as the app stops one it could not use.
            let exact = self.state.terminate_exact(
                &self.session_id,
                &self.workspace_id,
                &self.terminal_epoch,
                SessionClass::Managed,
            );
            if exact.is_err() {
                let _ = self.state.stop_managed_create_chain_v2(
                    self.idempotency_key.clone(),
                    self.session_id.clone(),
                    self.workspace_id.clone(),
                );
            }
        }
    }

    #[test]
    fn native_adapter_creates_streams_inputs_resizes_and_reattaches() {
        let fixture = tempfile::tempdir().unwrap();
        run_in_a_home_of_its_own("native_adapter_process", fixture.path());
    }

    /// Its session is the shell the app opens for a local terminal on Windows
    /// (`hmux_managed_shell_create`), under the identifiers the app gives one.
    /// The Windows runtime refuses the app's standalone create (#2517).
    #[test]
    #[ignore = "child process entry point for the isolated adapter test"]
    fn native_adapter_process() {
        let root = PathBuf::from(std::env::var_os("DURE_QA_WINDOWS_HMUX_ROOT").unwrap());
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries/hmux-runtime-x86_64-pc-windows-msvc.exe")
            .canonicalize()
            .expect("Windows release Hmux runtime must be staged before adapter tests");
        let discovery_root = root.join("discovery");
        let state = Arc::new(WindowsHmuxState::with_paths(runtime, discovery_root));
        let idempotency_key = "shell_term-adapter".to_string();
        let created = state
            .create_managed_shell(WindowsManagedShellCreatePayload {
                idempotency_key: idempotency_key.clone(),
                session_id: "term-adapter".to_string(),
                workspace_id: "dure-local-shells-v1".to_string(),
                cwd: root.canonicalize().unwrap().to_string_lossy().into_owned(),
                rows: 24,
                columns: 80,
                terminal_env: None,
                terminal_default_colors: TerminalDefaultColors::default(),
            })
            .expect("native Windows adapter must create a managed Hmux shell");
        let session_id = created.session.session_id.clone();
        let workspace_id = created.session.workspace_id.clone();
        let terminal_epoch = created.session.terminal_epoch.clone();
        let mut cleanup = NativeSessionCleanup {
            state: Arc::clone(&state),
            observer_ids: Vec::new(),
            idempotency_key,
            session_id: session_id.clone(),
            workspace_id: workspace_id.clone(),
            terminal_epoch: terminal_epoch.clone(),
            ended: false,
        };

        let observer_one = "windows-adapter-observer-1".to_string();
        cleanup.observer_ids.push(observer_one.clone());
        let attached = state
            .attach_structured_terminal(
                state.asking_page("main", "windows-adapter-webview-1".to_string()),
                observer_one.clone(),
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
            .expect("native Windows adapter must attach its structured terminal surface");
        assert!(attached
            .selected_capabilities
            .iter()
            .any(|capability| capability == "terminal_state_binary_v1"));
        let seed = next_binary_record(
            &state,
            &observer_one,
            "windows-adapter-webview-1",
            Duration::from_secs(5),
        );
        let seed =
            decode_record(&seed).expect("initial adapter record must be terminal-state data");
        assert_eq!(seed.record.terminal_epoch, attached.terminal_epoch);

        let text_record_id = 1;
        let text = TerminalStateRecord {
            schema_minor: seed.record.schema_minor,
            terminal_epoch: seed.record.terminal_epoch.clone(),
            through_output_seq: seed.record.through_output_seq,
            state_revision: seed.record.state_revision,
            body: Some(terminal_state_record::Body::InputIntent(InputIntent {
                intent: Some(input_intent::Intent::Text(TextInputIntent {
                    utf8: b"echo WINDOWS_ADAPTER_READY\r".to_vec(),
                })),
            })),
        };
        let text_record =
            encode_record_for_minor(seed.metadata.protocol_minor, text_record_id, &text).unwrap();
        assert_eq!(
            state
                .structured_terminal_upstream(&observer_one, text_record)
                .unwrap(),
            text_record_id.to_string()
        );

        let resize_record_id = 2;
        let resize = TerminalStateRecord {
            schema_minor: seed.record.schema_minor,
            terminal_epoch: seed.record.terminal_epoch.clone(),
            through_output_seq: seed.record.through_output_seq,
            state_revision: seed.record.state_revision,
            body: Some(terminal_state_record::Body::InputIntent(InputIntent {
                intent: Some(input_intent::Intent::Resize(ResizeInputIntent {
                    columns: 101,
                    rows: 41,
                    geometry_generation: resize_record_id,
                })),
            })),
        };
        let resize_record =
            encode_record_for_minor(seed.metadata.protocol_minor, resize_record_id, &resize)
                .unwrap();
        assert_eq!(
            state
                .structured_terminal_upstream(&observer_one, resize_record)
                .unwrap(),
            resize_record_id.to_string()
        );

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut input_confirmed = false;
        let mut resize_confirmed = false;
        while !input_confirmed || !resize_confirmed {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("native adapter did not return input and resize receipts in time");
            let record = next_record(
                &state,
                &observer_one,
                "windows-adapter-webview-1",
                remaining,
            );
            if !record.starts_with(&ENVELOPE_MAGIC) {
                continue;
            }
            let decoded = decode_record(&record).unwrap();
            match decoded.record.body {
                Some(terminal_state_record::Body::InputReceipt(receipt))
                    if receipt.in_reply_to_record_id == text_record_id =>
                {
                    input_confirmed = matches!(
                        receipt.outcome,
                        Some(input_receipt::Outcome::WrittenToPty(_))
                    );
                }
                Some(terminal_state_record::Body::ResizeReceipt(receipt))
                    if receipt.in_reply_to_record_id == resize_record_id =>
                {
                    resize_confirmed = matches!(
                        receipt.outcome,
                        Some(resize_receipt::Outcome::AppliedToTerminal(applied))
                            if (applied.columns, applied.rows) == (101, 41)
                    );
                }
                _ => {}
            }
        }

        state.detach_structured_terminal(&observer_one).unwrap();
        let observer_two = "windows-adapter-observer-2".to_string();
        cleanup.observer_ids.push(observer_two.clone());
        let reattached = state
            .attach_structured_terminal(
                state.asking_page("main", "windows-adapter-webview-2".to_string()),
                observer_two.clone(),
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
            .expect("native Windows adapter must reattach the same Host generation");
        assert_eq!(reattached.terminal_epoch, attached.terminal_epoch);
        let replay = next_binary_record(
            &state,
            &observer_two,
            "windows-adapter-webview-2",
            Duration::from_secs(5),
        );
        let replay = decode_record(&replay).expect("reattach must return a replay seed");
        assert_eq!(replay.record.terminal_epoch, attached.terminal_epoch);

        let exact = state
            .inspect_sessions_exact(vec![ExactSessionTarget {
                session_id: session_id.clone(),
                workspace_id: workspace_id.clone(),
            }])
            .unwrap();
        assert!(matches!(
            exact.as_slice(),
            [ExactSessionInspectionResult::Found { .. }]
        ));

        // A pane that moves is in both windows for a moment. One window still
        // shows it once.
        let observer_moved = "windows-adapter-observer-moved".to_string();
        cleanup.observer_ids.push(observer_moved.clone());
        let attach_in = |window: &str, observer_id: &str| {
            state.attach_structured_terminal(
                state.asking_page(window, "windows-adapter-webview-moved".to_string()),
                observer_id.to_string(),
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
        };
        attach_in("win-popout-1", &observer_moved)
            .expect("another window must attach the pane before the first lets go of it");
        let twice = attach_in("win-popout-1", "windows-adapter-observer-twice")
            .expect_err("one window must not attach the same pane twice");
        assert_eq!(
            serde_json::to_value(&twice).unwrap()["code"],
            "hmux_structured_attach_conflict"
        );
        assert_eq!(state.end_page("win-popout-1"), 1);
        state.detach_structured_terminal(&observer_two).unwrap();

        // A page whose web process ended detaches nothing. What it attached
        // ends with it, an attachment it had asked for is not registered
        // after, and the page loaded in its place attaches the same pane.
        let observer_three = "windows-adapter-observer-3".to_string();
        cleanup.observer_ids.push(observer_three.clone());
        state
            .attach_structured_terminal(
                state.asking_page("main", "windows-adapter-webview-3".to_string()),
                observer_three.clone(),
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
            .expect("native Windows adapter must attach for the page that will end");
        let asked_before_the_end =
            state.asking_page("main", "windows-adapter-webview-3".to_string());
        assert_eq!(state.end_page("another-window"), 0);
        assert_eq!(state.end_page("main"), 1);
        assert!(state
            .next_structured_terminal_record(&observer_three, "windows-adapter-webview-3")
            .unwrap_err()
            .starts_with("hmux_structured_pull_retired"));
        let observer_late = "windows-adapter-observer-late".to_string();
        cleanup.observer_ids.push(observer_late.clone());
        let late = state
            .attach_structured_terminal(
                asked_before_the_end,
                observer_late,
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
            .expect_err("an attachment asked for before the page ended must not be registered");
        let late = serde_json::to_value(&late).unwrap();
        assert_eq!(late["code"], "hmux_structured_attach_conflict");
        assert_eq!(late["retryDirective"], "retry_after_resync");
        let observer_four = "windows-adapter-observer-4".to_string();
        cleanup.observer_ids.push(observer_four.clone());
        let after_the_end = state
            .attach_structured_terminal(
                state.asking_page("main", "windows-adapter-webview-4".to_string()),
                observer_four.clone(),
                "windows-adapter-pane".to_string(),
                session_id.clone(),
                Some(workspace_id.clone()),
                RequestedTerminalSurfaceAccess::Writer,
            )
            .expect("the page loaded in its place must attach the same pane");
        assert_eq!(after_the_end.terminal_epoch, attached.terminal_epoch);
        state.detach_structured_terminal(&observer_four).unwrap();

        let ended = state
            .terminate_exact(
                &session_id,
                &workspace_id,
                &terminal_epoch,
                SessionClass::Managed,
            )
            .expect("native Windows adapter must end the shell it created");
        assert_eq!(
            ended.outcome,
            crate::hmux_exact_termination::ExactSessionTerminationOutcome::Terminated
        );
        cleanup.ended = true;
    }

    fn next_binary_record(
        state: &Arc<WindowsHmuxState>,
        observer_id: &str,
        webview_instance_id: &str,
        timeout: Duration,
    ) -> Vec<u8> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("adapter did not return a terminal-state record in time");
            let record = next_record(state, observer_id, webview_instance_id, remaining);
            if record.starts_with(&ENVELOPE_MAGIC) {
                return record;
            }
        }
    }

    fn next_record(
        state: &Arc<WindowsHmuxState>,
        observer_id: &str,
        webview_instance_id: &str,
        timeout: Duration,
    ) -> Vec<u8> {
        let state_for_pull = Arc::clone(state);
        let observer_for_pull = observer_id.to_string();
        let webview_for_pull = webview_instance_id.to_string();
        let (sender, receiver) = mpsc::sync_channel(1);
        let pull = std::thread::spawn(move || {
            let result = state_for_pull
                .next_structured_terminal_record(&observer_for_pull, &webview_for_pull);
            let _ = sender.send(result);
        });
        match receiver.recv_timeout(timeout) {
            Ok(result) => {
                pull.join()
                    .expect("structured terminal pull thread panicked");
                result.expect("structured terminal pull failed")
            }
            Err(error) => {
                let _ = state.detach_structured_terminal(observer_id);
                let _ = pull.join();
                panic!("structured terminal pull timed out: {error}");
            }
        }
    }
}
