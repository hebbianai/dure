//! The desktop app as the hub's host (`host.rs`).
//!
//! Each seam is answered the way the app reads the same facts for its own
//! views: this box's sessions from the product discovery root (`hmux`), the
//! transcripts where its conversation view reads them
//! (`conv::transcript_locations`), remote boxes over SSH with the credentials
//! the hosts were added with (`remote_hmux`), and chat agents through the
//! app's backend transport.

use dure_hub_protocol::catalog::SessionFailureSummary;
use dure_hub_protocol::prompt_image::{self, PromptImageHeader, PromptImageType};
use dure_hub_protocol::session_file::SessionFileResult;
use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::catalog::{serialized_name, HubCatalogEntry};
use dure_phone_hub::conversation::LocalConversations;
use dure_phone_hub::host::{
    ChatAgents, ListedBox, LocalBox, NoUnplacedAgents, RemoteBoxes, RemoteGateway,
};
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::remote_rows::RemoteRows;
use dure_phone_hub::server::LocalSessions;
use dure_phone_hub::session_file::{route_refusal, PasteTarget};
use hmux_client::SessionFence;
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::session_paste::{stage_session_file_over_ssh, StageSessionFileRequest};
use hmux_ssh_transport::{
    CatalogError, RemoteCatalogSession, SshExecDialer, SshTransportError, SshTransportHalves,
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
    /// The box's sessions, with the account the connection that read them
    /// reached.
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        let (sessions, account) = crate::remote_hmux::hub_remote_catalog(host, within)?;
        Ok(ListedBox {
            rows: sessions
                .iter()
                .map(|session| remote_entry_from(session, &host.id, &host.name))
                .collect(),
            account,
        })
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        let config = crate::remote_hmux::hub_remote_gateway_config(host, writable)?;
        opened(SshExecDialer::open_halves(config))
    }

    fn takes_pastes(&self) -> bool {
        true
    }

    fn paste(
        &self,
        host: &RemoteHost,
        target: &PasteTarget,
        image: &PromptImageHeader,
        picture: &[u8],
        until: Instant,
    ) -> SessionFileResult {
        let within = until.saturating_duration_since(Instant::now());
        paste_listed(host, target, image, picture, within)
    }
}

/// Paste a picture into the session `target` names on `host`, one of this
/// app's own Hosts, within `within` (#1779). The session's exact fence is the
/// row the phone pasted from, as this app last listed the box
/// ([`remembered_boxes`]); a session it does not list is refused.
pub(super) fn paste_listed(
    host: &RemoteHost,
    target: &PasteTarget,
    image: &PromptImageHeader,
    picture: &[u8],
    within: Duration,
) -> SessionFileResult {
    match remembered_boxes().listed_fence(&host.id, target) {
        Some(fence) => paste_within(host, &fence, image, picture, within),
        None => SessionFileResult::refused(
            "This computer does not list that session on the server now. Open it again",
        ),
    }
}

/// The box's gateway saves the picture and gives it to the session
/// (`stage_session_file`). A gateway that predates that gets it as this app's
/// own terminal paste for that session does: uploaded, then routed where the
/// box's `hmux` can.
///
/// Building the connection refuses a Host whose key is not pinned.
fn paste_within(
    host: &RemoteHost,
    fence: &SessionFence,
    image: &PromptImageHeader,
    picture: &[u8],
    within: Duration,
) -> SessionFileResult {
    let until = Instant::now() + within;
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
    settle(
        stage_session_file_over_ssh::<_, SessionFileResult>(config, &request, &framed, within),
        || paste_by_upload(host, fence, image, picture, until),
    )
}

/// The most of a gateway's own refusal a paste's answer carries.
const GATEWAY_REASON_CHARS: usize = 200;

/// What a paste comes to from the box gateway's answer: that answer; the
/// app's upload and route (`by_upload`) for a gateway that predates pastes;
/// otherwise a refusal naming what failed in a few words, never a command's
/// output, so it fits the answer's frame.
fn settle(
    staged: Result<SessionFileResult, CatalogError>,
    by_upload: impl FnOnce() -> SessionFileResult,
) -> SessionFileResult {
    match staged {
        Ok(answer) => answer,
        Err(error) if error.is_unsupported_protocol_version() => by_upload(),
        Err(CatalogError::Refused { message, .. }) => SessionFileResult::refused(format!(
            "The server did not take the picture: {}",
            message
                .chars()
                .take(GATEWAY_REASON_CHARS)
                .collect::<String>()
        )),
        Err(error) => SessionFileResult::refused(format!(
            "The server did not take the picture ({})",
            error.code()
        )),
    }
}

/// The paste for a box whose gateway predates pastes, answered by `until`.
/// One that takes longer goes on by itself: the box may still keep the
/// picture, unrouted, in its private temporary folder.
fn paste_by_upload(
    host: &RemoteHost,
    fence: &SessionFence,
    image: &PromptImageHeader,
    picture: &[u8],
    until: Instant,
) -> SessionFileResult {
    let Some(kind) = PromptImageType::from_media_type(&image.media_type) else {
        return SessionFileResult::refused("Pictures can be PNG, JPEG, GIF or WebP");
    };
    let opts = match crate::remote_hmux::hub_remote_target(host)
        .and_then(|target| target.checkout_options())
    {
        Ok(opts) => opts,
        Err(detail) => return route_refusal(&detail),
    };
    let file_name = format!("pasted-image.{}", kind.extension());
    let (picture, fence) = (picture.to_vec(), fence.clone());
    answered_by(until, move || {
        crate::dropped_files::paste_on_remote_box(
            opts,
            &file_name,
            picture,
            &fence.session_id,
            &fence.workspace_id,
            &fence.terminal_epoch,
        )
    })
}

/// The path `pasting` answers by `until`, or why not as a route refuses it.
/// A paste that takes longer goes on by itself on its own thread.
fn answered_by(
    until: Instant,
    pasting: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> SessionFileResult {
    let (answered, answer) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = answered.send(pasting());
    });
    match answer.recv_timeout(until.saturating_duration_since(Instant::now())) {
        Ok(Ok(path)) => SessionFileResult::Saved { path },
        Ok(Err(detail)) => route_refusal(&detail),
        Err(_) => SessionFileResult::refused("The server did not take the picture in time"),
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
        // The hub offers pastes on these rows by its own host (`takes_pastes`).
        paste_images: false,
        mark_read: false,
        last_conversation: false,
        // The box's record of an unexpected exit, as `entry_from` copies this
        // computer's. A box whose `hmux` predates the failure listing sends
        // none, and the row is then what it was.
        failure: descriptor
            .failure
            .as_ref()
            .map(|failure| SessionFailureSummary {
                code: failure.code.clone(),
                terminal_epoch: failure.terminal_epoch.clone(),
                occurred_unix_ms: failure.occurred_unix_ms.clone(),
            }),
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
        // The screen says how far the rows it holds were read.
        reads: None,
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

/// What a phone is told of it.
fn transport_failure(
    error: crate::dure_backend_transport::DureBackendTransportError,
) -> BackendFailure {
    BackendFailure {
        code: error.code().to_string(),
        message: error.message_without_route().to_string(),
    }
}

#[cfg(test)]
#[path = "desktop_host_tests.rs"]
pub(super) mod tests;
