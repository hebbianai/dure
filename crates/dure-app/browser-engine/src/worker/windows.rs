use super::{BrowserEngineError, NativeBrowserResponse};
use std::path::Path;

pub(super) async fn wait_for_socket(_: &Path) -> Result<(), BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}

#[cfg(test)]
pub(super) fn acknowledge_close(
    _: &Path,
) -> Result<tokio::task::JoinHandle<()>, BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}

pub(super) async fn exchange(
    _: &Path,
    _: &[u8],
    _: &str,
) -> Result<NativeBrowserResponse, BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}
