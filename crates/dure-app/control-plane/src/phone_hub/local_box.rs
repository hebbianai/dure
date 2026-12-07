//! This box's Hmux sessions for the phone hub, read with the toolchain this
//! backend validated when it started (`HmuxToolchainIdentity`), not with
//! anything the environment names.

use crate::HmuxToolchainIdentity;
use dure_phone_hub::host::LocalBox;
use hmux_client::{
    CatalogCensusWorker, ClientError, LocalSessionCatalog, SessionDescriptor,
    list_local_sessions_isolated,
};
use std::time::Duration;

pub(super) struct BackendBox {
    pub(super) hmux: HmuxToolchainIdentity,
}

impl LocalBox for BackendBox {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        Ok(LocalSessionCatalog::new(&self.hmux.discovery_root))
    }

    fn census(&self, budget: Duration) -> Result<Vec<SessionDescriptor>, String> {
        // The census runs in `hmux-runtime`, as the desktop's does: a stalled
        // Host costs that child its budget, never this backend.
        list_local_sessions_isolated(
            &LocalSessionCatalog::new(&self.hmux.discovery_root),
            &CatalogCensusWorker::new(&self.hmux.runtime_executable_path),
            budget,
        )
        .map_err(|error| error.to_string())
    }

    fn process_started_unix_ms(&self, process_id: u32) -> Option<u64> {
        hebbian_process_sampler::process_start_time(process_id)
            .and_then(hebbian_process_sampler::process_start_unix_ms)
    }
}
