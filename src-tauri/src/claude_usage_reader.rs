//! The desktop's host for Claude's account usage reader
//! (`dure_provider_profile::usage_check::claude_reader`): its HTTPS client,
//! the login it reads from the credential file and, on macOS, the Keychain,
//! the programs it sees running, and `claude` as the app's launches find it.

use std::path::Path;

use dure_provider_profile::claude_login::CLAUDE_CREDENTIAL_FILE;
use dure_provider_profile::usage_check::claude::{
    Unreachable, UsageHttp, UsageHttpAnswer, UsageHttpBody,
};
use dure_provider_profile::usage_check::claude_reader::{
    self, ClaudeUsageHost, LoginShellCommand, LoginShellError, LoginStoreError, RunningProgram,
    REQUEST_TIMEOUT,
};
use hmux_client::TerminalEnvironment;

use crate::login_identity::{
    credential_file_stamp, read_claude_stored_login, StoredLoginStamp, StoredLoginUnreadable,
};

/// Claude's usage reader as the desktop runs it.
pub(crate) type ClaudeUsage = claude_reader::ClaudeUsage<DesktopClaude>;

/// What the desktop gives Claude's usage reader.
pub(crate) struct DesktopClaude;

impl ClaudeUsageHost for DesktopClaude {
    type Http = DesktopHttp;

    fn client() -> Option<DesktopHttp> {
        // reqwest is built with `rustls-no-provider`; a second install is a
        // harmless Err.
        let _ = rustls::crypto::ring::default_provider().install_default();
        reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("dure/", env!("CARGO_PKG_VERSION")))
            .build()
            .map(DesktopHttp)
            .ok()
    }

    async fn login_stamp(directory: &Path, scoped: bool) -> Vec<StoredLoginStamp> {
        let directory = directory.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || stored_login_stamp(&directory, scoped))
            .await
            .unwrap_or_else(|_| vec![StoredLoginStamp::Unknown])
    }

    async fn stored_login(
        directory: &Path,
        scoped: bool,
    ) -> Result<Option<Vec<u8>>, LoginStoreError> {
        let root = keychain_scope(directory, scoped)?;
        let directory = directory.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || {
            read_claude_stored_login(&directory, root.as_deref(), None)
        })
        .await
        .unwrap_or(Err(StoredLoginUnreadable))
        .map_err(|StoredLoginUnreadable| LoginStoreError::Unreadable)
    }

    async fn running_programs() -> Option<Vec<RunningProgram>> {
        tauri::async_runtime::spawn_blocking(running_programs)
            .await
            .ok()
            .flatten()
    }

    async fn login_shell_command(home: &Path) -> Result<LoginShellCommand, LoginShellError> {
        let shell_home = home.to_path_buf();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            crate::provider_preflight::resolve_login_command_environment(
                "claude",
                &shell_home,
                TerminalEnvironment::default(),
            )
        })
        .await
        .map_err(|_| LoginShellError::Failed)?
        .map_err(|error| match error {
            crate::provider_preflight::LoginCommandEnvironmentError::Unavailable(_) => {
                LoginShellError::Unavailable
            }
            crate::provider_preflight::LoginCommandEnvironmentError::Failed(_) => {
                LoginShellError::Failed
            }
        })?;
        Ok(LoginShellCommand {
            executable: resolved.executable,
            environment: resolved.environment,
        })
    }
}

/// The desktop's HTTP client for the usage request.
pub(crate) struct DesktopHttp(reqwest::Client);

impl UsageHttp for DesktopHttp {
    async fn get<'a>(
        &'a self,
        url: &'a str,
        bearer: &'a str,
        headers: &'a [(&'a str, &'a str)],
        max_bytes: usize,
    ) -> Result<UsageHttpAnswer, Unreachable> {
        let mut request = self.0.get(url).bearer_auth(bearer);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = request.send().await.map_err(|_| Unreachable)?;
        let status = response.status().as_u16();
        let over_limit = UsageHttpAnswer {
            status,
            body: UsageHttpBody::OverLimit,
        };
        if !response.status().is_success() {
            return Ok(UsageHttpAnswer {
                status,
                body: UsageHttpBody::Read(Vec::new()),
            });
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes as u64)
        {
            return Ok(over_limit);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Unreachable)? {
            if body.len() + chunk.len() > max_bytes {
                return Ok(over_limit);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(UsageHttpAnswer {
            status,
            body: UsageHttpBody::Read(body),
        })
    }
}

/// The config directory that scopes the Keychain item Claude Code stored
/// this account's login in (see `read_claude_stored_login`): none for the
/// default login, and none off macOS, where only the credential file holds
/// it.
fn keychain_scope(directory: &Path, scoped: bool) -> Result<Option<String>, LoginStoreError> {
    #[cfg(target_os = "macos")]
    let scope = keychain_root(directory, scoped)?.map(str::to_owned);
    #[cfg(not(target_os = "macos"))]
    let scope = {
        let _ = (directory, scoped);
        None
    };
    Ok(scope)
}

/// The stamp of every store the login is read from, without the secret.
fn stored_login_stamp(directory: &Path, scoped: bool) -> Vec<StoredLoginStamp> {
    let file = credential_file_stamp(&directory.join(CLAUDE_CREDENTIAL_FILE));
    #[cfg(target_os = "macos")]
    {
        let item = match keychain_root(directory, scoped) {
            Ok(root) => crate::login_identity::claude_keychain_item_stamp(root, None),
            Err(_) => StoredLoginStamp::Unknown,
        };
        vec![item, file]
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = scoped;
        vec![file]
    }
}

/// The config directory Claude Code names the login's Keychain item after:
/// the profile directory for an account profile, none for the default login.
#[cfg(target_os = "macos")]
fn keychain_root(directory: &Path, scoped: bool) -> Result<Option<&str>, LoginStoreError> {
    if !scoped {
        return Ok(None);
    }
    directory.to_str().map(Some).ok_or(LoginStoreError::Unnamed)
}

/// Every running program with its command line and environment, or `None`
/// without a view of the running processes.
fn running_programs() -> Option<Vec<RunningProgram>> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_environ(UpdateKind::Always),
    );
    Some(
        system
            .processes()
            .values()
            .map(|process| RunningProgram {
                pid: process.pid().as_u32(),
                name: process.name().to_owned(),
                exe: process.exe().map(Path::to_path_buf),
                cmd: process.cmd().to_vec(),
                environ: process.environ().to_vec(),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::usage_check::claude as claude_check;
    use dure_provider_profile::usage_check::collector::AccountUsageReader;
    use dure_provider_profile::usage_check::ClaudeUsageReading;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A running Claude Code is found by its program and the config
    /// directory in its environment.
    #[cfg(unix)]
    #[test]
    fn a_running_claude_code_on_the_login_is_found() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let work = home.join(".dure/accounts/claude-work");
        let other = home.join(".dure/accounts/claude-other");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        // A program named claude that forks nothing: `sleep` under that name.
        let sleep = ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .map(Path::new)
            .find(|path| path.is_file())
            .unwrap();
        let claude = home.join("claude");
        std::fs::copy(sleep, &claude).unwrap();
        let mut child = std::process::Command::new(&claude)
            .arg("30")
            .env_clear()
            .env("CLAUDE_CONFIG_DIR", &work)
            .spawn()
            .unwrap();
        // A process caught while it starts reads as might-be-in-use, so
        // each answer is awaited rather than read once.
        let settles_to = |selected: &Path, expected: bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                let found = claude_reader::claude_uses_login(
                    running_programs().as_deref(),
                    Some(selected),
                    home,
                );
                if found == expected || std::time::Instant::now() >= deadline {
                    return found == expected;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let found = settles_to(&work, true);
        let other_clear = settles_to(&other, false);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found);
        assert!(other_clear);
    }

    /// One local HTTP exchange that answers `response` as written: returns
    /// the request head it received.
    async fn serve_raw(listener: tokio::net::TcpListener, response: String) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        while !request.windows(4).any(|end| end == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).await.unwrap();
            assert!(read > 0);
            request.extend_from_slice(&buffer[..read]);
        }
        stream.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    }

    fn sized(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// A response that sends its body in `chunks`, one chunk each.
    fn chunked(chunks: &[&str]) -> String {
        let mut response =
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_owned();
        for chunk in chunks {
            response.push_str(&format!("{:x}\r\n{chunk}\r\n", chunk.len()));
        }
        response.push_str("0\r\n\r\n");
        response
    }

    /// A local server's exchange, which fails the test if the client never
    /// came.
    async fn exchanged(server: tokio::task::JoinHandle<String>) -> String {
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("the client sent no request")
            .unwrap()
    }

    async fn local_server() -> (std::net::SocketAddr, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        (listener.local_addr().unwrap(), listener)
    }

    /// The client reads a body of up to the cap it is given, and says no more
    /// than that a larger one is larger, whether the response gives its
    /// length or sends chunks, however many.
    #[tokio::test]
    async fn the_client_reads_a_body_up_to_its_cap() {
        let client = ClaudeUsage::prepare(Path::new("/")).await.unwrap();
        let read = |body: &[u8]| UsageHttpBody::Read(body.to_vec());
        for (response, status, body) in [
            (sized("200 OK", "12345"), 200, read(b"12345")),
            (sized("200 OK", "123456"), 200, UsageHttpBody::OverLimit),
            (chunked(&["12345"]), 200, read(b"12345")),
            (chunked(&["123456"]), 200, UsageHttpBody::OverLimit),
            (chunked(&["123", "45"]), 200, read(b"12345")),
            (chunked(&["123", "456"]), 200, UsageHttpBody::OverLimit),
            // A refusal's body is not read: its status says all.
            (sized("429 Too Many Requests", "123456"), 429, read(b"")),
        ] {
            let (address, listener) = local_server().await;
            let server = tokio::spawn(serve_raw(listener, response.clone()));
            let answer = client
                .get(&format!("http://{address}/"), "fixture-token", &[], 5)
                .await
                .unwrap();
            assert_eq!(answer, UsageHttpAnswer { status, body }, "{response}");
            exchanged(server).await;
        }
    }

    /// The desktop's client, sending the usage check's request to a local
    /// server in place of the service.
    struct ToLocal<'a>(&'a DesktopHttp, String);

    impl UsageHttp for ToLocal<'_> {
        async fn get<'a>(
            &'a self,
            _url: &'a str,
            bearer: &'a str,
            headers: &'a [(&'a str, &'a str)],
            max_bytes: usize,
        ) -> Result<UsageHttpAnswer, Unreachable> {
            self.0.get(&self.1, bearer, headers, max_bytes).await
        }
    }

    async fn read_from(
        client: &DesktopHttp,
        status: &str,
        body: &str,
    ) -> (Result<ClaudeUsageReading, &'static str>, String) {
        let (address, listener) = local_server().await;
        let server = tokio::spawn(serve_raw(listener, sized(status, body)));
        let signed_in = br#"{"claudeAiOauth":{"accessToken":"fixture-token"}}"#.to_vec();
        let port = ToLocal(client, format!("http://{address}/api/oauth/usage"));
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let reading = claude_check::read_usage(&port, Ok(Some(signed_in)), now_ms).await;
        (reading, exchanged(server).await)
    }

    #[tokio::test]
    async fn requests_usage_with_the_login_bearer_and_types_refusals() {
        let client = ClaudeUsage::prepare(Path::new("/")).await.unwrap();
        let (reading, request) = read_from(
            &client,
            "200 OK",
            r#"{"seven_day":{"utilization":5,"resets_at":null}}"#,
        )
        .await;
        let request = request.to_ascii_lowercase();
        assert!(request.starts_with("get /api/oauth/usage http/1.1"));
        assert!(request.contains("authorization: bearer fixture-token\r\n"));
        assert!(request.contains("anthropic-beta: oauth-2025-04-20\r\n"));
        assert_eq!(reading.unwrap().windows[0].used_percent, 5.0);

        for (status, code) in [
            ("401 Unauthorized", "claude_usage_login_rejected"),
            ("403 Forbidden", "claude_usage_rate_limited"),
            ("429 Too Many Requests", "claude_usage_rate_limited"),
            ("500 Internal Server Error", "claude_usage_unavailable"),
        ] {
            let (reading, _) = read_from(&client, status, "{}").await;
            assert_eq!(reading, Err(code), "{status}");
        }
    }
}
