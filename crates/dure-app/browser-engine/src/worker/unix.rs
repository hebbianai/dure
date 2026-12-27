use super::{BrowserEngineError, ENGINE_DEADLINE, NativeBrowserResponse, STARTUP_DEADLINE};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::{Instant, sleep, timeout};

const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

pub(super) async fn wait_for_socket(socket: &Path) -> Result<(), BrowserEngineError> {
    let deadline = Instant::now() + STARTUP_DEADLINE;
    loop {
        match UnixStream::connect(socket).await {
            Ok(stream) => {
                drop(stream);
                break;
            }
            Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(25)).await,
            Err(_) => {
                return Err(BrowserEngineError::before("browser_engine_startup_timeout"));
            }
        }
    }
    Ok(())
}

pub(super) async fn exchange(
    socket: &Path,
    bytes: &[u8],
    id: &str,
) -> Result<NativeBrowserResponse, BrowserEngineError> {
    let mut stream = timeout(ENGINE_DEADLINE, UnixStream::connect(socket))
        .await
        .map_err(|_| BrowserEngineError::before("browser_engine_connect_timeout"))?
        .map_err(|_| BrowserEngineError::before("browser_engine_unavailable"))?;
    timeout(ENGINE_DEADLINE, async {
        stream
            .write_all(bytes)
            .await
            .map_err(|_| BrowserEngineError::after("browser_engine_write_failed"))?;
        let mut source = Vec::new();
        let mut reader = BufReader::new(stream.take(MAX_RESPONSE_BYTES + 1));
        reader
            .read_until(b'\n', &mut source)
            .await
            .map_err(|_| BrowserEngineError::after("browser_engine_read_failed"))?;
        if source.len() as u64 > MAX_RESPONSE_BYTES || !source.ends_with(b"\n") {
            return Err(BrowserEngineError::after(
                "browser_engine_response_incomplete",
            ));
        }
        let response: NativeBrowserResponse = serde_json::from_slice(&source)
            .map_err(|_| BrowserEngineError::after("browser_engine_response_invalid"))?;
        if response.id != id {
            return Err(BrowserEngineError::after(
                "browser_engine_response_mismatch",
            ));
        }
        Ok(response)
    })
    .await
    .map_err(|_| BrowserEngineError::after("browser_engine_response_timeout"))?
}

#[cfg(test)]
pub(super) fn acknowledge_close(
    proxy: &Path,
) -> Result<tokio::task::JoinHandle<()>, BrowserEngineError> {
    use serde_json::{Value, json};

    let listener = tokio::net::UnixListener::bind(proxy)
        .map_err(|_| BrowserEngineError::before("browser_engine_unavailable"))?;
    Ok(tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["action"], "close");
        reader
            .get_mut()
            .write_all(
                format!(
                    "{}\n",
                    json!({"id":request["id"],"success":true,"data":{"closed":true}})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    }))
}
