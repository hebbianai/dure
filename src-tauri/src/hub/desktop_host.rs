//! The desktop app as the hub's host (`host.rs`).
//!
//! Each seam is answered the way the app reads the same facts for its own
//! views: this box's sessions from the product discovery root (`hmux`), the
//! transcripts where its conversation view reads them
//! (`conv::transcript_locations`), remote boxes over SSH with the credentials
//! the hosts were added with (`remote_hmux`), and chat agents through the
//! app's backend transport.

use dure_phone_hub::agent_chat::{BackendFailure, ChatBackend, ChatChanges};
use dure_phone_hub::conversation::LocalConversations;
use dure_phone_hub::host::{LocalBox, RemoteBoxes};
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::push::{PushHttp, PushHttpAnswer, PushHttpFailure, PushService, SignedRequest};
use dure_phone_hub::server::LocalSessions;
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::{RemoteCatalogSession, SshExecConfig};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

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

/// The conversations of this desktop's own agents, read where the desktop's
/// own conversation view reads them.
pub fn local_conversations() -> LocalConversations {
    LocalConversations::new(Arc::new(ThisDesktop), crate::conv::transcript_locations())
}

/// The push service this desktop was configured with (`DURE_PUSH_ENDPOINT`),
/// reached through [`DesktopPushHttp`].
pub fn push_service() -> PushService {
    PushService::new(
        std::env::var("DURE_PUSH_ENDPOINT").ok(),
        Arc::new(DesktopPushHttp),
    )
}

/// The desktop's HTTP client for the push service: no redirect, eight
/// seconds for the whole request.
pub struct DesktopPushHttp;

const PUSH_TIMEOUT: Duration = Duration::from_secs(8);

impl PushHttp for DesktopPushHttp {
    fn post_blocking(&self, url: &Url, request: &SignedRequest) -> PushHttpAnswer {
        reqwest::blocking::Client::builder()
            .timeout(PUSH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| PushHttpFailure::NoClient)?
            .post(url.clone())
            .json(request)
            .send()
            .map(|response| response.status().as_u16())
            .map_err(|_| PushHttpFailure::Unreachable)
    }

    fn post<'a>(
        &'a self,
        url: &'a Url,
        request: &'a SignedRequest,
    ) -> Pin<Box<dyn Future<Output = PushHttpAnswer> + Send + 'a>> {
        Box::pin(async move {
            reqwest::Client::builder()
                .timeout(PUSH_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| PushHttpFailure::NoClient)?
                .post(url.clone())
                .json(request)
                .send()
                .await
                .map(|response| response.status().as_u16())
                .map_err(|_| PushHttpFailure::Unreachable)
        })
    }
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
