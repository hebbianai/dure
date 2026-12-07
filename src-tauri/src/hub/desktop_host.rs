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
use dure_phone_hub::host::{LocalBox, RemoteBoxes, RemoteGateway};
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::push::PushService;
use dure_phone_hub::server::LocalSessions;
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::{RemoteCatalogSession, SshExecDialer};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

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
    fn catalog(&self, host: &RemoteHost) -> Result<Vec<HubCatalogEntry>, String> {
        let sessions = crate::remote_hmux::hub_remote_catalog(host)?;
        Ok(sessions
            .iter()
            .map(|session| remote_entry_from(session, &host.id, &host.name))
            .collect())
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        let config = crate::remote_hmux::hub_remote_gateway_config(host, writable)?;
        let ssh = SshExecDialer::open_halves(config).map_err(|error| error.to_string())?;
        Ok(RemoteGateway {
            reader: Box::new(ssh.reader),
            writer: Box::new(ssh.writer),
            interrupt: ssh.interrupt,
        })
    }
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
        // The remote catalog carries no failure capsule yet.
        failure: None,
        box_id: box_id.to_string(),
        box_label: box_label.to_string(),
    }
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
        layout,
        local: Arc::new(ThisDesktop),
        remotes: Arc::new(ThisDesktop),
    }
}

/// The conversations of this desktop's own agents, read where the desktop's
/// own conversation view reads them.
pub fn local_conversations() -> LocalConversations {
    LocalConversations::new(Arc::new(ThisDesktop), crate::conv::transcript_locations())
}

/// The push service this desktop was configured with.
pub fn push_service() -> PushService {
    PushService::new(std::env::var(dure_phone_hub::push::ENDPOINT_ENV).ok())
}

/// The desktop's backend transport, for the hub's threads.
pub struct TransportBackend {
    pub app: tauri::AppHandle,
}

impl ChatBackend for TransportBackend {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
    ) -> Result<Value, BackendFailure> {
        use tauri::Manager;
        let state = self
            .app
            .state::<crate::dure_backend_transport::DureBackendTransportState>();
        // The hub serves each phone on its own thread, outside the async
        // runtime, so it may wait here.
        tauri::async_runtime::block_on(state.request_result(profile_id, operation, body))
            .map_err(transport_failure)
    }

    fn subscribe(&self, profile_id: &str, body: Value) -> Result<ChatChanges, BackendFailure> {
        use tauri::Manager;
        let state = self
            .app
            .state::<crate::dure_backend_transport::DureBackendTransportState>();
        let (subscription, events) =
            tauri::async_runtime::block_on(state.subscribe_native(profile_id, body))
                .map_err(transport_failure)?;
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
