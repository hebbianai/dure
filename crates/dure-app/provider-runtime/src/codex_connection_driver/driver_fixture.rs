//! A driver that both the backend's tests and the driver's own can start.
use super::driver::*;
use dure_backend_client::local_stream::LocalStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::{ChildStdin, Command};
use tokio::task::JoinHandle;

/// The driver between a server at `upstream` and `endpoint`. The program that
/// stands for Codex's process runs until the returned input closes.
pub(crate) async fn driver_between(
    upstream: PathBuf,
    endpoint: &Path,
) -> (
    JoinHandle<Result<(), CodexConnectionDriverError>>,
    ChildStdin,
) {
    let program = if cfg!(windows) {
        "sort.exe"
    } else {
        "/bin/cat"
    };
    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    #[cfg(unix)]
    let options = DriverOptions {
        endpoint: endpoint.to_owned(),
        upstream,
        executable: program.into(),
        arguments: Vec::new(),
    };
    #[cfg(unix)]
    let driver = async move { run_driver(&options, &mut child).await };
    // There the driver finds the server in a folder of its own (`windows`).
    #[cfg(windows)]
    let options = DriverOptions {
        endpoint: endpoint.to_owned(),
        executable: program.into(),
        arguments: Vec::new(),
    };
    #[cfg(windows)]
    let driver = async move {
        let stream = LocalStream::connect(upstream).await.unwrap();
        let upstream = handshake_upstream(stream, MAX_UPSTREAM_MESSAGE_BYTES).await?;
        drive(&options, upstream, &mut child).await
    };
    let driver = tokio::spawn(driver);
    let serving = async {
        // It serves once Codex answered. This client leaves without a word.
        while LocalStream::connect(endpoint).await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .unwrap();
    (driver, input)
}
