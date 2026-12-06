//! The desktop app as the hub's host (`host.rs`).
//!
//! Each seam is answered the way the app reads the same facts for its own
//! views: this box's sessions from the product discovery root (`hmux`), the
//! transcripts from the provider roots and Dure's account profiles under this
//! user's home (`conv`), remote boxes over SSH with the credentials the hosts
//! were added with (`remote_hmux`), and chat agents through the app's backend
//! transport.

use super::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use super::conversation::LocalConversations;
use super::host::{LocalBox, ProviderTranscripts, RemoteBoxes};
use super::layout::{LayoutState, RemoteHost};
use super::server::LocalSessions;
use super::watch::Changes;
use crate::conv::transcript_follow::{self, FollowError, FollowedConversation};
use dure_provider_profile::background_work::BackgroundWorkList;
use dure_provider_profile::transcript::{ActivityPage, ProviderConversationActivity};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::{RemoteCatalogSession, SshExecConfig};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// This desktop: its own box, its agents' transcripts and the remote boxes
/// it was given.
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
                .and_then(crate::hmux::process_start_unix_ms)
        }
        #[cfg(not(unix))]
        {
            let _ = process_id;
            None
        }
    }
}

impl ProviderTranscripts for ThisDesktop {
    fn activity(
        &self,
        provider: &str,
        conversation_id: &str,
        page: ActivityPage,
    ) -> Result<ProviderConversationActivity, String> {
        crate::conv::transcript_activity_any_account(provider, conversation_id, page)
    }

    fn file(&self, provider: &str, conversation_id: &str) -> Result<PathBuf, String> {
        crate::conv::transcript_file_any_account(provider, conversation_id)
    }

    fn background_work(
        &self,
        provider: &str,
        conversation_id: &str,
        since_unix_ms: Option<u64>,
    ) -> BackgroundWorkList {
        crate::conv::background_work_any_account(provider, conversation_id, since_unix_ms)
    }

    fn follow(&self, conversation: FollowedConversation) -> Result<Box<dyn Changes>, FollowError> {
        transcript_follow::transcript_path(&conversation)
            .and_then(|path| transcript_follow::follow_for_hub(path, conversation))
            .map(|follow| Box::new(follow) as Box<dyn Changes>)
    }
}

impl RemoteBoxes for ThisDesktop {
    fn catalog(&self, host: &RemoteHost) -> Result<Vec<RemoteCatalogSession>, String> {
        crate::remote_hmux::hub_remote_catalog(host)
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<SshExecConfig, String> {
        crate::remote_hmux::hub_remote_gateway_config(host, writable)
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

/// The conversations of this desktop's own agents.
pub fn local_conversations() -> LocalConversations {
    LocalConversations::new(Arc::new(ThisDesktop), Arc::new(ThisDesktop))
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
