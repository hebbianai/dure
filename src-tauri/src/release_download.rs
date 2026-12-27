//! One file from the internet, within limits: HTTPS only, at most so many
//! bytes and so much time, with its progress. What the file is for, and
//! whether its bytes are the right ones, is the caller's to check.

use std::io::Write;
use std::time::Duration;

const CONNECT_WITHIN: Duration = Duration::from_secs(15);
const SILENT_FOR: Duration = Duration::from_secs(30);
const REPORT_EVERY: u64 = 512 * 1024;

pub(crate) struct Limits {
    /// The most bytes the file may have.
    pub(crate) bytes: u64,
    /// The whole download, also when a few bytes keep coming.
    pub(crate) within: Duration,
}

#[derive(Debug)]
pub(crate) enum Failure {
    /// In words without the address: a release redirects to a signed one.
    Unreachable(String),
    TooLarge,
    NotWritten(std::io::Error),
}

/// Writes the file at `url` to `out`. `progress` hears the bytes so far and
/// the total, when the server names one: at the start and every half MiB.
pub(crate) async fn download(
    url: &str,
    limits: &Limits,
    mut progress: impl FnMut(u64, Option<u64>),
    out: &mut impl Write,
) -> Result<(), Failure> {
    let failed = |error: reqwest::Error| Failure::Unreachable(error.without_url().to_string());
    // reqwest is built with `rustls-no-provider`; a second install is a
    // harmless Err.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        // The tests' server is on this computer and has no certificate.
        .https_only(!(cfg!(test) && url.starts_with("http://127.0.0.1:")))
        .connect_timeout(CONNECT_WITHIN)
        .read_timeout(SILENT_FOR)
        .timeout(limits.within)
        .user_agent(concat!("dure/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(failed)?;
    progress(0, None);
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?;
    let total = response.content_length();
    let mut received = 0;
    let mut reported = 0;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        received += chunk.len() as u64;
        if received > limits.bytes {
            return Err(Failure::TooLarge);
        }
        out.write_all(&chunk).map_err(Failure::NotWritten)?;
        if received - reported >= REPORT_EVERY {
            reported = received;
            progress(received, total);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    fn serve(answer: impl FnOnce(TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            answer(stream);
        });
        url
    }

    fn get(url: &str, bytes: u64, within: Duration) -> (Result<(), Failure>, Vec<u8>, Vec<u64>) {
        let (mut out, mut heard) = (Vec::new(), Vec::new());
        let result = tauri::async_runtime::block_on(download(
            url,
            &Limits { bytes, within },
            |received, _| heard.push(received),
            &mut out,
        ));
        (result, out, heard)
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn writes_the_file_and_tells_how_far_it_is() {
        let body = vec![7; 3 * REPORT_EVERY as usize];
        let sent = body.clone();
        let url = serve(move |mut stream| {
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                sent.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&sent).unwrap();
        });
        let (result, out, heard) = get(&url, body.len() as u64, LONG);
        result.unwrap();
        assert_eq!(out, body);
        assert_eq!(heard[0], 0);
        assert!(heard.len() > 1 && heard.is_sorted());
    }

    #[test]
    fn a_file_over_the_limit_stops() {
        let url = serve(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n12345");
        });
        assert!(matches!(get(&url, 4, LONG).0, Err(Failure::TooLarge)));
    }

    #[test]
    fn a_few_bytes_at_a_time_do_not_keep_it_going() {
        let url = serve(|mut stream| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
            while stream.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let result = get(&url, 1 << 20, Duration::from_millis(500)).0;
        assert!(matches!(result, Err(Failure::Unreachable(_))), "{result:?}");
    }

    #[test]
    fn an_address_without_https_is_refused() {
        let result = get("http://localhost:9/file", 1, LONG).0;
        assert!(matches!(result, Err(Failure::Unreachable(_))), "{result:?}");
    }
}
