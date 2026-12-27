use super::*;
use crate::published_process::PublishedProcess;
use std::path::{Path, PathBuf};
use std::process::Child;

/// A launch the test holds still: its Host stops itself at a cut, or its
/// provider waits to be released. Neither ends by itself, so whatever of the
/// launch still runs ends with this, whether the test passes or panics.
///
/// It finds the processes in the state folder: declare it after that folder,
/// or before it in a struct, so that it drops first.
pub(super) struct PausedLaunch {
    pub(super) broker: Child,
    discovery_root: PathBuf,
    workspace_id: String,
    session_id: String,
}

impl PausedLaunch {
    pub(super) fn new(
        broker: Child,
        discovery_root: &Path,
        request: &ManagedCreateRequest,
    ) -> Self {
        Self {
            broker,
            discovery_root: discovery_root.to_path_buf(),
            workspace_id: request.workspace_id().into(),
            session_id: request.session_id().into(),
        }
    }

    fn published_host(&self) -> Option<PublishedProcess> {
        let manifest = DiscoveryRoot::open(&self.discovery_root)
            .ok()?
            .find_current_manifest_by_session(&self.workspace_id, &self.session_id)
            .ok()?
            .manifest;
        let host = match manifest {
            DiscoveryManifest::Starting(starting) => starting.common.host_process,
            DiscoveryManifest::Ready(ready) => ready.common.host_process,
            DiscoveryManifest::Exited(exited) => exited.common.host_process,
        };
        Some(PublishedProcess(ProcessDescriptor {
            process_id: host.process_id,
            start_marker: host.start_marker,
        }))
    }

    fn checkpointed_provider(&self) -> Option<PublishedProcess> {
        let generation = managed_create_ledger::starting_generation(
            &self.discovery_root,
            &self.workspace_id,
            &self.session_id,
        )
        .ok()??;
        Some(PublishedProcess(generation.provider_process().clone()))
    }
}

impl Drop for PausedLaunch {
    /// Never asserts: it may run while a failing test unwinds. The broker goes
    /// first, so it starts nothing more and holds no ledger lock.
    fn drop(&mut self) {
        let _ = self.broker.kill();
        let _ = self.broker.wait();
        drop(self.published_host());
        drop(self.checkpointed_provider());
    }
}
