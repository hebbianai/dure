//! The desktop app as the hub's host (`host.rs`).
//!
//! Each seam is answered the way the app reads the same facts for its own
//! views: this box's sessions from the product discovery root (`hmux`), the
//! transcripts where its conversation view reads them
//! (`conv::transcript_locations`), remote boxes over SSH with the credentials
//! the hosts were added with (`remote_hmux`), and chat agents through the
//! app's backend transport.

use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::catalog::{serialized_name, HubCatalogEntry};
use dure_phone_hub::conversation::LocalConversations;
use dure_phone_hub::host::{ChatAgents, LocalBox, NoUnplacedAgents, RemoteBoxes, RemoteGateway};
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::remote_rows::RemoteRows;
use dure_hub_protocol::prompt_image::{self, PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::SessionFileResult;
use dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE;
use dure_phone_hub::server::LocalSessions;
use hmux_client::SessionFence;
use hmux_ssh_transport::session_paste::{stage_session_file_over_ssh, StageSessionFileRequest};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::{
    RemoteCatalogSession, SshExecDialer, SshTransportError, SshTransportHalves,
};
use serde_json::Value;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// This desktop: its own box and the remote boxes it was given.
pub struct ThisDesktop;

impl LocalBox for ThisDesktop {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        crate::hmux::product_catalog()
    }

    fn census(&self, budget: Duration) -> Result<Vec<SessionDescriptor>, String> {
        crate::hmux::product_catalog_census(budget).map(|(_catalog, sessions)| sessions)
    }

    fn process_started_unix_ms(&self, process_id: u32) -> Option<u64> {
        #[cfg(unix)]
        {
            hebbian_process_sampler::process_start_time(process_id)
                .and_then(hebbian_process_sampler::process_start_unix_ms)
        }
        #[cfg(not(unix))]
        {
            let _ = process_id;
            None
        }
    }
}

impl RemoteBoxes for ThisDesktop {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<Vec<HubCatalogEntry>, String> {
        let sessions = crate::remote_hmux::hub_remote_catalog(host, within)?;
        Ok(sessions
            .iter()
            .map(|session| remote_entry_from(session, &host.id, &host.name))
            .collect())
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        let config = crate::remote_hmux::hub_remote_gateway_config(host, writable)?;
        opened(SshExecDialer::open_halves(config))
    }

    fn paste(
        &self,
        host: &RemoteHost,
        fence: &SessionFence,
        image: &PromptImageHeader,
        picture: &[u8],
    ) -> SessionFileResult {
        paste_within(host, fence, image, picture, ROUND_TRIP_DEADLINE)
    }
}

/// Paste a picture into a session on `host` within `within` (#1779): the
/// box's gateway saves it and gives it to the session (`stage_session_file`).
/// A gateway that predates that gets it as this app's own terminal paste for
/// that session does: uploaded, then routed where the box's `hmux` can.
///
/// `host` must be one of this app's own Hosts with a pinned route: building
/// its connection refuses one whose host key is not pinned.
pub(super) fn paste_within(
    host: &RemoteHost,
    fence: &SessionFence,
    image: &PromptImageHeader,
    picture: &[u8],
    within: Duration,
) -> SessionFileResult {
    let config = match crate::remote_hmux::hub_remote_gateway_config(host, true) {
        Ok(config) => config,
        Err(detail) => return SessionFileResult::refused(detail),
    };
    let mut framed = Vec::with_capacity(picture.len() + 4);
    if let Err(detail) = prompt_image::write_image(&mut framed, picture) {
        return SessionFileResult::refused(detail);
    }
    let request = StageSessionFileRequest {
        expected_fence: fence.clone(),
        image: image.clone(),
    };
    match stage_session_file_over_ssh::<_, SessionFileResult>(config, &request, &framed, within) {
        Ok(answer) => answer,
        Err(error) if error.is_unsupported_protocol_version() => {
            paste_by_upload(host, fence, image, picture)
        }
        Err(error) => {
            SessionFileResult::refused(format!("The server did not take the picture ({error})"))
        }
    }
}

/// The paste for a box whose gateway predates pastes.
fn paste_by_upload(
    host: &RemoteHost,
    fence: &SessionFence,
    image: &PromptImageHeader,
    picture: &[u8],
) -> SessionFileResult {
    let Some(kind) = PromptImageType::from_media_type(&image.media_type) else {
        return SessionFileResult::refused("Pictures can be PNG, JPEG, GIF or WebP");
    };
    let pasted = crate::remote_hmux::hub_remote_target(host)
        .and_then(|target| target.checkout_options())
        .and_then(|opts| {
            crate::dropped_files::paste_on_remote_box(
                opts,
                &format!("pasted-image.{}", kind.extension()),
                picture.to_vec(),
                &fence.session_id,
                &fence.workspace_id,
                &fence.terminal_epoch,
            )
        });
    match pasted {
        Ok(path) => SessionFileResult::Saved { path },
        Err(detail) => SessionFileResult::refused(detail),
    }
}

/// Open a remote box's gateway within `within`, for a hub that says how long it
/// waits.
pub(super) fn gateway_within(
    host: &RemoteHost,
    writable: bool,
    within: Duration,
) -> Result<RemoteGateway, String> {
    let until = Instant::now() + within;
    let config = crate::remote_hmux::hub_remote_gateway_config(host, writable)?;
    opened(SshExecDialer::open_halves_before(config, until))
}

fn opened(ssh: Result<SshTransportHalves, SshTransportError>) -> Result<RemoteGateway, String> {
    let ssh = ssh.map_err(|error| error.to_string())?;
    Ok(RemoteGateway {
        reader: Box::new(ssh.reader),
        writer: Box::new(ssh.writer),
        interrupt: ssh.interrupt,
    })
}

/// A remote host's session. Its conversation is not served yet
/// (`dure_phone_hub::conversation`), so the entry never offers one.
fn remote_entry_from(
    descriptor: &RemoteCatalogSession,
    box_id: &str,
    box_label: &str,
) -> HubCatalogEntry {
    HubCatalogEntry {
        session_id: descriptor.session_id.clone(),
        session_name: descriptor.session_name.clone(),
        display_title: None,
        presentation: None,
        workspace_id: descriptor.workspace_id.clone(),
        session_class: serialized_name(&descriptor.session_class),
        lifecycle: serialized_name(&descriptor.lifecycle),
        provider_id: descriptor.provider_id.clone(),
        runner_principal: descriptor.runner_principal.clone(),
        runner_instance: descriptor.runner_instance.clone(),
        channel_epoch: descriptor.channel_epoch.clone(),
        host_instance_id: descriptor.host_instance_id.clone(),
        terminal_epoch: descriptor.terminal_epoch.clone(),
        capabilities: descriptor.capabilities.clone(),
        launch_program: descriptor.launch_program.clone(),
        conversation: false,
        background_work: false,
        approval_answer: false,
        conversation_watch: false,
        prompt_while_working: false,
        prompt_images: false,
        // The box saves a picture pasted into its terminal (`paste_within`).
        paste_images: true,
        // The remote catalog carries no failure capsule yet.
        failure: None,
        box_id: box_id.to_string(),
        box_label: box_label.to_string(),
    }
}

/// The remote boxes this desktop reaches, remembered per box ([`RemoteRows`]),
/// so a box that is asleep answers from memory rather than holding every
/// catalog. One memory for every hub that lists them: the one this desktop
/// hosts, and its backend's, which asks through this screen.
pub fn remembered_boxes() -> Arc<RemoteRows> {
    static REMOTE_BOXES: OnceLock<Arc<RemoteRows>> = OnceLock::new();
    Arc::clone(REMOTE_BOXES.get_or_init(|| Arc::new(RemoteRows::new(Arc::new(ThisDesktop)))))
}

/// This desktop's own sessions, placed by the layout its screen publishes.
pub fn local_sessions(
    layout: Arc<LayoutState>,
    box_id: String,
    box_label: String,
) -> LocalSessions {
    LocalSessions {
        box_id,
        box_label,
        chats: Arc::clone(&layout) as Arc<dyn ChatAgents>,
        layout,
        local: Arc::new(ThisDesktop),
        remotes: remembered_boxes(),
        // The screen seats every agent this desktop knows.
        unplaced: Arc::new(NoUnplacedAgents),
        // The screen publishes each row's approval and state itself.
        rows: None,
        live_states: false,
        recovery: Arc::new(dure_phone_hub::host::NoAgentRecovery),
    }
}

/// The conversations of this desktop's own agents, read where the desktop's
/// own conversation view reads them.
pub fn local_conversations() -> LocalConversations {
    LocalConversations::new(Arc::new(ThisDesktop), crate::conv::transcript_locations())
}

/// The desktop's backend transport, for the hub's threads.
pub struct TransportBackend {
    pub app: tauri::AppHandle,
}

impl TransportBackend {
    /// Wait for `work` on the desktop's transport for `within`. Past that it
    /// goes on by itself: a request that is dropped leaves its answer unread on
    /// the connection the desktop's own requests share.
    fn wait<T, F>(
        &self,
        within: Duration,
        work: impl FnOnce(tauri::AppHandle) -> F,
    ) -> Result<T, BackendFailure>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, crate::dure_backend_transport::DureBackendTransportError>>
            + Send
            + 'static,
    {
        let work = tauri::async_runtime::spawn(work(self.app.clone()));
        // The hub serves each phone on its own thread, outside the async
        // runtime, so it may wait here.
        match tauri::async_runtime::block_on(async { tokio::time::timeout(within, work).await }) {
            Ok(Ok(done)) => done.map_err(transport_failure),
            Ok(Err(_)) => Err(BackendFailure {
                code: "backend_request_worker_failed".to_string(),
                message: "The desktop's request ended early".to_string(),
            }),
            Err(_) => Err(BackendFailure::deadline_exceeded()),
        }
    }
}

impl ChatBackend for TransportBackend {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        origin: Option<dure_app::AgentInputOriginV1>,
    ) -> Result<Value, BackendFailure> {
        let (profile_id, operation) = (profile_id.to_string(), operation.to_string());
        self.wait(within, |app| async move {
            use tauri::Manager;
            app.state::<crate::dure_backend_transport::DureBackendTransportState>()
                .request_result(&profile_id, &operation, body, origin)
                .await
        })
    }

    fn subscribe(
        &self,
        profile_id: &str,
        body: Value,
        within: Duration,
    ) -> Result<ChatChanges, BackendFailure> {
        let profile_id = profile_id.to_string();
        let (subscription, events) = self.wait(within, |app| async move {
            use tauri::Manager;
            app.state::<crate::dure_backend_transport::DureBackendTransportState>()
                .subscribe_native(&profile_id, body)
                .await
        })?;
        Ok(ChatChanges::new(events, subscription))
    }
}

fn transport_failure(
    error: crate::dure_backend_transport::DureBackendTransportError,
) -> BackendFailure {
    BackendFailure {
        code: error.code().to_string(),
        message: error.message().to_string(),
    }
}
