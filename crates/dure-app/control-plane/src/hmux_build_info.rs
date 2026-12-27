//! The pinned runtime's answer to `hmux-build-info`, shared by callers
//! that check a build or a capability. Cache only successful probes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::io::AsyncReadExt;

use crate::ServiceState;

const BUILD_INFO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BUILD_INFO_BYTES: u64 = 64 * 1024;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildInfo {
    build_id: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
}

impl BuildInfo {
    pub(crate) fn lists(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|listed| listed == capability)
    }
}

/// An older broker can report a stop after losing its receipt. An older
/// Host can accept another stop after its own retirement has started.
pub(crate) async fn confirms_stop(state: &ServiceState, host_build: &str) -> bool {
    !host_build.is_empty()
        && pinned(state).await.is_some_and(|info| {
            info.lists(hmux_runtime_contract::MANAGED_STOP_ACCEPTANCE_CAPABILITY)
                && info.build_id.as_deref() == Some(host_build)
        })
}

pub(crate) async fn pinned(state: &ServiceState) -> Option<Arc<BuildInfo>> {
    static ANSWERS: OnceLock<Mutex<HashMap<String, Arc<BuildInfo>>>> = OnceLock::new();
    let identity = &state.hmux_identity;
    if !crate::hmux_toolchain_metadata_matches(identity).unwrap_or(false) {
        return None;
    }
    let answers = ANSWERS.get_or_init(Mutex::default);
    let key = &identity.runtime_executable_sha256;
    if let Some(known) = answers
        .lock()
        .ok()
        .and_then(|answers| answers.get(key).cloned())
    {
        return Some(known);
    }
    let info = Arc::new(read(&identity.runtime_executable_path).await?);
    if let Ok(mut answers) = answers.lock() {
        answers.insert(key.clone(), Arc::clone(&info));
    }
    Some(info)
}

pub(crate) async fn read(runtime: &std::path::Path) -> Option<BuildInfo> {
    let mut command = tokio::process::Command::new(runtime);
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .arg("hmux-build-info");
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let bytes = tokio::time::timeout(BUILD_INFO_TIMEOUT, async {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take(MAX_BUILD_INFO_BYTES)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        child.wait().await.ok()?.success().then_some(bytes)
    })
    .await
    .ok()??;
    serde_json::from_slice(&bytes).ok()
}
